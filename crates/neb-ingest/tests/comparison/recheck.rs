use super::{Fixture, PlanOptions, PlanProgress};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Keep the original alive at another name to prevent file ID reuse. The new
/// file is the same size and has the same mtime, but different content.
fn replace(path: &Path) {
    let stamp = fs::metadata(path).unwrap().modified().unwrap();
    fs::rename(path, path.with_extension("old")).unwrap();
    fs::write(path, b"other").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
}

#[test]
fn matching_contents_cannot_hide_a_rebound_library_path_in_either_comparison_mode() {
    for indexed in [false, true] {
        let mut f = Fixture::new();
        let target = f.target.join("renamed.NEF");
        fs::write(f.source.join("card.NEF"), b"photo").unwrap();
        fs::write(&target, b"photo").unwrap();
        if indexed {
            fs::write(f.target.join("second.NEF"), b"other").unwrap();
        }
        let swapped = AtomicBool::new(false);
        let plan = f
            .plan(PlanOptions {
                cancel: None,
                progress: Some(&|event: PlanProgress| {
                    if event.stage == "verify"
                        && event.done == 1
                        && !swapped.swap(true, Ordering::Relaxed)
                    {
                        replace(&target);
                    }
                }),
            })
            .unwrap();
        assert!(swapped.load(Ordering::Relaxed));
        assert_eq!(plan.duplicate_count, 0);
        let item = &plan.items[0];
        assert_eq!(!item.quick_fingerprint.is_empty(), indexed);
        assert_eq!(item.status, "pending");
        assert!(item.duplicate_path.is_none());
        assert!(plan.warnings.iter().any(|w| w.contains("renamed.NEF")));
        let result = f.service.execute(&plan.id).unwrap();
        assert_eq!((result.copied, result.duplicates, result.failed), (1, 0, 0));
        assert_eq!(fs::read(&target).unwrap(), b"other");
        assert_eq!(fs::read(f.target.join("card.NEF")).unwrap(), b"photo");
    }
}

#[test]
fn source_path_rebound_after_read_excludes_its_whole_companion_group() {
    let mut f = Fixture::new();
    for root in [&f.source, &f.target] {
        fs::write(root.join("capture.NEF"), b"photo").unwrap();
        fs::write(root.join("capture.xmp"), b"notes").unwrap();
    }
    let source = f.source.clone();
    let swapped = AtomicBool::new(false);
    let plan = f
        .plan(PlanOptions {
            cancel: None,
            progress: Some(&|event: PlanProgress| {
                if event.stage == "verify"
                    && event.done == 1
                    && !swapped.swap(true, Ordering::Relaxed)
                {
                    replace(&source.join(event.current_file.unwrap()));
                }
            }),
        })
        .unwrap();
    assert!(swapped.load(Ordering::Relaxed));
    assert!(plan.items.is_empty());
    assert!(plan.warnings.iter().any(|w| w.contains("Incomplete XMP")));
}

#[test]
fn stable_renamed_matches_keep_the_library_path_across_direct_and_shared_candidates() {
    let mut f = Fixture::new();
    fs::write(f.source.join("one.NEF"), b"raw").unwrap();
    fs::write(f.target.join("name.NEF"), b"raw").unwrap();
    for n in 0..8 {
        fs::write(f.source.join(format!("{n}.JPG")), b"jpg").unwrap();
    }
    fs::write(f.target.join("name.jpeg"), b"jpg").unwrap();
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert!(plan.warnings.is_empty());
    assert_eq!((plan.duplicate_count, plan.total_bytes), (9, 0));
    for item in &plan.items {
        let expected = if item.source_relative_path.ends_with(".NEF") {
            "name.NEF"
        } else {
            "name.jpeg"
        };
        assert_eq!(item.duplicate_path.as_deref(), Some(expected));
    }
}
