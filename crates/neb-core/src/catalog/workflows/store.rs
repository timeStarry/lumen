use anyhow::{ensure, Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use super::{Binding, Core, Create, Update, Workflow};
use crate::catalog::{
    path_key,
    query::{folder_key_range, AssetQuery, BROWSABLE_SOURCE},
    Library,
};

const SELECT: &str = "SELECT w.id,w.name,w.library_id,coalesce(l.name,w.library_name),
    l.id IS NULL,w.folder,w.import_batch_id,w.stages_json,w.completed,w.archived,
    w.revision,w.created_at,w.updated_at
    FROM workflow_jobs w LEFT JOIN libraries l
      ON l.id=w.library_id AND l.hidden=0
      AND w.bound_source=json_array(l.root_key,l.storage_id,l.source_prefix)";

/// Only explicit local relocation or a same-root local storage conversion
/// preserves the original asset identities. Never reconnect a detached job.
pub(in crate::catalog) fn preserve_local_source(db: &Connection, library: &Library) -> Result<()> {
    db.execute(
        "UPDATE workflow_jobs SET bound_source=json_array(?1,?2,?3)
         WHERE library_id=?4 AND bound_source=(
             SELECT json_array(root_key,storage_id,source_prefix) FROM libraries
             WHERE id=?4 AND (storage_id IS NULL
                 OR storage_id IN (SELECT id FROM locations WHERE kind='local')))",
        params![
            path_key(&library.root),
            library.storage_id,
            library.source_prefix,
            library.id
        ],
    )?;
    Ok(())
}

/// Verify in the same read transaction as the photo query, including on
/// snapshot-cache hits. A preflight workflow.get alone could race a rebind.
pub(in crate::catalog) fn verify_scope(db: &Connection, args: &AssetQuery) -> Result<()> {
    let Some(id) = &args.workflow_id else {
        return Ok(());
    };
    let current: bool = db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM workflow_jobs w JOIN libraries l ON l.id=w.library_id
            WHERE w.id=?1 AND w.library_id=?2 AND w.folder IS nullif(?3,'')
              AND w.import_batch_id IS ?4 AND l.hidden=0
              AND w.bound_source=json_array(l.root_key,l.storage_id,l.source_prefix)
              AND (w.import_batch_id IS NULL OR EXISTS(
                  SELECT 1 FROM import_batches b WHERE b.id=w.import_batch_id AND b.library_id=l.id)))",
        params![id, args.library_id, args.folder, args.import_batch_id],
        |r| r.get(0),
    )?;
    ensure!(
        current,
        "E_CONFLICT: The photo query no longer matches the workflow source"
    );
    Ok(())
}

/// One snapshot and at most two statements regardless of the number of jobs.
/// Batch counts use the import index. No photo metadata or marks are loaded.
pub(super) fn load(db: &Connection, id: Option<&str>) -> Result<Vec<Workflow>> {
    let mut statement = db.prepare(&match id {
        Some(_) => format!("{SELECT} WHERE w.id=?"),
        None => format!("{SELECT} ORDER BY w.updated_at DESC,w.id"),
    })?;
    let mut rows = statement.query(rusqlite::params_from_iter(id))?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let stages: Vec<String> = serde_json::from_str(&row.get::<_, String>(7)?)
            .context("E_SCHEMA: Invalid workflow stages")?;
        let completed: usize = row.get(8)?;
        ensure!(
            completed <= stages.len() && (1..=12).contains(&stages.len()),
            "E_SCHEMA: Invalid workflow progress"
        );
        items.push(Workflow {
            id: row.get(0)?,
            name: row.get(1)?,
            library_id: row.get(2)?,
            library_name: row.get(3)?,
            source_unavailable: row.get(4)?,
            folder: row.get(5)?,
            import_batch_id: row.get(6)?,
            batch: None,
            stages,
            completed,
            archived: row.get(9)?,
            revision: row.get(10)?,
            created_at: row.get(11)?,
            updated_at: row.get(12)?,
        });
    }
    let batch_ids: Vec<_> = items
        .iter()
        .filter(|w| !w.source_unavailable)
        .filter_map(|w| w.import_batch_id.as_deref())
        .collect();
    if !batch_ids.is_empty() {
        let batches = Core::batches_for_ids(db, &batch_ids)?;
        for item in items.iter_mut().filter(|w| !w.source_unavailable) {
            if let Some(id) = &item.import_batch_id {
                item.batch = batches
                    .get(id)
                    .filter(|b| b.library_id == item.library_id)
                    .cloned();
                item.source_unavailable = item.batch.is_none();
            }
        }
    }
    Ok(items)
}

