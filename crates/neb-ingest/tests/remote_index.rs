use neb_ingest::{IngestService, KnownAsset, OrganizeRules};
use sha2::{Digest, Sha256};
use std::fs;

#[test]
fn ten_thousand_equal_size_catalog_candidates_still_respect_format_and_companion_names() {
    let state = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let mut known: Vec<_> = (0..10_000)
        .map(|i| KnownAsset {
            key: format!("photos/archive/{i}.jpg"),
            filename: format!("{i}.jpg"),
            size: 6,
            sha256: Some(format!("{i:064x}")),
            captured_at: String::new(),
        })
        .collect();
    let bytes = b"sample";
    known.last_mut().unwrap().sha256 = Some(hex::encode(Sha256::digest(bytes)));
    for name in ["A.JPEG", "B.JPG", "B.XMP", "C.NEF"] {
        fs::write(card.path().join(name), bytes).unwrap();
    }
    let mut service = IngestService::open(state.path()).unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    let plan = service
        .plan_remote(card.path(), "nas", "photos", &rules, true, &known)
        .unwrap();
    assert_eq!(plan.duplicate_count, 1);
    assert_eq!(plan.items[0].source_relative_path, "A.JPEG");
    assert_eq!(
        plan.items[0].duplicate_path.as_deref(),
        Some("photos/archive/9999.jpg")
    );
    assert!(plan.items[1..].iter().all(|item| item.status == "pending"));
    let no_dedup = service
        .plan_remote(card.path(), "nas", "photos", &rules, false, &known)
        .unwrap();
    assert_eq!(no_dedup.duplicate_count, 0);
    assert!(no_dedup.items.iter().all(|item| item.sha256.is_empty()));
}
