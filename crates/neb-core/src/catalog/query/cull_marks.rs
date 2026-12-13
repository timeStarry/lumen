//! Read a frozen review queue by file ID, independently of the grid's current
//! sort, filters, pair representative or library. Never inspect the originals.
use std::collections::{hash_map::Entry, HashMap, HashSet};

use anyhow::{ensure, Result};
use rusqlite::{params_from_iter, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{super::parse, page, Core};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    ids: Vec<String>,
    #[serde(default)]
    include_items: bool,
}

#[derive(Serialize)]
struct Mark<'a> {
    id: &'a String,
    flag: &'a str,
}

fn validate(ids: &[String]) -> Result<()> {
    ensure!(
        (1..=1000).contains(&ids.len()),
        "E_INVALID: A culling query must contain 1 to 1000 asset IDs"
    );
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        // Use the same identifiers accepted by the native preview protocol.
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && seen.insert(id),
            "E_INVALID: Invalid or duplicate culling asset ID"
        );
    }
    Ok(())
}

fn flags(read: &Transaction<'_>, ids: &[String]) -> Result<HashMap<String, String>> {
    let placeholders = vec!["?"; ids.len()].join(",");
    let mut statement = read.prepare(&format!(
        "SELECT id,flag FROM assets WHERE trashed_at IS NULL AND id IN ({placeholders})"
    ))?;
    let flags = statement
        .query_map(params_from_iter(ids), |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(flags)
}

impl Core {
    pub(in crate::catalog) fn cull_marks(&self, params: Value) -> Result<Value> {
        let Request { ids, include_items } = parse(params)?;
        validate(&ids)?;
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        let flags = flags(&read, &ids)?;
        let mut marks = Vec::new();
        let mut missing = Vec::new();
        for id in &ids {
            match flags.get(id).map(String::as_str) {
                Some(flag @ ("pick" | "reject")) => marks.push(Mark { id, flag }),
                Some(_) => {}
                None => missing.push(id),
            }
        }

        let mut pairs = HashMap::new();
        let mut assets = Vec::new();
        if include_items && !marks.is_empty() {
            let page_ids: Vec<_> = marks.iter().map(|mark| mark.id).collect();
            assets = page::load(&read, &page_ids)?;
            // Resolve full-library ambiguity and import-batch boundaries in the
            // very same SQLite snapshot as the flags, including offline files.
            for asset in &assets {
                if let Entry::Vacant(entry) = pairs.entry(asset.library_id.clone()) {
                    let index = self.library_pairs(&read, entry.key())?;
                    entry.insert(index);
                }
            }
        }
        drop(read);
        drop(db);

        let mut result = json!({ "checked": ids.len(), "marks": marks, "missing": missing });
        if include_items {
            result["items"] = Value::Array(page::render(assets, |asset| {
                pairs.get(&asset.library_id).map(AsRef::as_ref)
            })?);
        }
        Ok(result)
    }
}
