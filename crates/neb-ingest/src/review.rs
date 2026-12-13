//! A reviewed plan is a one-use capability. Validate the caller's choices
//! before creating output directories, probing remote writes or journaling.
use super::{
    capture_group, extension_role, prospective_root, ExecuteOptions, ImportItem, IngestService,
    ReviewedDestination, ReviewedImport,
};
use super::{ImportPlan, KnownAsset, OrganizeRules, PlanOptions};
use anyhow::{bail, ensure, Context, Result};
use neb_storage::ScopedSource;
use std::{collections::HashSet, fs, path::Path};

mod retention;

/// Bind an interactive review to a specific library and connection. A new
/// account on the same URL and prefix may refer to entirely different files.
pub struct RemoteLibrary<'a> {
    pub id: &'a str,
    pub prefix: &'a str,
    pub location: &'a neb_storage::StorageConfig,
}

pub(super) struct LibraryBinding {
    id: String,
    revision: String,
}

impl IngestService {
    pub fn plan_remote_library(
        &mut self,
        source: impl AsRef<Path>,
        target: RemoteLibrary<'_>,
        rules: &OrganizeRules,
        deduplicate: bool,
        known: &[KnownAsset],
        backup: Option<&Path>,
    ) -> Result<ImportPlan> {
        self.plan_remote_library_with_progress(
            source,
            target,
            rules,
            deduplicate,
            known,
            backup,
            PlanOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn plan_remote_library_with_progress(
        &mut self,
        source: impl AsRef<Path>,
        target: RemoteLibrary<'_>,
        rules: &OrganizeRules,
        deduplicate: bool,
        known: &[KnownAsset],
        backup: Option<&Path>,
        options: PlanOptions<'_>,
    ) -> Result<ImportPlan> {
        let plan = self.plan_remote_with_progress(
            source,
            &target.location.id,
            target.prefix,
            rules,
            deduplicate,
            known,
            backup,
            options,
        )?;
        let review = self
            .plans
            .get_mut(&plan.id)
            .context("Missing remote review")?;
        let ReviewedDestination::Remote { binding, .. } = &mut review.destination else {
            bail!("Invalid remote destination");
        };
        *binding = Some(LibraryBinding {
            id: target.id.to_owned(),
            revision: target.location.revision.clone(),
        });
        Ok(plan)
    }

    pub fn reviewed_connection(&self, plan_id: &str, library_id: &str) -> Result<&str> {
        let review = self.reviewed(plan_id)?;
        match &review.destination {
            ReviewedDestination::Remote {
                binding: Some(binding),
                ..
            } if binding.id == library_id => Ok(&binding.revision),
            _ => bail!("E_INVALID: This plan does not target the selected remote library"),
        }
    }

    pub(super) fn validate_writer_revision(&self, plan_id: &str, revision: &str) -> Result<()> {
        if let ReviewedDestination::Remote {
            binding: Some(binding),
            ..
        } = &self.reviewed(plan_id)?.destination
        {
            ensure!(
                binding.revision == revision,
                "E_CONFLICT: Storage location changed; review the import plan again"
            );
        }
        Ok(())
    }

    fn reviewed(&self, plan_id: &str) -> Result<&ReviewedImport> {
        self.plans
            .get(plan_id)
            .context("E_INVALID: Plan not found; it may have expired or already been used. Review a fresh import plan in this session")
    }

    /// Reject a stale library selection before the service initiates a write
    /// probe. A single storage connection can contain multiple libraries.
    pub fn validate_remote_execution(
        &self,
        plan_id: &str,
        location_id: &str,
        prefix: &str,
        options: &ExecuteOptions<'_>,
    ) -> Result<()> {
        self.reviewed_remote_matches(plan_id, location_id, prefix, options)
            .map(drop)
    }

    /// Validate the request and return the exact catalog matches it would skip
    /// as (reviewed destination key, byte length, SHA-256). Same-batch and
    /// likely matches have no previously verified catalog row to recheck.
    pub fn reviewed_remote_matches(
        &self,
        plan_id: &str,
        location_id: &str,
        prefix: &str,
        options: &ExecuteOptions<'_>,
    ) -> Result<Vec<(&str, u64, &str)>> {
        let reviewed = self.reviewed(plan_id)?;
        ensure!(
            reviewed.plan.destination_location.as_deref() == Some(location_id)
                && reviewed.plan.destination_prefix == prefix.trim_matches('/'),
            "E_INVALID: This plan does not target the selected remote library"
        );
        let (_, selection) = validate_options(reviewed, options)?;
        let ReviewedDestination::Remote {
            catalog_matches, ..
        } = &reviewed.destination
        else {
            bail!("E_INVALID: This plan does not target a remote library");
        };
        let mut matches = Vec::new();
        if catalog_matches.is_empty() {
            return Ok(matches);
        }
        for (index, item) in reviewed.plan.items.iter().enumerate() {
            if selection.as_ref().is_some_and(|mask| !mask[index])
                || !catalog_matches.contains(&item.source_relative_path)
            {
                continue;
            }
            let key = item
                .duplicate_path
                .as_deref()
                .context("E_CONFLICT: Missing duplicate key; review a fresh import plan")?;
            matches.push((key, item.size, item.sha256.as_str()));
        }
        Ok(matches)
    }

    pub fn validate_local_library(&self, plan_id: &str, library_root: &Path) -> Result<()> {
        let reviewed = self.reviewed(plan_id)?;
        ensure!(
            matches!(reviewed.destination, ReviewedDestination::Local(_))
                && Path::new(&reviewed.plan.destination)
                    .starts_with(fs::canonicalize(library_root)?),
            "E_INVALID: This plan does not target the selected local library"
        );
        Ok(())
    }

    pub(super) fn take_reviewed(
        &mut self,
        plan_id: &str,
        location_id: Option<&str>,
        options: &ExecuteOptions<'_>,
    ) -> Result<(ReviewedImport, usize, ScopedSource)> {
        let reviewed = self.reviewed(plan_id)?;
        ensure!(
            reviewed.plan.destination_location.as_deref() == location_id,
            "E_INVALID: This plan does not target the selected destination"
        );
        let (source, selection) = validate_options(reviewed, options)?;
        let mut reviewed = self.plans.remove(plan_id).expect("plan was just validated");
        self.plan_order.retain(|id| id != plan_id);
        let count = reviewed.plan.items.len();
        if let Some(selection) = selection {
            let mut selected = selection.into_iter();
            reviewed
                .plan
                .items
                .retain(|_| selected.next().unwrap_or(false));
        }
        let skipped = count - reviewed.plan.items.len();
        Ok((reviewed, skipped, source))
    }
}

fn validate_options(
    reviewed: &ReviewedImport,
    options: &ExecuteOptions<'_>,
) -> Result<(ScopedSource, Option<Vec<bool>>)> {
    let plan = &reviewed.plan;
    let source = Path::new(&plan.source);
    ensure!(
        fs::canonicalize(source)? == source,
        "Import source changed after planning"
    );
    let source = ScopedSource::open(source)?;
    ensure!(
        source.identity()? == reviewed.source_identity,
        "E_INVALID: Import source changed after planning; review the selected card again"
    );
    if let ReviewedDestination::Local(prepared) = &reviewed.destination {
        prepared.validate()?;
        let destination = Path::new(&plan.destination);
        ensure!(
            prospective_root(destination)? == destination,
            "Import destination changed after planning"
        );
    }
    if let Some((root, prepared)) = &reviewed.backup {
        prepared.validate()?;
        ensure!(
            prospective_root(root)? == *root,
            "Backup destination changed after planning"
        );
    }
    if let Some(requested) = &options.backup_destination {
        let Some((root, _)) = &reviewed.backup else {
            bail!("E_INVALID: Review the backup destination in a new plan before executing");
        };
        ensure!(
            prospective_root(requested)? == *root,
            "E_INVALID: Backup destination does not match the reviewed plan"
        );
    }
    let selection = options
        .selected_sources
        .as_ref()
        .map(|selected| selection_mask(&plan.items, selected))
        .transpose()?;
    Ok((source, selection))
}

/// The only implicit addition to a subset is a same-directory, same-stem
/// XMP sidecar. Picking a JPEG must not also copy the unchecked RAW or video.
fn selection_mask(items: &[ImportItem], selected: &HashSet<String>) -> Result<Vec<bool>> {
    ensure!(
        !selected.is_empty(),
        "E_INVALID: Select at least one item to import"
    );
    let mut unmatched: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let mut groups = HashSet::new();
    let mut direct = Vec::with_capacity(items.len());
    for item in items {
        let by_absolute = unmatched.remove(item.source.as_str());
        let by_relative = unmatched.remove(item.source_relative_path.as_str());
        let matched = by_absolute || by_relative;
        direct.push(matched);
        if matched && extension_role(&item.source_relative_path) != "xmp" {
            groups.insert(capture_group(&item.source_relative_path));
        }
    }
    ensure!(
        unmatched.is_empty(),
        "E_INVALID: Selected files are not in the reviewed import plan"
    );
    for (item, matched) in items.iter().zip(&mut direct) {
        if !*matched && extension_role(&item.source_relative_path) == "xmp" {
            *matched = groups.contains(&capture_group(&item.source_relative_path));
        }
    }
    Ok(direct)
}
