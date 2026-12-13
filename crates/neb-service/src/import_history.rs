//! Import history is a local journal snapshot. It must never wait for the
//! plan/transfer mutex or contact the destination to populate a link.
use super::{import_flag, Service};
use anyhow::Result;
use neb_ingest::{ImportResult, IngestService};
use serde::Serialize;
use serde_json::{json, Value};

#[cfg(test)]
mod tests;

#[derive(Default, Serialize)]
struct ReceiptCounts {
    copied: usize,
    duplicate: usize,
    likely_duplicate: usize,
    failed: usize,
    total: usize,
}

fn summarize(mut result: ImportResult) -> Result<Value> {
    // The legacy duplicate counter combines exact and likely matches. Count
    // actual receipts, including unknown states in total, so clients can still
    // detect incomplete or unrecognized receipts after success rows are elided.
    let mut counts = ReceiptCounts::default();
    result.items.retain(|item| {
        counts.total += 1;
        match item.status.as_str() {
            "copied" => counts.copied += 1,
            "duplicate" => counts.duplicate += 1,
            "likely_duplicate" => counts.likely_duplicate += 1,
            "failed" => counts.failed += 1,
            _ => {}
        }
        item.status == "failed"
    });
    let mut value = serde_json::to_value(result)?;
    value["receipt_counts"] = json!(counts);
    Ok(value)
}

impl Service {
    pub(super) fn import_history(&self, params: &Value) -> Result<Value> {
        let summary = import_flag(params, "summary", false)?;
        let mut rows = IngestService::read_history(&self.data_dir.join("ingest"), |job| {
            if summary {
                summarize(job)
            } else {
                Ok(serde_json::to_value(job)?)
            }
        })?;
        if summary && !rows.is_empty() {
            self.link_import_batches(&mut rows);
        }
        Ok(Value::Array(rows))
    }

    fn link_import_batches(&self, rows: &mut [Value]) {
        // Batch registration follows the final receipt. Only an exact match
        // in the local catalog justifies offering to open a batch. The
        // journal must remain useful even if the catalog is busy or missing.
        let ids: Vec<_> = rows.iter().filter_map(|row| row["id"].as_str()).collect();
        let Ok(batches) = neb_core::Core::history_batches(&self.data_dir.join("catalog"), &ids)
        else {
            return;
        };
        for row in rows {
            let Some(batch) = row["id"].as_str().and_then(|id| batches.get(id)) else {
                continue;
            };
            if row["started_at"] == batch.started_at && row["source"] == batch.source {
                row["library_id"] = json!(batch.library_id);
                row["batch"] = json!(batch);
            }
        }
    }
}
