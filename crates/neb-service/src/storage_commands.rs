//! Connection commands take local snapshots before any HTTP operation.
//! No remote request may run under the settings or registry lock.
use super::{location_of, string, Service};
use anyhow::{anyhow, ensure, Context, Result};
use neb_storage::{AddStorageRequest, StorageRegistry};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn expected<'a>(params: &'a Value, name: &str) -> Result<Option<&'a str>> {
    params
        .get(name)
        .map(|value| {
            value
                .as_str()
                .with_context(|| format!("E_INVALID: {name} must be a string"))
        })
        .transpose()
}

pub(super) fn check_prefix(params: &Value, actual: &str) -> Result<()> {
    ensure!(
        expected(params, "expected_prefix")?
            .is_none_or(|prefix| prefix.trim_matches('/') == actual.trim_matches('/')),
        "E_CONFLICT: Library folder changed; review the import plan again"
    );
    Ok(())
}

impl Service {
    fn storage_snapshot<T>(
        &self,
        params: &Value,
        capture: impl FnOnce(&StorageRegistry, &str) -> Result<T>,
    ) -> Result<T> {
        let id = string(params, "id")?;
        let revision = expected(params, "expected_revision")?;
        self.storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .capture(id, revision, |registry| capture(registry, id))
    }

    fn remove_storage(&self, id: &str, expected_revision: Option<&str>) -> Result<Value> {
        let references = self.core.libraries_for_storage(id)?;
        ensure!(
            references.is_empty(),
            "E_IN_USE: Storage is used by libraries: {}",
            references
                .iter()
                .map(|library| library.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let removed = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .remove_if_current(id, expected_revision)?;
        self.core.remove_location(id)?;
        Ok(serde_json::to_value(removed)?)
    }

    pub(super) fn storage_command(&self, command: &str, params: Value) -> Result<Value> {
        match command {
            "storage.list" => {
                let storage = self
                    .storage
                    .lock()
                    .map_err(|_| anyhow!("Storage state unavailable"))?;
                let mut list = serde_json::to_value(storage.list())?;
                // Write capability is a per-process result of the explicit write test.
                for source in list.as_array_mut().into_iter().flatten() {
                    let id = source["id"].as_str().unwrap_or_default().to_owned();
                    source["write_capability"] =
                        json!(storage.write_capability_at(&id, "").as_str());
                }
                Ok(list)
            }
            "storage.add" => {
                let request: AddStorageRequest =
                    serde_json::from_value(params).context("Invalid storage configuration")?;
                let mut storage = self
                    .storage
                    .lock()
                    .map_err(|_| anyhow!("Storage state unavailable"))?;
                let added = storage.add_for_catalog(request, |id| {
                    Ok(!self.core.libraries_for_storage(id)?.is_empty())
                })?;
                drop(storage);
                self.core.sync_location(&location_of(&added))?;
                Ok(serde_json::to_value(added)?)
            }
            "storage.remove" => self.remove_storage(
                string(&params, "id")?,
                expected(&params, "expected_revision")?,
            ),
            "storage.write_check" => {
                // A write probe must stay on the caller's requested prefix. In
                // particular, a virtual NAS root is not permission to write in a share.
                let id = string(&params, "id")?;
                let prefix = match (params.get("library_id"), params.get("prefix")) {
                    (Some(_), Some(_)) => {
                        anyhow::bail!("E_INVALID: Choose either library_id or prefix")
                    }
                    (Some(_), None) => {
                        let library_id = string(&params, "library_id")
                            .context("E_INVALID: library_id must be a non-empty string")?;
                        let library = self.core.library(library_id)?;
                        ensure!(
                            library.storage_id.as_deref() == Some(id),
                            "E_INVALID: Library does not belong to storage {id}"
                        );
                        library.source_prefix
                    }
                    (None, Some(value)) => value
                        .as_str()
                        .context("E_INVALID: prefix must be a string")?
                        .to_owned(),
                    (None, None) => String::new(),
                };
                check_prefix(&params, &prefix)?;
                let writer =
                    self.storage_snapshot(&params, |storage, id| storage.open_writer(id))?;
                let check = writer.probe_at(&prefix);
                Ok(serde_json::to_value(check)?)
            }
            "storage.probe" => {
                let request: AddStorageRequest =
                    serde_json::from_value(params).context("Invalid storage configuration")?;
                let browser = self
                    .storage
                    .lock()
                    .map_err(|_| anyhow!("Storage state unavailable"))?
                    .open_probe(request)?;
                Ok(serde_json::to_value(browser.check()?)?)
            }
            "storage.check" => {
                let id = string(&params, "id")?;
                let (snapshot, config) = self.storage_snapshot(&params, |storage, id| {
                    let snapshot = storage.open_browser(id);
                    let config = storage
                        .list()
                        .into_iter()
                        .find(|source| source.id == id)
                        .context("E_NOT_FOUND: Storage source does not exist")?;
                    Ok((snapshot, config))
                })?;
                match snapshot {
                    Ok(browser) => Ok(serde_json::to_value(browser.check()?)?),
                    Err(error) => Ok(
                        json!({"id":id,"connected":false,"availability":neb_storage::classify(&error).as_str(),"credential_status":config.credential_status,"checked_at":chrono::Utc::now().to_rfc3339(),"error":format!("{error:#}")}),
                    ),
                }
            }
            "storage.inspect_tls" => Ok(serde_json::to_value(neb_storage::inspect_tls(string(
                &params, "endpoint",
            )?)?)?),
            "storage.browse" => {
                let browser =
                    self.storage_snapshot(&params, |storage, id| storage.open_browser(id))?;
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(200)
                    .clamp(1, 1000) as usize;
                Ok(serde_json::to_value(browser.browse(
                    params.get("prefix").and_then(Value::as_str).unwrap_or(""),
                    limit,
                    params.get("cursor").and_then(Value::as_str),
                )?)?)
            }
            "storage.fetch" => {
                let key = string(&params, "key")?;
                let mut reader =
                    self.storage_snapshot(&params, |storage, id| storage.open_reader(id, key))?;
                let destination = Path::new(string(&params, "destination")?);
                let (size, sha256) = neb_storage::publish_reader(&mut reader, destination, None)?;
                Ok(serde_json::to_value(neb_storage::FetchResult {
                    path: destination.to_string_lossy().into_owned(),
                    size,
                    sha256,
                })?)
            }
            _ => Err(anyhow!("Unknown command: {command}")),
        }
    }
}
