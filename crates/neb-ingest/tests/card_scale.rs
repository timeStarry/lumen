//! Local planning measurement. No user folders, network destinations or imports.
use neb_ingest::{IngestService, OrganizeRules};
use std::{fs, io::Write, time::Instant};

fn exif() -> Vec<u8> {
    let mut data = b"II*\0\x08\0\0\0".to_vec();
    for (tag, typ, len, value) in [(0x8769u16, 4u16, 1u32, 26u32), (0x9003, 2, 20, 44)] {
        data.extend(1u16.to_le_bytes());
        data.extend(tag.to_le_bytes());
        data.extend(typ.to_le_bytes());
        data.extend(len.to_le_bytes());
        data.extend(value.to_le_bytes());
        data.extend(0u32.to_le_bytes());
    }
    data.extend(b"2026:12:06 14:12:13\0");
    data
}

#[test]
#[ignore = "local planning benchmark with 600 source and 3,000 target files"]
fn paired_card_with_equal_size_files_and_an_existing_archive() {
    benchmark(true);
}

#[test]
#[ignore = "local planning benchmark with 400 unpaired camera files and 3,000 targets"]
fn camera_card_without_sidecars_and_an_existing_archive() {
    benchmark(false);
}

fn benchmark(with_sidecars: bool) {
    let temp = tempfile::tempdir().unwrap();
    let card = temp.path().join("card");
    let photos = card.join("DCIM/100CAM");
    let library = temp.path().join("library");
    let archive = library.join("old");
    fs::create_dir_all(&photos).unwrap();
    fs::create_dir_all(&archive).unwrap();
    let tiff = exif();
    let mut jpeg = b"\xff\xd8\xff\xe1".to_vec();
    jpeg.extend(((tiff.len() + 8) as u16).to_be_bytes());
    jpeg.extend(b"Exif\0\0");
    jpeg.extend(&tiff);
    jpeg.extend(b"\xff\xd9");
    for i in 0..200u32 {
        let mut raw = fs::File::create(photos.join(format!("photo-{i:04}.NEF"))).unwrap();
        raw.write_all(&tiff).unwrap();
        raw.write_all(&i.to_le_bytes()).unwrap();
        raw.set_len(384 * 1024).unwrap();
        let image = photos.join(format!("photo-{i:04}.JPG"));
        if with_sidecars {
            fs::write(image, &jpeg).unwrap();
            fs::write(photos.join(format!("photo-{i:04}.XMP")), i.to_le_bytes()).unwrap();
        } else {
            let mut file = fs::File::create(image).unwrap();
            file.write_all(&jpeg).unwrap();
            file.write_all(&i.to_le_bytes()).unwrap();
            file.set_len(96 * 1024).unwrap();
        }
    }
    for i in 0..3000u32 {
        let role = if with_sidecars { "XMP" } else { "NEF" };
        fs::write(archive.join(format!("{i:04}.{role}")), i.to_le_bytes()).unwrap();
    }
    let mut service = IngestService::open(temp.path().join("state")).unwrap();
    for pass in 1..=3 {
        let start = Instant::now();
        let plan = service
            .plan_with_rules(&card, &library, &OrganizeRules::default(), true)
            .unwrap();
        let elapsed = start.elapsed();
        let count = if with_sidecars { 600 } else { 400 };
        assert_eq!((plan.items.len(), plan.duplicate_count), (count, 0));
        assert!(plan.warnings.is_empty());
        let sampled = plan
            .items
            .iter()
            .filter(|i| !i.quick_fingerprint.is_empty())
            .count();
        let direct = plan
            .items
            .iter()
            .filter(|i| i.date_source == "exif")
            .count();
        println!(
            "pass {pass}: {elapsed:?} | {} files | {sampled} sampled | {direct} direct EXIF",
            plan.items.len()
        );
    }
}
