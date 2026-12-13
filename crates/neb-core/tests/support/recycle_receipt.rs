//! Simulate the identity recorded before a local system Trash move. The
//! fixture uses ordinary renames inside one temporary directory, never the OS bin.
use std::{fs, path::Path, time::UNIX_EPOCH};

pub fn for_file(path: &Path) -> String {
    let file = fs::File::open(path).unwrap();
    let meta = file.metadata().unwrap();
    let (volume, index) = identity(&file);
    let nanos = meta
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    serde_json::json!({
        "operation": uuid::Uuid::new_v4().to_string(),
        "key": format!("v1:{volume}:{index}:{}:{nanos}", meta.len()),
        "landed": null,
    })
    .to_string()
}

#[cfg(unix)]
fn identity(file: &fs::File) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().unwrap();
    (meta.dev(), meta.ino())
}

#[cfg(windows)]
fn identity(file: &fs::File) -> (u64, u64) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle, and the output buffer is writable.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.unwrap();
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    (u64::from(info.dwVolumeSerialNumber), index)
}
