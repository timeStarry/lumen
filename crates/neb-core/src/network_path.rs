//! Decide whether automatic catalog work must defer to explicit source access.
//! Never resolve a path, enumerate a share, or read the volume label here.

/// A UNC path, Windows network drive or unrecognized Windows device path.
/// This is an access guard, not a storage kind or a connectivity probe.
pub fn is_network_path(path: &str) -> bool {
    network_path_with(path, mapped_drive)
}

/// One catalog query may see thousands of paths on the same mapped drive.
/// Discard the answers after that query so remapping a letter takes effect.
pub(crate) fn network_path_checker() -> impl FnMut(&str) -> bool {
    let mut drives = [None; 26];
    move |path| {
        network_path_with(path, |drive| {
            *drives[(drive - b'A') as usize].get_or_insert_with(|| mapped_drive(drive))
        })
    }
}

fn network_path_with(path: &str, mapped: impl FnOnce(u8) -> bool) -> bool {
    let bytes = path.as_bytes();
    let drive = match bytes {
        [b'/' | b'\\', b'/' | b'\\', b'?', b'/' | b'\\', drive, b':', b'/' | b'\\', ..]
            if drive.is_ascii_alphabetic() =>
        {
            *drive
        }
        [b'/' | b'\\', b'/' | b'\\', ..] => return true,
        [drive, b':', ..] if drive.is_ascii_alphabetic() => *drive,
        _ => return false,
    };
    mapped(drive.to_ascii_uppercase())
}

#[cfg(windows)]
fn mapped_drive(drive: u8) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is exactly a NUL-terminated drive letter root. UNC strings
    // have already returned above, without invoking the OS.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
}

#[cfg(not(windows))]
fn mapped_drive(_: u8) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_and_device_roots_never_reach_the_volume_query() {
        for root in [
            r"\\server\photos",
            r"\\?\UNC\server\photos",
            "//server/photos",
            "//?/UNC/server/photos",
            r"\\.\device",
            r"\\?\Volume{unknown}\photos",
        ] {
            assert!(network_path_with(root, |_| panic!("unexpected probe")));
        }
        assert!(!network_path_with("/local/photos", |_| panic!(
            "unexpected probe"
        )));
    }

    #[test]
    fn only_the_drive_letter_is_classified_including_verbatim_aliases() {
        for root in [r"z:\photos", "Z:/photos", r"\\?\Z:\photos", "//?/z:/photos"] {
            assert!(network_path_with(root, |drive| drive == b'Z'));
            assert!(!network_path_with(root, |drive| drive == b'C'));
        }
    }
}
