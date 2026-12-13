//! Keep the copy receipt authoritative even if indexing or batch registration
//! fails. Manual library refresh remains the explicit way to reconcile a tree.
use super::{
    import_library_id, import_plan_id, parse_backup_destination, parse_selected_sources,
    process_library_lock, process_scoped_lock, Library, Service,
};
use anyhow::{anyhow, ensure, Result};
use neb_ingest::ImportResult;
use serde_json::{json, Value};
use std::path::Path;

#[cfg(test)]
mod tests;

impl Service {
    pub(super) fn execute_import(&self, params: &Value) -> Result<Value> {
        let plan_id = import_plan_id(params)?;
        let _active = self.import_progress.acquire(plan_id)?;
        // Use scan_library's lock order. An explicitly reviewed binding stays
        // leased across validation, publication, indexing and batch tagging.
        let id = import_library_id(params)?;
        let _scan = id
            .map(|id| process_scoped_lock(&self.data_dir, "scan-locks", id, true))
            .transpose()?;
        let _binding = id
            .map(|id| process_library_lock(&self.data_dir, id, false))
            .transpose()?;
        if let Some((library, source)) = self.remote_import_target(params)? {
            return self.execute_remote_import(&library, &source, params);
        }
        let library = id.map(|id| self.core.library(id)).transpose()?;
        let outcome = {
            let mut ingest = self
                .ingest
                .lock()
                .map_err(|_| anyhow!("Import state unavailable"))?;
            if let Some(target) = &library {
                ingest.validate_local_library(plan_id, Path::new(&target.root))?;
            }
            ingest.execute_with_options(
                plan_id,
                neb_ingest::ExecuteOptions {
                    selected_sources: parse_selected_sources(params)?,
                    backup_destination: parse_backup_destination(params)?,
                    include_likely_duplicates: false,
                    progress: Some(&|progress| self.import_progress.report(progress)),
                    cancel: Some(&self.import_progress.cancel),
                },
            )?
        };
        // The transfer is complete. Do not hold the ingest mutex while other
        // cards are being planned, or turn a metadata error into a copy retry.
        let mut result = serde_json::to_value(&outcome)?;
        if let Err(error) =
            self.index_local_result(library, &outcome, params.get("card_id"), &mut result)
        {
            result["indexing_error"] = json!(format!("{error:#}"));
        }
        Ok(result)
    }

    fn index_local_result(
        &self,
        reviewed: Option<Library>,
        outcome: &ImportResult,
        card: Option<&Value>,
        result: &mut Value,
    ) -> Result<()> {
        let destination = Path::new(&outcome.destination);
        let implicit = reviewed.is_none();
        let library = if let Some(library) = reviewed {
            library
        } else {
            // Legacy local-path callers may omit library_id. Compare the
            // canonical destination to registered roots without stat'ing
            // unrelated mounts or making a remote request.
            let mut candidates: Vec<Library> = self
                .core
                .libraries()?
                .into_iter()
                .filter(|library| library.contains_local_path(destination))
                .collect();
            candidates.sort_unstable_by_key(|library| std::cmp::Reverse(library.root.len()));
            let mut target = None;
            for library in candidates {
                if library
                    .storage_id
                    .as_deref()
                    .map(|id| self.source(id))
                    .transpose()?
                    .is_none_or(|source| source.kind == "local")
                {
                    target = Some(library);
                    break;
                }
            }
            let Some(library) = target else {
                return Ok(());
            };
            library
        };
        let id = &library.id;
        let _scan = implicit
            .then(|| process_scoped_lock(&self.data_dir, "scan-locks", id, true))
            .transpose()?;
        let _binding = implicit
            .then(|| process_library_lock(&self.data_dir, id, false))
            .transpose()?;
        self.check_scan_binding(&library)?;
        ensure!(
            library.contains_local_path(destination),
            "E_CONFLICT: Import destination changed after copying; refresh the library"
        );
        result["library_id"] = json!(id);
        let files = outcome.local_import_files()?;
        // A cancelled transfer can still have fully published files. Account
        // for those rows even though the copy cancellation flag remains set.
        let index = self
            .core
            .index_import_files(id, destination, &files, |done, total| {
                self.import_progress.indexing(&outcome.plan_id, done, total);
            })?;
        result["indexing"] = serde_json::to_value(&index.report)?;
        match self
            .batch_metadata(&library, result, card)
            .and_then(|batch| self.core.record_local_import_batch(&batch, &index))
        {
            Ok(batch) => result["batch"] = serde_json::to_value(batch)?,
            Err(error) => result["batch_error"] = json!(format!("{error:#}")),
        }
        Ok(())
    }
}
