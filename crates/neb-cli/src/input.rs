//! Single-command and streaming JSON input. Keep invalid records isolated and
//! never echo raw parameters (which may contain storage credentials).

use std::{
    fs::File,
    io::{self, BufRead, Read, Write},
};

use neb_service::{CommandError, Service};
use serde_json::{json, Value};

use crate::{error, CliResult};

mod live;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

fn too_large() -> CommandError {
    error("E_LIMIT", "A JSON request must not exceed 32 MiB")
}

fn read_json(reader: impl Read) -> CliResult<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error("E_IO", format!("Cannot read JSON: {e}")))?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn json_arg(raw: &str) -> CliResult<Value> {
    if raw == "-" {
        parse_json(&read_json(io::stdin().lock())?)
    } else if let Some(path) = raw.strip_prefix('@') {
        if path.is_empty() {
            return Err(error("E_INVALID", "Expected a path after @"));
        }
        let file = File::open(path)
            .map_err(|e| error("E_IO", format!("Cannot read JSON file {path}: {e}")))?;
        parse_json(&read_json(file)?)
    } else {
        parse_json(raw.as_bytes())
    }
}

fn parse_json(bytes: &[u8]) -> CliResult<Value> {
    serde_json::from_slice(bytes.strip_prefix(BOM).unwrap_or(bytes)).map_err(|e| {
        error(
            "E_INVALID_JSON",
            format!(
                "Expected UTF-8 JSON at line {}, column {}",
                e.line(),
                e.column()
            ),
        )
    })
}

pub(crate) fn json_value(raw: &str) -> CliResult<Value> {
    json_arg(raw)
}

pub(crate) fn params(raw: &str) -> CliResult<Value> {
    let value = json_arg(raw)?;
    if !value.is_object() {
        return Err(error("E_INVALID_PARAMS", "params must be a JSON object"));
    }
    Ok(value)
}

pub(crate) fn recipe(raw: &str) -> CliResult<neb_core::EditRecipe> {
    neb_core::EditRecipe::from_input(json_arg(raw)?).map_err(CommandError::from)
}

fn respond(service: &Service, request: CliResult<Value>) -> Value {
    let mut id = Value::Null;
    let result = request.and_then(|mut request| {
        id = request
            .get_mut("id")
            .map(Value::take)
            .unwrap_or(Value::Null);
        let params = request
            .get_mut("params")
            .map(Value::take)
            .unwrap_or_else(|| json!({}));
        let command = request
            .get("command")
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| error("E_INVALID_PARAMS", "command is required"))?;
        service.execute(command, params)
    });
    let mut response = json!({});
    response["id"] = id;
    match result {
        Ok(value) => response["result"] = value,
        Err(error) => response["error"] = json!(error),
    }
    response
}

pub(crate) fn stdio(service: &Service, live_import: bool) -> CliResult<()> {
    let input = io::stdin().lock();
    let result = if live_import {
        // StdoutLock cannot be sent to the import worker. The live writer
        // takes a single lock for the complete, flushed JSON frame.
        live::serve(service, input, io::BufWriter::new(io::stdout()), MAX_BYTES)
    } else {
        serve(service, input, io::stdout().lock(), MAX_BYTES)
    };
    result.map_err(|e| error("E_IO", format!("Cannot continue stdio session: {e}")))
}

fn serve(
    service: &Service,
    input: impl BufRead,
    mut output: impl Write,
    limit: usize,
) -> io::Result<()> {
    records(input, limit, |request| {
        write_frame(&mut output, &respond(service, request))
    })
}

fn write_frame(output: &mut impl Write, reply: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, reply)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn records(
    mut input: impl BufRead,
    limit: usize,
    mut process: impl FnMut(CliResult<Value>) -> io::Result<()>,
) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        // Allow a full-size record followed by CRLF. Drain an oversized
        // record up to its actual delimiter before processing anything else.
        let mut record = Read::by_ref(&mut input).take(limit as u64 + 2);
        if record.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let terminated = line.ends_with(b"\n");
        let body = line.strip_suffix(b"\n").unwrap_or(&line);
        let body = body.strip_suffix(b"\r").unwrap_or(body);
        let request = if body.len() > limit {
            if !terminated {
                input.skip_until(b'\n')?;
            }
            Err(too_large())
        } else if body.iter().all(u8::is_ascii_whitespace) {
            continue;
        } else {
            parse_json(body)
        };
        process(request)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_recipe_rejects_future_versions_and_api_wrappers() {
        for raw in [
            r#"{"version":99}"#,
            r#"{"recipe":{"tone":{"exposure":1}}}"#,
            r#"{"patch":{}}"#,
        ] {
            assert_eq!(recipe(raw).unwrap_err().code, "E_INVALID");
        }
        assert_eq!(
            recipe(r#"{"tone":{"exposure":1}}"#).unwrap().tone.exposure,
            1.0
        );
    }

    #[test]
    fn oversized_line_does_not_execute_its_tail_or_lose_the_next_record() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::open(dir.path()).unwrap();
        let record = r#"{"id":"ok","command":"library.list"}"#;
        let input = format!("{}{}\n{record}\r\n{record}", " ".repeat(200), record);
        let mut output = Vec::new();
        serve(&service, input.as_bytes(), &mut output, record.len()).unwrap();
        let replies = output
            .as_slice()
            .lines()
            .map(|s| serde_json::from_str::<Value>(&s.unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["error"]["code"], "E_LIMIT");
        assert_eq!(replies[1], json!({"id":"ok","result":[]}));
        assert_eq!(replies[1], replies[2]);
    }
}
