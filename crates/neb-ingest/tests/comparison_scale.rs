//! Measurement of repeat-card planning. No media, network or catalog required.
use neb_ingest::{IngestService, OrganizeRules, PlanOptions, PlanProgress};
use std::{fs, io::Write, sync::Mutex, time::Instant};

#[test]
#[ignore = "local I/O comparison, creates two temporary 333 MiB trees"]
fn already_imported_card_with_distinct_file_sizes() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    let input = card.join("DCIM/100CAM");
    let library = root.path().join("library");
    let output = library.join("2026/12/2026-12-06");
    fs::create_dir_all(&input).unwrap();
    fs::create_dir_all(&output).unwrap();
    let mut all_bytes = 0;
    let mut block = vec![0u8; 128 * 1024];
    for n in 0..83u32 {
        for (ext, blocks) in [("NEF", 24), ("JPG", 8)] {
            let name = format!("DSC_{n:04}.{ext}");
            let mut source = fs::File::create(input.join(&name)).unwrap();
            block[..4].copy_from_slice(&n.to_le_bytes());
            for i in 0..blocks {
                block[4] = i;
                source.write_all(&block).unwrap();
            }
            source.write_all(&block[..n as usize]).unwrap();
            drop(source);
            all_bytes += fs::copy(input.join(&name), output.join(&name)).unwrap();
        }
    }
    let mut ingest = IngestService::open(root.path().join("data")).unwrap();
    for pass in 1..=4 {
        let start = Instant::now();
        let phases = Mutex::new(Vec::new());
        let report = |p: PlanProgress| {
            if p.done == 0 {
                phases.lock().unwrap().push((p.stage, start.elapsed()));
            }
        };
        let plan = ingest
            .plan_with_progress(
                &card,
                &library,
                &OrganizeRules::default(),
                true,
                None,
                PlanOptions {
                    progress: Some(&report),
                    cancel: None,
                },
            )
            .unwrap();
        let elapsed = start.elapsed();
        assert_eq!((plan.items.len(), plan.duplicate_count), (166, 166));
        assert!(plan.warnings.is_empty());
        assert!(plan.items.iter().all(|item| item.sha256.len() == 64));
        println!(
            "pass {pass}: {elapsed:?} | {all_bytes} source bytes | phases {:?}",
            phases.into_inner().unwrap()
        );
        ingest.discard_plan(&plan.id);
    }
}
