use neb_ingest::{
    organize::{DateBasis, TypeSplit, UnknownDate},
    ImportItem, ImportPlan, IngestService, OrganizeRules, RenameMode,
};
use std::{
    fs,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

fn rename() -> OrganizeRules {
    OrganizeRules {
        type_split: TypeSplit::ByKind,
        rename_mode: RenameMode::DatePrefixSeq,
        rename_prefix: "Travel".into(),
        ..Default::default()
    }
}

fn item<'a>(plan: &'a ImportPlan, key: &str) -> &'a ImportItem {
    plan.items
        .iter()
        .find(|item| item.source_relative_path == key)
        .unwrap()
}

fn stem(plan: &ImportPlan, key: &str) -> String {
    item(plan, key)
        .relative_path
        .rsplit_once('.')
        .unwrap()
        .0
        .to_owned()
}

fn movie(day: &str) -> Vec<u8> {
    // A QuickTime atom with size zero runs through EOF.
    let mut bytes = 0u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(b"moovcom.apple.quicktime.creationdate");
    bytes.extend_from_slice(format!("{day}T14:25:30+0800").as_bytes());
    bytes
}

fn write_on_day(path: &Path, day: u64) -> String {
    fs::write(path, b"no capture metadata").unwrap();
    let time = UNIX_EPOCH + Duration::from_secs(1_720_000_000 + day * 86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    chrono::DateTime::<chrono::Local>::from(time)
        .format("%Y-%m-%d")
        .to_string()
}

#[test]
fn a_video_sidecar_uses_the_same_capture_day_sequence_and_type_folder_on_both_targets() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    fs::create_dir(&card).unwrap();
    fs::write(card.join("SHOT.MOV"), movie("2026-03-14")).unwrap();
    fs::write(card.join("SHOT.xmp"), b"edits").unwrap();
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    let backup = root.path().join("backup");
    let primary = root.path().join("primary");
    let rules = rename();
    let local = ingest
        .plan_with_options(&card, &primary, &rules, true, Some(&backup))
        .unwrap();
    let remote = ingest
        .plan_remote(&card, "fixture", "photos", &rules, true, &[])
        .unwrap();
    for plan in [&local, &remote] {
        assert_eq!(
            stem(plan, "SHOT.MOV"),
            "2026-03-14/VIDEO/20260314_Travel_0001"
        );
        assert_eq!(stem(plan, "SHOT.xmp"), stem(plan, "SHOT.MOV"));
        assert_eq!(item(plan, "SHOT.xmp").date_source, "paired_exif");
    }
    let result = ingest.execute(&local.id).unwrap();
    assert_eq!((result.copied, result.backup_copied), (2, 2));
    for destination in [&primary, &backup] {
        for file in &local.items {
            assert_eq!(
                fs::read(destination.join(&file.relative_path)).unwrap(),
                fs::read(card.join(&file.source_relative_path)).unwrap()
            );
        }
    }
}

#[test]
fn an_off_day_xmp_uses_only_its_own_folder_and_media_modification_date() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    for folder in ["one", "two"] {
        fs::create_dir_all(card.join(folder)).unwrap();
    }
    let first = write_on_day(&card.join("one/A.JPG"), 0);
    write_on_day(&card.join("one/A.XMP"), 1);
    let second = write_on_day(&card.join("two/A.JPG"), 3);
    write_on_day(&card.join("two/A.XMP"), 4);
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    let mut rules = rename();
    rules.unknown_date = UnknownDate::ModifiedTime;
    for basis in [DateBasis::Capture, DateBasis::Preserve, DateBasis::None] {
        rules.date_basis = basis;
        let plan = ingest
            .plan_remote(&card, "fixture", "", &rules, false, &[])
            .unwrap();
        for (folder, day) in [("one", &first), ("two", &second)] {
            let jpg = format!("{folder}/A.JPG");
            let xmp = format!("{folder}/A.XMP");
            assert_eq!(stem(&plan, &jpg), stem(&plan, &xmp));
            assert!(stem(&plan, &xmp).contains(&day.replace('-', "")));
            if rules.date_basis == DateBasis::Capture {
                assert!(stem(&plan, &xmp).starts_with(day));
                assert_eq!(item(&plan, &xmp).date_source, "modified_time");
            }
        }
    }
    rules.date_basis = DateBasis::Capture;
    rules.rename_mode = RenameMode::Keep;
    let plan = ingest
        .plan_with_rules(&card, root.path().join("primary"), &rules, false)
        .unwrap();
    assert_eq!(
        item(&plan, "one/A.XMP").relative_path,
        format!("{first}/JPG/A.XMP")
    );
}

