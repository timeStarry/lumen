use super::{PreparedDestination, ScopedSource};
use std::{
    fs,
    io::{Cursor, Read},
};

#[test]
fn source_open_returns_the_descriptor_snapshot_for_root_and_nested_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    fs::create_dir_all(root.join("DCIM/100CAM")).unwrap();
    let source = ScopedSource::open(&root).unwrap();
    for key in ["plain.jpg", "DCIM/100CAM/frame.NEF"] {
        fs::write(root.join(key), key).unwrap();
        let (mut file, snapshot) = source.open_file_with_metadata(key).unwrap();
        assert!(snapshot.is_file());
        assert_eq!(snapshot.len(), key.len() as u64);
        assert_eq!(
            snapshot.modified().unwrap(),
            file.metadata().unwrap().modified().unwrap()
        );
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        assert_eq!(data, key);
        assert_eq!(
            source.open_file(key).unwrap().metadata().unwrap().len(),
            snapshot.len()
        );
    }
    for invalid in ["DCIM/../plain.jpg", "DCIM//100CAM/frame.NEF", "missing.jpg"] {
        assert!(source.open_file_with_metadata(invalid).is_err());
    }
}

#[test]
fn publication_opens_existing_directories_and_creates_only_missing_children() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    fs::create_dir(root.join("album")).unwrap();
    let target = PreparedDestination::new(&root)
        .unwrap()
        .materialize()
        .unwrap();
    let first = "album/date/one.jpg";
    assert!(!target.exists(first).unwrap());
    assert!(target.reader(first).is_err());
    assert!(!root.join("album/date").exists());
    target
        .publish(&mut Cursor::new(b"one"), first, None)
        .unwrap();
    target
        .publish(&mut Cursor::new(b"two"), "album/date/two.jpg", None)
        .unwrap();
    let mut conflict = Cursor::new(b"other");
    assert!(target.publish(&mut conflict, first, None).is_err());
    assert_eq!(conflict.position(), 0);
    assert_eq!(fs::read(root.join(first)).unwrap(), b"one");
    assert_eq!(fs::read(root.join("album/date/two.jpg")).unwrap(), b"two");
    // A subsequent call must re-open the child, even after a successful write.
    fs::rename(root.join("album/date"), root.join("album/moved")).unwrap();
    fs::write(root.join("album/date"), b"not a directory").unwrap();
    let mut input = Cursor::new(b"three");
    assert!(target
        .publish(&mut input, "album/date/three.jpg", None)
        .is_err());
    assert_eq!(input.position(), 0);
    assert_eq!(
        fs::read(root.join("album/date")).unwrap(),
        b"not a directory"
    );
    assert_eq!(fs::read_dir(root.join("album/moved")).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn source_snapshot_and_existing_target_directories_refuse_symlinks() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("folder/a.jpg"), b"original").unwrap();
    symlink("folder", root.join("alias")).unwrap();
    symlink("folder/a.jpg", root.join("alias.jpg")).unwrap();
    let source = ScopedSource::open(&root).unwrap();
    assert!(source.open_file_with_metadata("alias/a.jpg").is_err());
    assert!(source.open_file_with_metadata("alias.jpg").is_err());
    let target = PreparedDestination::new(&root)
        .unwrap()
        .materialize()
        .unwrap();
    let mut input = Cursor::new(b"other");
    assert!(target.publish(&mut input, "alias/b.jpg", None).is_err());
    assert_eq!(input.position(), 0);
    assert!(!root.join("folder/b.jpg").exists());
}
