//! A review category partitions the displayed photos, not the two underlying
//! files. Ordinary EXIF, flag, batch and search filters still run first.
use std::collections::HashSet;
use std::sync::Arc;

use anyhow::Result;
use rusqlite::{params_from_iter, Transaction};
use serde::Deserialize;

use super::{ListSnapshot, PairIndex, QueryParts};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReviewState {
    Pick,
    Reject,
    Rated,
    Unmarked,
}

impl ReviewState {
    pub(super) fn for_photo(flag: &str, rating: i64) -> Self {
        match flag {
            "pick" => Self::Pick,
            "reject" => Self::Reject,
            _ if rating > 0 => Self::Rated,
            _ => Self::Unmarked,
        }
    }
}

pub(super) fn snapshot(
    db: &Transaction<'_>,
    parts: &QueryParts,
    pairs: Arc<PairIndex>,
    state: ReviewState,
) -> Result<ListSnapshot> {
    let mut statement = db.prepare(&format!(
        "SELECT id,flag,rating FROM assets WHERE {} ORDER BY {}",
        parts.where_sql, parts.order
    ))?;
    let mut rows = statement.query(params_from_iter(parts.where_params.iter()))?;
    let mut ids = Vec::new();
    let mut matches = HashSet::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if ReviewState::for_photo(row.get_ref(1)?.as_str()?, row.get(2)?) == state {
            matches.insert(id.clone());
        }
        ids.push(id);
    }
    let mut displayed = pairs.collapse(ids.clone());
    displayed.retain(|id| matches.contains(id));
    // Only keep members from the original query. If the query itself was
    // RAW-only, a qualifying RAW must not pull the JPEG back into its totals.
    let shown_pairs: HashSet<_> = displayed
        .iter()
        .filter_map(|id| pairs.group_key(id))
        .collect();
    for id in ids {
        if let Some(group) = pairs.group_key(&id) {
            if shown_pairs.contains(group) {
                matches.insert(id);
            } else {
                matches.remove(&id);
            }
        }
    }
    Ok(ListSnapshot {
        file_total: matches.len(),
        review_members: Some(matches),
        displayed,
        pairs,
    })
}
