//! Low-priority rendering of grid previews for local photos after indexing, so the first
//! scroll through a new library reads cached tiers instead of decoding on demand.
use super::*;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PregenerateReport {
    pub rendered: usize,
    pub cached: usize,
    pub failed: usize,
    pub skipped: usize,
    pub skip_reason: Option<&'static str>,
    pub cancelled: bool,
}

impl PregenerateReport {
    pub fn processed(&self) -> usize {
        self.rendered + self.cached + self.failed + self.skipped
    }
}

enum Outcome {
    Rendered,
    Cached,
    Skipped,
}

impl Service {
    /// Renders `tier` (cropped, as the grid shows it) for every local photo of a library
    /// that has no cached copy. Remote photos are excluded, so nothing is downloaded.
    pub fn pregenerate_previews(
        &self,
        library_id: &str,
        tier: PreviewTier,
        cancel: &AtomicBool,
    ) -> Result<PregenerateReport, CommandError> {
        self.pregenerate_previews_with_report(library_id, tier, cancel, |_, _| {})
    }

    /// Compatibility adapter for callers that only need coarse progress.
    pub fn pregenerate_previews_with_progress(
        &self,
        library_id: &str,
        tier: PreviewTier,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(usize, usize),
    ) -> Result<PregenerateReport, CommandError> {
        self.pregenerate_previews_with_report(library_id, tier, cancel, |report, total| {
            let done = report.processed();
            if done == total || done.is_multiple_of(4) {
                on_progress(done, total);
            }
        })
    }

    /// Reports an exact snapshot between photos. The transport owns event throttling.
    pub fn pregenerate_previews_with_report(
        &self,
        library_id: &str,
        tier: PreviewTier,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(PregenerateReport, usize),
    ) -> Result<PregenerateReport, CommandError> {
        let _operation = self.update_gate.enter()?;
        if !tier.is_grid() {
            return Err(CommandError {
                code: "E_INVALID",
                message: "Pregeneration renders grid tiers only".into(),
            });
        }
        let mut report = PregenerateReport::default();
        if cancel.load(Ordering::Acquire) {
            report.cancelled = true;
            return Ok(report);
        }
        self.core.library(library_id)?;
        let ids = self.core.local_asset_ids(library_id)?;
        let total = ids.len();
        on_progress(report, total);
        if total == 0 {
            report.skip_reason = Some("no_local_assets");
            return Ok(report);
        }
        if self.cache.preview_policy()? == "memory_only" {
            report.skipped = total;
            report.skip_reason = Some("memory_only");
            on_progress(report, total);
            return Ok(report);
        }
        for id in ids {
            if cancel.load(Ordering::Acquire) {
                report.cancelled = true;
                break;
            }
            // Take the same locks as an on-demand preview. Recheck eligibility because
            // the library may have been rescanned or relocated since the initial query.
            let outcome = self.preview_entry(&id, || {
                let asset = self.core.asset(&id)?;
                if asset.library_id != library_id
                    || asset.source_key.is_some()
                    || asset.availability == "missing"
                {
                    return Ok(Outcome::Skipped);
                }
                let (path, fp) = self.core.preview_fingerprint_with_path(&id, false)?;
                let key = Self::format_local_preview_key(&asset, &fp, tier, false);
                if self.cache.has_preview(&key)? {
                    return Ok(Outcome::Cached);
                }
                // A visible preview may still be waiting in the asynchronous disk writer.
                // Reuse its pixels without evicting other on-screen items from memory.
                let image = match self.previews.get(&key) {
                    Some(image) => image,
                    None => self
                        .core
                        .preview_image_for_resolved(&asset, &path, &fp, tier, false, false)?,
                };
                self.cache.preview_put(&key, &image.to_envelope())?;
                Ok(Outcome::Rendered)
            });
            match outcome {
                Ok(Outcome::Rendered) => report.rendered += 1,
                Ok(Outcome::Cached) => report.cached += 1,
                Ok(Outcome::Skipped) => report.skipped += 1,
                Err(error) if error.code == "E_NOT_FOUND" => report.skipped += 1,
                Err(_) => report.failed += 1,
            }
            on_progress(report, total);
        }
        Ok(report)
    }
}
