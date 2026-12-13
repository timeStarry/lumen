use neb_core::xmp::{
    find_sidecar_for_read, read_sidecar_for_image, sidecar_path_for_write, write_sidecar_for_image,
    MAX_XMP_BYTES,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn image(dir: &Path, filename: &str) -> PathBuf {
    let path = dir.join(filename);
    fs::write(&path, b"read-only original").unwrap();
    path
}

fn packet(rating: u8) -> String {
    format!(
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
      <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{rating}"
        xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Temperature="5275">
        <vendor:note xmlns:vendor="urn:camera">keep this text</vendor:note>
      </rdf:Description>
    </rdf:RDF>"#
    )
}

fn rating(photo: &Path) -> Option<u8> {
    read_sidecar_for_image(photo)
        .unwrap()
        .and_then(|data| data.rating)
}

fn assert_no_temp(dir: &Path) {
    assert!(fs::read_dir(dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".neb-xmp-")
    }));
}

#[test]
fn never_fold_a_photo_stem_or_the_camera_extension_on_case_sensitive_volumes() {
    let dir = tempfile::tempdir().unwrap();
    let upper = image(dir.path(), "A.NEF");
    if dir.path().join("a.NEF").exists() {
        return;
    }
    let lower = image(dir.path(), "a.NEF");
    let unrelated = dir.path().join("a.xmp");
    let other_camera_file = dir.path().join("A.nef.XmP");
    fs::write(&unrelated, packet(4)).unwrap();
    fs::write(&other_camera_file, packet(5)).unwrap();
    assert_eq!(rating(&lower), Some(4));
    assert_eq!(rating(&upper), None);
    assert_eq!(find_sidecar_for_read(&upper), None);
    assert_eq!(
        sidecar_path_for_write(&upper).unwrap(),
        dir.path().join("A.xmp")
    );
    write_sidecar_for_image(&upper, 2, "pick", None).unwrap();
    assert_eq!(rating(&upper), Some(2));
    assert_eq!(fs::read_to_string(unrelated).unwrap(), packet(4));
    assert_eq!(fs::read_to_string(other_camera_file).unwrap(), packet(5));
    assert_eq!(fs::read(upper).unwrap(), b"read-only original");
}

