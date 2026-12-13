use super::TargetSidecars;
use crate::{IngestService, OrganizeRules};
use std::{fs, path::Path};

#[test]
fn unrelated_archive_peers_never_expand_the_target_index() {
    let mut empty = TargetSidecars::default();
    let mut watched = TargetSidecars::default();
    watched.track("archive/frame.XMP");
    watched.track("trip/other.xmp");
    for number in 0..40_000 {
        let filename = format!("img-{number}.jpg");
        let leaf = Path::new(&filename);
        for target in [&mut empty, &mut watched] {
            target.observe(Path::new("archive"), leaf, false);
            target.observe(Path::new("elsewhere"), leaf, false);
        }
    }
    assert!(empty.0.is_empty());
    assert_eq!(watched.0.len(), 2);
    assert_eq!(
        watched.0.values().map(|items| items.len()).sum::<usize>(),
        2
    );
}

#[test]
fn photo_peers_outside_the_size_filter_still_disambiguate_video_sidecars() {
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    let archive = root.path().join("archive");
    let mut ingest = IngestService::open(root.path().join("state")).unwrap();
    for folder in ["day/one", "day/two", "day/three"] {
        for base in [&card, &archive] {
            fs::create_dir_all(base.join(folder)).unwrap();
            fs::write(base.join(folder).join("same.edit.XMP"), b"rating").unwrap();
        }
        fs::write(card.join(folder).join("same.edit.JPG"), b"source jpeg").unwrap();
    }
    for folder in ["day/one", "day/two"] {
        fs::write(archive.join(folder).join("same.edit.MOV"), b"video").unwrap();
    }
    // A different size AND format. It must never be sampled as a duplicate,
    // but this sidecar still belongs to a still image in the same directory.
    fs::write(archive.join("day/one/same.edit.NEF"), b"different size raw").unwrap();
    // This unpaired source keeps cross-directory, extension-alias lookup live.
    fs::write(card.join("new.JPG"), b"unique photo").unwrap();
    fs::create_dir(archive.join("folder.jpeg")).unwrap();
    fs::write(archive.join("folder.jpeg/old.JPEG"), b"unique photo").unwrap();
    for include_videos in [true, false] {
        let mut rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
        rules.include_videos = include_videos;
        let plan = ingest
            .plan_with_rules(&card, &archive, &rules, true)
            .unwrap();
        let duplicate = |name: &str| {
            plan.items
                .iter()
                .find(|item| item.source_relative_path == name)
                .unwrap()
                .duplicate_path
                .as_deref()
        };
        let one = "day/one/same.edit.XMP";
        let two = "day/two/same.edit.XMP";
        let three = "day/three/same.edit.XMP";
        assert_eq!(duplicate(one), Some(one));
        assert_eq!(duplicate(two), include_videos.then_some(two));
        assert_eq!(duplicate(three), Some(three));
        assert_eq!(duplicate("new.JPG"), Some("folder.jpeg/old.JPEG"));
        assert!(plan.warnings.is_empty());
    }
}
