//! Attaching an existing local catalog must retain its photo identities and
//! move its location-relative keys together with the library and workflow rows.
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::{
    delete_orphan_locations, library_row, location_key, path_key, workflows, Core, Library,
    LIBRARY_COLUMNS,
};

/// The storage service has validated and canonicalized the endpoint, root and
/// prefix before adding the library. Re-check their identity against the
/// catalog in the write transaction, without probing the filesystem again.
pub(super) fn matches_local_source(
    db: &Connection,
    storage_id: &str,
    prefix: &str,
    library_root: &str,
) -> Result<bool> {
    let location: Option<(String, String)> = db
        .query_row(
            "SELECT endpoint,root FROM locations WHERE id=?1 AND kind='local'",
            [storage_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((endpoint, source_root)) = location else {
        return Ok(false);
    };
    let mut resolved = PathBuf::from(endpoint);
    for key in [source_root.as_str(), prefix]
        .into_iter()
        .filter(|s| !s.is_empty())
    {
        for part in key.split('/') {
            ensure!(
                !matches!(part, "" | "." | "..") && !part.contains(['\\', ':', '\0']),
                "E_INVALID: Invalid local storage directory"
            );
            resolved.push(part);
        }
    }
    ensure!(
        dunce::simplified(&resolved)
            .to_str()
            .is_some_and(|root| path_key(root) == path_key(library_root)),
        "E_CONFLICT: Local storage does not resolve to this library directory"
    );
    Ok(true)
}

/// Rebuild from original catalog paths in both directions, so round trips
/// never double a prefix. No reads from offline or trashed originals.
pub(super) fn refresh_local_keys(db: &Connection, library: &Library) -> Result<()> {
    let rows: Vec<(String, String)> = {
        let mut statement =
            db.prepare("SELECT id,path FROM assets WHERE library_id=?1 AND source_key IS NULL")?;
        let mapped = statement.query_map([&library.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut update = db.prepare("UPDATE assets SET key=?1 WHERE id=?2")?;
    let root = Path::new(&library.root);
    for (asset_id, path) in rows {
        update.execute(params![
            location_key(&library.source_prefix, root, Path::new(&path)),
            asset_id,
        ])?;
    }
    Ok(())
}

impl Core {
    pub fn bind_storage(
        &self,
        library_id: &str,
        storage_id: &str,
        prefix: &str,
    ) -> Result<Library> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut library = tx
            .query_row(
                &format!("SELECT {LIBRARY_COLUMNS} FROM libraries WHERE id=?1"),
                [library_id],
                library_row,
            )
            .optional()?
            .context("E_NOT_FOUND: Library does not exist")?;
        ensure!(
            library
                .storage_id
                .as_deref()
                .is_none_or(|id| id == storage_id && library.source_prefix == prefix),
            "E_CONFLICT: This library already belongs to a different storage directory"
        );
        let local = matches_local_source(&tx, storage_id, prefix, &library.root)?;
        let rekey = library.source_prefix != prefix;
        library.storage_id = Some(storage_id.into());
        library.location_id = Some(storage_id.into());
        library.source_prefix = prefix.into();
        if local {
            let remote: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE library_id=?1 AND source_key IS NOT NULL)",
                [library_id],
                |row| row.get(0),
            )?;
            ensure!(
                !remote,
                "E_CONFLICT: Cannot attach remote assets to a local directory"
            );
            if rekey {
                refresh_local_keys(&tx, &library)?;
            }
            workflows::preserve_local_source(&tx, &library)?;
        }
        tx.execute(
            "UPDATE libraries SET storage_id=?1,source_prefix=?2,location_id=?1 WHERE id=?3",
            params![storage_id, prefix, library_id],
        )?;
        delete_orphan_locations(&tx)?;
        tx.commit()?;
        Ok(library)
    }
}