#[test]
fn every_extension_spelling_is_discovered_without_duplicate_aliases() {
    for ext in ["xmp", "XMP", "xMp", "xmP", "xMP", "Xmp", "XmP", "XMp"] {
        let dir = tempfile::tempdir().unwrap();
        let jpg = image(dir.path(), "旅行.03.JPG");
        let path = dir.path().join(format!("旅行.03.JPG.{ext}"));
        fs::write(&path, packet(3)).unwrap();
        assert_eq!(rating(&jpg), Some(3));
        let found = find_sidecar_for_read(&jpg).unwrap();
        assert_eq!(
            fs::canonicalize(&found).unwrap(),
            fs::canonicalize(&path).unwrap()
        );
        assert_eq!(sidecar_path_for_write(&jpg).unwrap(), found);
        write_sidecar_for_image(&jpg, 5, "pick", None).unwrap();
        assert_eq!(rating(&jpg), Some(5));
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("5275") && contents.contains("keep this text"));
        assert!(!dir.path().join("旅行.03.xmp").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[test]
fn a_shared_stem_has_priority_over_a_camera_filename_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let raw = image(dir.path(), "DSC_7.NEF");
    let jpg = image(dir.path(), "DSC_7.JPG");
    let full = dir.path().join("DSC_7.JPG.xmp");
    fs::write(dir.path().join("DSC_7.XmP"), packet(4)).unwrap();
    fs::write(&full, packet(2)).unwrap();
    assert_eq!(rating(&raw), Some(4));
    assert_eq!(rating(&jpg), Some(4));
    write_sidecar_for_image(&jpg, 1, "pick", None).unwrap();
    assert_eq!(rating(&raw), Some(1));
    assert_eq!(fs::read_to_string(full).unwrap(), packet(2));
}

#[test]
fn ambiguous_stem_or_full_name_refuses_read_write_and_fallback() {
    for base in ["photo", "photo.JPG"] {
        let dir = tempfile::tempdir().unwrap();
        let jpg = image(dir.path(), "photo.JPG");
        let first = dir.path().join(format!("{base}.xmp"));
        let second = dir.path().join(format!("{base}.XmP"));
        fs::write(&first, packet(1)).unwrap();
        if second.exists() {
            assert_eq!(rating(&jpg), Some(1));
            continue;
        }
        fs::write(&second, packet(3)).unwrap();
        if base == "photo" {
            fs::write(dir.path().join("photo.JPG.XMP"), packet(4)).unwrap();
        }
        assert_eq!(find_sidecar_for_read(&jpg), None);
        for error in [
            read_sidecar_for_image(&jpg).unwrap_err(),
            sidecar_path_for_write(&jpg).unwrap_err(),
            write_sidecar_for_image(&jpg, 5, "pick", None).unwrap_err(),
        ] {
            assert!(error.to_string().starts_with("E_CONFLICT"), "{error:#}");
        }
        assert_eq!(fs::read_to_string(first).unwrap(), packet(1));
        assert_eq!(fs::read_to_string(second).unwrap(), packet(3));
        if base == "photo" {
            assert_eq!(
                fs::read_to_string(dir.path().join("photo.JPG.XMP")).unwrap(),
                packet(4)
            );
        } else {
            assert!(!dir.path().join("photo.xmp").exists());
        }
        assert_no_temp(dir.path());
    }
}

#[test]
fn unsafe_or_unreadable_candidates_are_never_treated_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let photo = image(dir.path(), "IMG.NEF");
    let target = dir.path().join("IMG.xmp");
    let fallback = dir.path().join("IMG.NEF.xmp");
    fs::write(&fallback, packet(3)).unwrap();
    for bytes in [
        vec![0; MAX_XMP_BYTES as usize + 1],
        vec![0xff, 0xff],
        b"not an XMP file".to_vec(),
        b"<unrelated>keep me</unrelated>".to_vec(),
        b"<rdf:RDF><rdf:Description/>".to_vec(),
        b"<rdf:Description xmp:Rating='4' xmp:Rating='3'/>".to_vec(),
    ] {
        fs::write(&target, &bytes).unwrap();
        assert!(read_sidecar_for_image(&photo).is_err());
        assert!(write_sidecar_for_image(&photo, 1, "pick", None).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
        assert_eq!(fs::read_to_string(&fallback).unwrap(), packet(3));
    }
    fs::remove_file(&target).unwrap();
    fs::create_dir(&target).unwrap();
    assert!(sidecar_path_for_write(&photo).is_err());
    assert!(write_sidecar_for_image(&photo, 1, "pick", None).is_err());
    assert!(target.is_dir());
    assert_no_temp(dir.path());
}

#[test]
fn hard_linked_sidecar_is_not_an_editable_copy() {
    let dir = tempfile::tempdir().unwrap();
    let photo = image(dir.path(), "archive.JPG");
    let original = dir.path().join("reference.xml");
    fs::write(&original, packet(3)).unwrap();
    let alias = dir.path().join("archive.xmp");
    fs::hard_link(&original, &alias).unwrap();
    assert!(read_sidecar_for_image(&photo).is_err());
    assert!(write_sidecar_for_image(&photo, 2, "none", None).is_err());
    assert_eq!(fs::read_to_string(original).unwrap(), packet(3));
    assert_eq!(fs::read_to_string(alias).unwrap(), packet(3));
}

#[cfg(any(unix, windows))]
#[test]
fn real_and_dangling_sidecar_links_are_never_followed_or_replaced() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    let dir = tempfile::tempdir().unwrap();
    let photo = image(dir.path(), "day.JPG");
    let outside = dir.path().join("external.xmp");
    let link = dir.path().join("day.xmp");
    if let Err(error) = symlink(&outside, &link) {
        #[cfg(windows)]
        if error.raw_os_error() == Some(1314) {
            return; // Windows host lacks the create-symbolic-link privilege.
        }
        panic!("cannot create test link: {error}");
    }
    for dangling in [true, false] {
        if !dangling {
            fs::write(&outside, packet(3)).unwrap();
        }
        assert!(sidecar_path_for_write(&photo).is_err());
        assert!(read_sidecar_for_image(&photo).is_err());
        assert!(write_sidecar_for_image(&photo, 5, "pick", None).is_err());
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(outside.exists(), !dangling);
    }
    assert_eq!(fs::read_to_string(outside).unwrap(), packet(3));
    assert_no_temp(dir.path());
}
