mod ai_proxy;
mod args;
mod catalog_path;
mod input;
mod output;

use args::{Action, Cli};
use clap::Parser;
use neb_service::{CommandError, Service};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    process::ExitCode,
    time::{Duration, Instant},
};

const EMBEDDED_SKILL_MD: &str = include_str!("../../../docs/AI-EDITING-SKILL.md");
const REVIEW_IDENTIFIER: Option<&str> = option_env!("LUMEN_REVIEW_IDENTIFIER");
type CliResult<T> = Result<T, CommandError>;

fn error(code: &'static str, message: impl Into<String>) -> CommandError {
    CommandError {
        code,
        message: message.into(),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if matches!(cli.action, Action::Stdio { live_import: true }) {
        // The default hook prints panic payloads before either thread can
        // catch them. Live sessions report sanitized errors at both joins.
        std::panic::set_hook(Box::new(|_| {}));
    }
    // Image decoders can exceed the Windows executable's default stack.
    let result = std::thread::Builder::new()
        .name("lumen-command-session".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || run(cli))
        .map_err(|e| error("E_CLI", e.to_string()))
        .and_then(|thread| {
            thread
                .join()
                .unwrap_or_else(|_| Err(error("E_CLI", "Command session terminated unexpectedly")))
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "{}", json!(error));
            ExitCode::FAILURE
        }
    }
}

fn open_error(cause: anyhow::Error) -> CommandError {
    let schema = cause
        .chain()
        .any(|part| part.to_string().starts_with("E_SCHEMA:"));
    error(
        if schema { "E_SCHEMA" } else { "E_CLI" },
        format!("{cause:#}"),
    )
}

fn write_json(value: &Value, compact: bool) -> CliResult<()> {
    let mut stdout = io::stdout().lock();
    let result = if compact {
        writeln!(stdout, "{value}")
    } else {
        writeln!(stdout, "{value:#}")
    };
    result
        .and_then(|()| stdout.flush())
        .map_err(|e| error("E_IO", format!("Cannot write JSON response: {e}")))
}

fn run(cli: Cli) -> CliResult<()> {
    if let Action::Skill { json: as_json } = cli.action {
        return if as_json {
            write_json(
                &json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "binary": "lumen-cli",
                    "skill": EMBEDDED_SKILL_MD,
                }),
                cli.compact,
            )
        } else {
            io::stdout()
                .lock()
                .write_all(EMBEDDED_SKILL_MD.as_bytes())
                .map_err(|e| error("E_IO", format!("Cannot write guide: {e}")))
        };
    }
    // Read stdin and reject malformed JSON before creating or migrating a catalog.
    let params = match &cli.action {
        Action::Run { json, .. } => input::params(json)?,
        _ => Value::Null,
    };
    let data_dir = catalog_path::data_dir(cli.data_dir)?;
    let service = Service::open(&data_dir).map_err(open_error)?;
    let result = execute(&service, cli.action, params);
    // The desktop keeps running after a preview. A one-shot process must give
    // its best-effort cache writer time to finish before the process exits.
    let deadline = Instant::now() + Duration::from_secs(2);
    while service.pending_preview_writes() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    if let Some(value) = result? {
        write_json(&value, cli.compact)?;
    }
    Ok(())
}

fn execute(service: &Service, action: Action, params: Value) -> CliResult<Option<Value>> {
    let value = match action {
        Action::Skill { .. } => unreachable!("skill does not open the catalog"),
        Action::Stdio { live_import } => {
            input::stdio(service, live_import)?;
            return Ok(None);
        }
        Action::Run { command, .. } => run_once(service, &command, params)?,
        Action::Info => {
            let mut info = service.execute("system.info", json!({}))?;
            info["data_dir"] = json!(service.data_dir().to_string_lossy());
            if let Some(id) = REVIEW_IDENTIFIER {
                info["review_identifier"] = json!(id);
            }
            info
        }
        Action::Preview(args) => return ai_proxy::preview(service, &args),
        Action::ContactSheet { ids, tile, out } => {
            ai_proxy::contact_sheet(service, &ids, tile, &out)?
        }
        Action::AiContext { options, out_dir } => ai_proxy::context(service, &options, &out_dir)?,
        Action::Inspect(args) => ai_proxy::inspect(service, &args)?,
        Action::Sample(args) => ai_proxy::sample(service, &args)?,
        Action::Variants(args) => ai_proxy::variants(service, &args)?,
        Action::Auto {
            id,
            actions,
            style,
            strength,
            dry_run,
        } => service.execute(
            "edit.auto",
            json!({
                "id": id,
                "actions": actions,
                "style": style,
                "strength": strength,
                "apply": !dry_run,
            }),
        )?,
        Action::Upscale {
            id,
            scale,
            format,
            quality,
            color_space,
            subfolder,
            output_dir,
            no_edits,
        } => {
            let output_mode = if output_dir.is_some() {
                "custom"
            } else if subfolder {
                "subfolder"
            } else {
                "alongside"
            };
            let output_dir = output_dir
                .as_deref()
                .map(|dir| {
                    dir.to_str()
                        .ok_or_else(|| error("E_INVALID", "Output directory must be valid UTF-8"))
                })
                .transpose()?;
            service.execute(
                "asset.super_res",
                json!({
                    "id": id,
                    "scale": scale,
                    "format": format,
                    "quality": quality,
                    "color_space": color_space,
                    "output_mode": output_mode,
                    "output_dir": output_dir,
                    "apply_edits": !no_edits,
                }),
            )?
        }
    };
    Ok(Some(value))
}

/// Background jobs live inside this Service, never in an external daemon.
/// Stdio retains the asynchronous API. A one-shot invocation must not print
/// "running" and exit, killing the only worker capable of finishing that job.
fn run_once(service: &Service, command: &str, params: Value) -> CliResult<Value> {
    let mut result = service.execute(command, params)?;
    let migration = command == "cache.migration.start";
    let status_command = match command {
        "library.capture_index.start" => "library.capture_index.status",
        "library.fingerprint.start" => "library.fingerprint.status",
        "cache.migration.start" => "cache.migration.get",
        _ => return Ok(result),
    };
    let query = if migration {
        json!({"id": result["id"]})
    } else {
        json!({"library_id": result["library_id"]})
    };
    let mut delay = Duration::from_millis(50);
    loop {
        let job = if migration { &result } else { &result["job"] };
        match job["status"].as_str() {
            Some("completed") => return Ok(result),
            // The cache switch is committed. Other processes can hold old
            // leases indefinitely, so cleanup is left to the cache manager.
            Some("cleanup_pending") if migration => return Ok(result),
            Some("running" | "stopping") => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(1));
                result = service.execute(status_command, query.clone())?;
            }
            Some("cancelled") => {
                return Err(error("E_CANCELLED", format!("{command} was cancelled")))
            }
            Some("failed") => {
                let reason = job["error"]
                    .as_str()
                    .unwrap_or("Some files could not be processed");
                let progress = if migration {
                    format!(
                        "copied {}/{} bytes",
                        job["copied_bytes"], job["total_bytes"]
                    )
                } else {
                    format!("processed {}, failed {}", job["processed"], job["failed"])
                };
                return Err(error(
                    "E_OPERATION",
                    format!("{command} failed ({progress}): {reason}"),
                ));
            }
            _ => {
                return Err(error(
                    "E_OPERATION",
                    format!("{command} returned no job status"),
                ))
            }
        }
    }
}
