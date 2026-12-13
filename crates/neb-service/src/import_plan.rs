//! A cancellable review is a read-only operation, independent of import.execute.
use super::{
    import_flag, import_library_id, parse_backup_destination, storage_commands, string, Service,
};
use anyhow::{ensure, Context, Result};
use neb_ingest::{IngestService, KnownAsset, OrganizeRules, PlanOptions, RemoteLibrary};
use serde_json::{json, Value};

mod scans;
pub(super) use scans::Tracker;

impl Service {
    pub(super) fn plan_import(&self, params: &Value) -> Result<Value> {
        // Register first so another window can stop an obsolete request even
        // if a transfer or a prior review is still holding the ingest lock.
        let scan = self.plan_scans.begin(params)?;
        let mut ingest = scan.lock(&self.ingest, "Import")?;
        let mut issued = None;
        let result = self.review_import(&mut ingest, &scan, params, &mut issued);
        Self::finish_review(&mut ingest, scan, issued, result)
    }

    fn finish_review(
        ingest: &mut IngestService,
        scan: scans::Attempt<'_>,
        issued: Option<String>,
        result: Result<Value>,
    ) -> Result<Value> {
        let result = scan.finish(result);
        if result.is_err() {
            // Cancellation can win after the final read, while producing the
            // response. Never hand out or retain an executable plan in that case.
            if let Some(id) = issued {
                ingest.discard_plan(&id);
            }
        }
        result
    }

    fn review_import(
        &self,
        ingest: &mut IngestService,
        scan: &scans::Attempt<'_>,
        params: &Value,
        issued: &mut Option<String>,
    ) -> Result<Value> {
        let rules = match params.get("rules").filter(|rules| !rules.is_null()) {
            Some(rules) => serde_json::from_value::<OrganizeRules>(rules.clone())
                .context("E_INVALID: Invalid import organization rules")?,
            None => OrganizeRules::from_legacy_layout(
                params
                    .get("layout")
                    .and_then(Value::as_str)
                    .unwrap_or("preserve"),
            )?,
        };
        let deduplicate = import_flag(params, "deduplicate", true)?;
        let backup = parse_backup_destination(params)?;
        // Only an import targeting a registered library may depend on the
        // storage registry. A direct local target should not wait for it.
        if import_library_id(params)?.is_some() {
            scan.lock(&self.storage, "Storage")?.refresh()?;
        }
        scan.check()?;
        let remote = self.remote_import_target(params)?;
        scan.update(None);
        let report = |progress| scan.update(Some(progress));
        let options = if let Some(token) = scan.token() {
            PlanOptions {
                progress: Some(&report),
                cancel: Some(token),
            }
        } else {
            PlanOptions::default()
        };
        let plan = if let Some((library, source)) = &remote {
            storage_commands::check_prefix(params, &library.source_prefix)?;
            ensure!(
                storage_commands::expected(params, "expected_revision")?
                    .is_none_or(|revision| revision == source.revision),
                "E_CONFLICT: Storage location changed; review the import plan again"
            );
            let known = if deduplicate {
                self.core
                    .import_known_assets(&library.id)?
                    .into_iter()
                    .map(|(key, size, sha256, filename, captured_at)| KnownAsset {
                        key,
                        size,
                        sha256,
                        filename,
                        captured_at,
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            scan.check()?;
            ingest.plan_remote_library_with_progress(
                string(params, "source")?,
                RemoteLibrary {
                    id: &library.id,
                    prefix: &library.source_prefix,
                    location: source,
                },
                &rules,
                deduplicate,
                &known,
                backup.as_deref(),
                options,
            )?
        } else {
            ingest.plan_with_progress(
                string(params, "source")?,
                string(params, "destination")?,
                &rules,
                deduplicate,
                backup.as_deref(),
                options,
            )?
        };
        *issued = Some(plan.id.clone());
        scan.check()?;
        let mut value = serde_json::to_value(plan)?;
        if let Some((library, source)) = remote {
            value["library_id"] = json!(library.id);
            value["write_capability"] = json!(scan
                .lock(&self.storage, "Storage")?
                .write_capability_at(&source.id, &library.source_prefix)
                .as_str());
        }
        Ok(value)
    }
}
