//! Count the grid's current scope in one pass. Applying a drill-down filter
//! happens before pair collapse, so either qualifying member can match a bin.
use std::collections::HashMap;

use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use rusqlite::Rows;
use serde_json::{json, Value};

use super::{AssetQuery, ListSnapshot, ReviewState};

type Range = (&'static str, f64, Option<f64>);
const FOCAL: [Range; 6] = [
    ("≤23", 0.0, Some(23.99)),
    ("24–35", 24.0, Some(35.99)),
    ("36–50", 36.0, Some(50.99)),
    ("51–85", 51.0, Some(85.99)),
    ("86–135", 86.0, Some(135.99)),
    ("136+", 136.0, None),
];
const ISO: [Range; 7] = [
    ("≤100", 0.0, Some(100.0)),
    ("200", 101.0, Some(200.0)),
    ("400", 201.0, Some(400.0)),
    ("800", 401.0, Some(800.0)),
    ("1600", 801.0, Some(1600.0)),
    ("3200", 1601.0, Some(3200.0)),
    ("6400+", 3201.0, None),
];

/// A valid group has at most two members. Remember just the first member's
/// bucket per dimension, with zero denoting no value. No per-bin sets of IDs.
#[derive(Default)]
struct Seen {
    day: usize,
    camera: usize,
    lens: usize,
    focal: usize,
    iso: usize,
}

#[derive(Default)]
struct Labels(HashMap<String, (usize, u64)>);

impl Labels {
    fn record(&mut self, name: Option<&str>, previous: &mut usize) {
        let Some(name) = name.filter(|name| !name.trim().is_empty()) else {
            return;
        };
        let next = self.0.len() + 1;
        let (slot, count) = match self.0.get_mut(name) {
            Some(entry) => entry,
            None => self.0.entry(name.to_owned()).or_insert((next, 0)),
        };
        if *previous != *slot {
            *count += 1;
            *previous = *slot;
        }
    }

    fn entries(self) -> Vec<(String, u64)> {
        self.0
            .into_iter()
            .map(|(name, (_, count))| (name, count))
            .collect()
    }

    fn ranked(self) -> Vec<Value> {
        let mut rows = self.entries();
        rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rows.into_iter()
            .take(12)
            .map(|(name, count)| json!({"name":name,"count":count}))
            .collect()
    }
}

fn record_bin<const N: usize>(
    value: Option<f64>,
    previous: &mut usize,
    edges: &[Range; N],
    counts: &mut [u64; N],
) {
    let Some(value) = value else {
        return;
    };
    if let Some(index) = edges
        .iter()
        .position(|(_, min, max)| value >= *min && max.is_none_or(|max| value <= max))
    {
        if *previous != index + 1 {
            counts[index] += 1;
            *previous = index + 1;
        }
    }
}

fn bins<const N: usize>(
    edges: &[Range; N],
    counts: &[u64; N],
    active_min: Option<f64>,
    active_max: Option<f64>,
) -> Vec<Value> {
    edges
        .iter()
        .zip(counts)
        .map(|(&(label, mut min, mut max), &count)| {
            // The UI replaces the current bounds when clicking an enabled bin.
            // Do not widen a pre-existing range within the same bin.
            if count > 0 {
                if let Some(lower) = active_min {
                    min = min.max(lower);
                }
                if let Some(upper) = active_max {
                    max = Some(max.unwrap_or(upper).min(upper));
                }
            }
            json!({"label":label,"min":min,"max":max,"count":count})
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Overview {
    bytes: u64,
    picks: usize,
    rejects: usize,
    rated: usize,
    dated: usize,
    days: Labels,
    // Only divergent RAW/JPEG dates need a correction in coarser buckets.
    cross_dates: HashMap<(usize, usize), u64>,
    cameras: Labels,
    lenses: Labels,
    focal: [u64; FOCAL.len()],
    iso: [u64; ISO.len()],
}

pub(super) fn collect(rows: &mut Rows<'_>, snapshot: &ListSnapshot) -> Result<Overview> {
    let mut stats = Overview::default();
    // Reuse stable pair identities from this exact catalog revision. A query
    // matching at most one member of each pair needs no auxiliary map at all.
    let collapsed = snapshot.file_total.saturating_sub(snapshot.displayed.len());
    let mut groups = HashMap::with_capacity(collapsed);
    if collapsed != 0 {
        for id in &snapshot.displayed {
            if let Some(key) = snapshot.pairs.group_key(id) {
                groups.insert(key, (id.as_str(), Seen::default()));
            }
        }
    }
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str()?;
        if snapshot
            .review_members
            .as_ref()
            .is_some_and(|members| !members.contains(id))
        {
            continue;
        }
        let mut single = Seen::default();
        let group = if groups.is_empty() {
            None
        } else {
            snapshot
                .pairs
                .group_key(id)
                .and_then(|key| groups.get_mut(key))
        };
        let (displayed, seen) = match group {
            Some((representative, seen)) => (*representative == id, seen),
            None => (true, &mut single),
        };
        stats.bytes += row.get::<_, i64>(3)?.max(0) as u64;
        // The culling funnel partitions displayed photos, unlike metadata
        // drill-downs which may have different values on the two originals.
        if displayed {
            match ReviewState::for_photo(row.get_ref(2)?.as_str()?, row.get(1)?) {
                ReviewState::Pick => stats.picks += 1,
                ReviewState::Reject => stats.rejects += 1,
                ReviewState::Rated => stats.rated += 1,
                ReviewState::Unmarked => {}
            }
        }
        let day = row
            .get_ref(4)?
            .as_str_or_null()?
            .filter(|day| day.len() == 10 && !day.trim().is_empty());
        if day.is_some() && seen.day == 0 {
            stats.dated += 1;
        }
        let first = seen.day;
        stats.days.record(day, &mut seen.day);
        if first != 0 && seen.day != first {
            *stats.cross_dates.entry((first, seen.day)).or_default() += 1;
        }
        stats
            .cameras
            .record(row.get_ref(5)?.as_str_or_null()?, &mut seen.camera);
        stats
            .lenses
            .record(row.get_ref(6)?.as_str_or_null()?, &mut seen.lens);
        record_bin(row.get(7)?, &mut seen.focal, &FOCAL, &mut stats.focal);
        record_bin(row.get(8)?, &mut seen.iso, &ISO, &mut stats.iso);
    }
    Ok(stats)
}

impl Overview {
    /// Subtract double counts only when both dates are in the same calendar
    /// bucket. Individual days still report every matching photo.
    fn timeline_overlaps(&self) -> Option<Value> {
        if self.cross_dates.is_empty() {
            return None;
        }
        let dates: HashMap<_, _> = self
            .days
            .0
            .iter()
            .filter_map(|(day, (slot, _))| {
                NaiveDate::parse_from_str(day, "%Y-%m-%d")
                    .ok()
                    .map(|date| (*slot, date))
            })
            .collect();
        let mut week = std::collections::BTreeMap::<String, u64>::new();
        let mut month = std::collections::BTreeMap::<String, u64>::new();
        for (&(a, b), count) in &self.cross_dates {
            let (Some(first), Some(second)) = (dates.get(&a), dates.get(&b)) else {
                continue;
            };
            if first.iso_week() == second.iso_week() {
                let monday = first.week(chrono::Weekday::Mon).first_day();
                *week.entry(monday.to_string()).or_default() += count;
            }
            if (first.year(), first.month()) == (second.year(), second.month()) {
                *month.entry(first.format("%Y-%m").to_string()).or_default() += count;
            }
        }
        (!week.is_empty() || !month.is_empty()).then(|| json!({"week":week,"month":month}))
    }

    pub(super) fn into_value(self, snapshot: &ListSnapshot, args: &AssetQuery) -> Value {
        let photos = snapshot.displayed.len();
        let overlaps = self.timeline_overlaps();
        let mut days = self.days.entries();
        days.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut result = json!({
            "photos": photos,
            "files": snapshot.file_total,
            "bytes": self.bytes,
            "picks": self.picks,
            "rejects": self.rejects,
            "rated": self.rated,
            "unprocessed": photos - self.picks - self.rejects - self.rated,
            "undated": photos - self.dated,
            "days": days.into_iter().map(|(day,count)| json!({"day":day,"count":count})).collect::<Vec<_>>(),
            "cameras": self.cameras.ranked(),
            "lenses": self.lenses.ranked(),
            "focal": bins(&FOCAL, &self.focal, args.focal_min, args.focal_max),
            "iso": bins(&ISO, &self.iso, args.iso_min, args.iso_max),
        });
        if let Some(overlaps) = overlaps {
            result["timeline_overlaps"] = overlaps;
        }
        result
    }
}
