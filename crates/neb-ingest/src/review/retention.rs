//! Keep a recent suffix of unconsumed plans across desktop windows or a
//! long-lived CLI session. An oversized review must remain usable on its own.
use super::{ImportItem, IngestService, ReviewedDestination, ReviewedImport};
use std::collections::HashSet;

const MAX_REVIEWS: usize = 32;
const MAX_ITEMS: usize = 200_000;
const MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Budget {
    items: usize,
    bytes: usize,
}

fn set_bytes(set: &HashSet<String>) -> usize {
    set.capacity() * size_of::<String>() + set.iter().map(String::capacity).sum::<usize>()
}

/// Estimate owned buffers, including unused vector capacity and the strings
/// duplicated for matching and preserving names. Never serialize photos or
/// journal contents to measure a plan. Allocator and OS overhead are excluded.
fn estimated_bytes(review: &ReviewedImport) -> usize {
    let plan = &review.plan;
    let remote = match &review.destination {
        ReviewedDestination::Local(_) => 0,
        ReviewedDestination::Remote {
            catalog_matches, ..
        } => set_bytes(catalog_matches),
    };
    let strings = plan
        .items
        .iter()
        .map(|item| {
            item.source.capacity()
                + item.relative_path.capacity()
                + item.status.capacity()
                + item.sha256.capacity()
                + item.date_source.capacity()
                + item.duplicate_path.as_ref().map_or(0, String::capacity)
                + item.source_relative_path.capacity()
                + item.quick_fingerprint.capacity()
        })
        .sum::<usize>();
    size_of::<ReviewedImport>()
        + plan.items.capacity() * size_of::<ImportItem>()
        + strings
        + plan.warnings.capacity() * size_of::<String>()
        + plan.warnings.iter().map(String::capacity).sum::<usize>()
        + plan.source.capacity()
        + plan.destination.capacity()
        + plan.destination_prefix.capacity()
        + plan.backup_destination.as_ref().map_or(0, String::capacity)
        + set_bytes(&review.preserve_names)
        + remote
}

impl Budget {
    fn after(self, review: &ReviewedImport) -> Option<Self> {
        Some(Self {
            items: self.items.checked_sub(review.plan.items.len())?,
            bytes: self.bytes.checked_sub(estimated_bytes(review))?,
        })
    }
}

impl IngestService {
    pub(crate) fn remember_review(&mut self, review: ReviewedImport) {
        self.remember_with_budget(
            review,
            Budget {
                items: MAX_ITEMS,
                bytes: MAX_BYTES,
            },
        );
    }

    fn remember_with_budget(&mut self, review: ReviewedImport, budget: Budget) {
        // Account for the newest plan first. Running imports already own
        // their review and cannot be affected by eviction or late cancellation.
        let mut keep = 0;
        if let Some(mut remaining) = budget.after(&review) {
            for id in self.plan_order.iter().rev().take(MAX_REVIEWS - 1) {
                let Some(next) = self.plans.get(id).and_then(|old| remaining.after(old)) else {
                    break;
                };
                remaining = next;
                keep += 1;
            }
        }
        while self.plan_order.len() > keep {
            let oldest = self.plan_order.pop_front().expect("nonempty plan order");
            self.plans.remove(&oldest);
        }
        self.plan_order.push_back(review.plan.id.clone());
        self.plans.insert(review.plan.id.clone(), review);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    fn review(service: &mut IngestService, root: &Path) -> ReviewedImport {
        let plan = service
            .plan(root.join("card"), root.join("out"), "preserve", false)
            .unwrap();
        assert_eq!(service.plan_order.pop_back().unwrap(), plan.id);
        service.plans.remove(&plan.id).unwrap()
    }

    #[test]
    fn a_card_larger_than_the_whole_item_budget_can_still_be_executed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("card")).unwrap();
        fs::write(root.join("card/first.JPG"), b"first").unwrap();
        let mut service = IngestService::open(root.join("state")).unwrap();
        let old = review(&mut service, root);
        let previous = old.plan.id.clone();
        fs::write(root.join("card/second.NEF"), b"second").unwrap();
        let new = review(&mut service, root);
        let latest = new.plan.id.clone();
        let budget = Budget {
            items: 1,
            bytes: MAX_BYTES,
        };
        service.remember_with_budget(old, budget);
        service.remember_with_budget(new, budget);
        let expired = service.execute(&previous).unwrap_err().to_string();
        assert!(expired.starts_with("E_INVALID: Plan not found"));
        assert!(!root.join("out").exists());
        service.discard_plan(&previous);
        assert_eq!(service.execute(&latest).unwrap().copied, 2);
        assert!(service.plans.is_empty() && service.plan_order.is_empty());
    }

    #[test]
    fn estimated_buffer_budget_evicts_only_the_oldest_excess_plan() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("card")).unwrap();
        fs::write(root.join("card/first.JPG"), b"first").unwrap();
        let mut service = IngestService::open(root.join("state")).unwrap();
        let mut first = review(&mut service, root);
        let mut second = review(&mut service, root);
        let third = review(&mut service, root);
        let baseline = estimated_bytes(&first);
        first.plan.warnings.push("warning".repeat(1024));
        assert!(estimated_bytes(&first) >= baseline + 7 * 1024);
        second.destination = ReviewedDestination::Remote {
            catalog_matches: HashSet::from(["indexed".repeat(1024)]),
            binding: None,
        };
        assert!(estimated_bytes(&second) >= baseline + 7 * 1024);
        let budget = Budget {
            items: MAX_ITEMS,
            bytes: estimated_bytes(&second) + estimated_bytes(&third),
        };
        let expected = [second.plan.id.clone(), third.plan.id.clone()];
        service.remember_with_budget(first, budget);
        service.remember_with_budget(second, budget);
        service.remember_with_budget(third, budget);
        assert_eq!(service.plan_order, expected);
        assert_eq!(service.plans.len(), 2);
    }
}