#[test]
fn an_unrelated_movie_cannot_supply_a_still_sidecars_day_or_sequence() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    fs::create_dir(&card).unwrap();
    let raw_day = write_on_day(&card.join("A.NEF"), 0);
    write_on_day(&card.join("A.JPG"), 1);
    write_on_day(&card.join("A.XMP"), 2);
    fs::write(card.join("A.MOV"), movie("2026-03-14")).unwrap();
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    let mut rules = rename();
    rules.unknown_date = UnknownDate::ModifiedTime;
    let plan = ingest
        .plan_remote(&card, "fixture", "", &rules, false, &[])
        .unwrap();
    let raw = stem(&plan, "A.NEF");
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("只勾选 JPEG")));
    assert!(raw.starts_with(&format!("{raw_day}/RAW/")));
    assert_eq!(raw, stem(&plan, "A.XMP"));
    assert_eq!(raw.replace("/RAW/", "/JPG/"), stem(&plan, "A.JPG"));
    assert_eq!(
        stem(&plan, "A.MOV"),
        "2026-03-14/VIDEO/20260314_Travel_0002"
    );
}

#[test]
fn conflicting_video_dates_leave_the_sidecar_unassigned_and_warn() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    fs::create_dir(&card).unwrap();
    fs::write(card.join("A.MOV"), movie("2026-03-14")).unwrap();
    fs::write(card.join("A.MP4"), movie("2026-03-15")).unwrap();
    fs::write(card.join("A.xmp"), b"edits").unwrap();
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    let plan = ingest
        .plan_remote(&card, "fixture", "", &rename(), false, &[])
        .unwrap();
    let xmp = item(&plan, "A.xmp");
    assert_eq!(xmp.date_source, "unknown");
    assert!(xmp.relative_path.ends_with("_0003.xmp"));
    assert!(xmp
        .relative_path
        .starts_with("unknown-date/VIDEO/00000000_"));
    assert!(plan
        .warnings
        .iter()
        .any(|warning| { warning.contains("2026-03-14") && warning.contains("2026-03-15") }));
}

#[test]
fn a_jpeg_subset_keeps_the_reviewed_raw_sidecar_path_and_warns_before_copying() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    let library = root.path().join("library");
    fs::create_dir(&card).unwrap();
    for name in ["A.JPG", "A.NEF", "A.xmp"] {
        fs::write(card.join(name), name).unwrap();
    }
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    let rules = OrganizeRules {
        date_basis: DateBasis::Preserve,
        type_split: TypeSplit::ByKind,
        ..Default::default()
    };
    let plan = ingest
        .plan_with_rules(&card, &library, &rules, false)
        .unwrap();
    assert_eq!(item(&plan, "A.xmp").relative_path, "RAW/A.xmp");
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("只勾选 JPEG")));
    let result = ingest
        .execute_with_options(
            &plan.id,
            neb_ingest::ExecuteOptions {
                selected_sources: Some(std::collections::HashSet::from(["A.JPG".into()])),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!((result.copied, result.skipped_unselected), (2, 1));
    assert!(library.join("JPG/A.JPG").is_file());
    assert!(library.join("RAW/A.xmp").is_file());
    assert!(!library.join("RAW/A.NEF").exists());
    assert!(!library.join("JPG/A.xmp").exists());
}
