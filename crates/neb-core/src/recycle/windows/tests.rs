use super::*;
use windows::Win32::{Foundation::S_OK, UI::Shell::TSF_DELETE_RECYCLE_IF_POSSIBLE};

#[test]
fn a_conditional_recycle_flag_is_not_proof_of_recycling() {
    let temp = tempfile::tempdir().unwrap();
    let photo = temp.path().join("callback.jpg");
    std::fs::write(&photo, b"temporary photo").unwrap();
    let recovery = guard::recovery_path(&photo).unwrap();
    std::fs::hard_link(&photo, &recovery).unwrap();
    let key = file_key(&photo).unwrap();
    with_shell(|| {
        let item = shell_item(photo.as_os_str())?;
        for flags in [0, TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32] {
            let sink = ComObject::new(sink::DeleteSink::new(&photo, &recovery, &key));
            let callback: IFileOperationProgressSink = sink.to_interface();
            // Call the progress sink directly. No OS delete operation is queued.
            // SAFETY: both interfaces belong to the current STA.
            unsafe {
                let pre = callback.PreDeleteItem(flags, &item);
                if flags == 0 {
                    assert!(pre.is_err());
                } else {
                    pre?;
                    assert!(sink.receipt().is_err());
                    assert!(callback.PostDeleteItem(flags, &item, S_OK, None).is_err());
                }
            }
            assert!(sink.receipt().is_err());
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(std::fs::read(&photo).unwrap(), b"temporary photo");
}

#[test]
fn only_a_local_physical_recycle_item_can_be_opened_by_receipt() {
    assert!(recycle_location(Path::new(
        r"C:\$Recycle.Bin\S-1-5-21-10\$R123456.jpg"
    )));
    for path in [
        r"\\server\share\$Recycle.Bin\S-1-5-21\$R123456.jpg",
        r"C:\photo.jpg",
        r"C:\$Recycle.Bin\S-1-5-21\$I123456.jpg",
        r"C:\$Recycle.Bin\S-1-5-21\$R123456.jpg:ads",
        r"C:\$Recycle.Bin\S-1-5-21\..\$R123456.jpg",
        r"::{645FF040-5081-101B-9F08-00AA002F954E}",
    ] {
        assert!(!recycle_location(Path::new(path)));
    }
}