pub(super) fn get(db: &Connection, id: &str) -> Result<Workflow> {
    load(db, Some(id))?
        .pop()
        .context("E_NOT_FOUND: Workflow does not exist")
}

fn has_photos(db: &Connection, args: &Create, prefix: &str) -> Result<bool> {
    // Use the same key bounds as asset.list. Never resolve a path on disk
    // or call Core::library() while already holding the catalog mutex.
    let library = &args.library_id;
    let base = format!(
        "SELECT 1 FROM assets WHERE library_id=?1 AND trashed_at IS NULL AND {BROWSABLE_SOURCE}"
    );
    Ok(if let Some(folder) = &args.folder {
        let (start, end) = folder_key_range(prefix, folder);
        db.query_row(
            &format!("SELECT EXISTS({base} AND key>=?2 AND key<?3)"),
            params![library, start, end],
            |r| r.get(0),
        )?
    } else if let Some(batch) = &args.import_batch_id {
        db.query_row(
            &format!(
                "SELECT EXISTS({base} AND import_batch_id=?2)
                 AND EXISTS(SELECT 1 FROM import_batches WHERE library_id=?1 AND id=?2)"
            ),
            params![library, batch],
            |r| r.get(0),
        )?
    } else {
        db.query_row(&format!("SELECT EXISTS({base})"), [library], |r| r.get(0))?
    })
}

pub(super) fn create(db: &Connection, args: Create) -> Result<Workflow> {
    let binding = db
        .query_row(
            "SELECT root,storage_id,source_prefix FROM libraries WHERE id=?1 AND hidden=0",
            [&args.library_id],
            |r| {
                Ok(Binding {
                    root: r.get(0)?,
                    storage_id: r.get(1)?,
                    source_prefix: r.get(2)?,
                })
            },
        )
        .optional()?
        .context("E_NOT_FOUND: Library does not exist")?;
    // Inputs are equality guards only. Never use a caller-supplied root as
    // a filesystem path, a database value, or an alternate source.
    if let Some(expected) = &args.expected_binding {
        ensure!(
            expected == &binding,
            "E_CONFLICT: Library binding changed. Select the source again"
        );
    }
    ensure!(
        has_photos(db, &args, &binding.source_prefix)?,
        "E_NOT_FOUND: No indexed photos in this source"
    );
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO workflow_jobs(id,name,library_id,library_name,bound_source,folder,
            import_batch_id,stages_json,created_at,updated_at)
         SELECT ?1,?2,id,name,json_array(root_key,storage_id,source_prefix),?4,?5,?6,?7,?7
         FROM libraries WHERE id=?3",
        params![
            id,
            args.name,
            args.library_id,
            args.folder,
            args.import_batch_id,
            serde_json::to_string(&args.stages)?,
            Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
        ],
    )?;
    get(db, &id)
}

pub(super) fn update(db: &Connection, args: Update) -> Result<Workflow> {
    ensure!(
        !args.id.trim().is_empty() && args.expected_revision > 0,
        "E_INVALID: A workflow ID and a positive revision are required"
    );
    let mut job = get(db, &args.id)?;
    if job.apply(args)? {
        job.updated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
        let changed = db.execute(
            "UPDATE workflow_jobs SET name=?1,stages_json=?2,completed=?3,archived=?4,
             updated_at=?5,revision=revision+1 WHERE id=?6 AND revision=?7",
            params![
                job.name,
                serde_json::to_string(&job.stages)?,
                job.completed,
                job.archived,
                job.updated_at,
                job.id,
                job.revision
            ],
        )?;
        ensure!(changed == 1, "E_CONFLICT: Workflow changed during update");
        job.revision += 1;
    }
    Ok(job)
}
