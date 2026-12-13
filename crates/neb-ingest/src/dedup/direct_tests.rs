use super::*;
use crate::PlanOptions;
use std::{
    io::{self, Cursor},
    sync::atomic::{AtomicBool, Ordering},
};

#[test]
fn byte_identical_streams_are_read_once_and_bound_to_the_complete_sha() {
    let progress = Planning::new(PlanOptions::default());
    for size in [0, 13, HEAD, BLOCK - 1, BLOCK, BLOCK * 2 + 7] {
        let bytes = vec![42; size];
        let mut card = Cursor::new(&bytes);
        let mut library = Cursor::new(&bytes);
        let result = stream(&mut card, &mut library, size as u64, &progress).unwrap();
        let Comparison::Identical(sha) = result else {
            panic!("expected an exact match");
        };
        assert_eq!(sha, hex::encode(Sha256::digest(&bytes)));
        assert_eq!(card.position(), size as u64);
        assert_eq!(library.position(), size as u64);
    }
}

#[test]
fn mid_file_changes_never_count_as_duplicates_and_keep_source_digest() {
    let progress = Planning::new(PlanOptions::default());
    let bytes = vec![34; 3 * BLOCK + 31];
    for changed in [HEAD, BLOCK + 6, bytes.len() - 1] {
        let mut different = bytes.clone();
        different[changed] += 1;
        let mut card = Cursor::new(&bytes);
        let mut library = Cursor::new(&different);
        let result = stream(&mut card, &mut library, bytes.len() as u64, &progress).unwrap();
        let Comparison::Different(Some(sha)) = result else {
            panic!("expected a source digest despite the collision");
        };
        assert_eq!(sha, hex::encode(Sha256::digest(&bytes)));
        assert_eq!(card.position(), bytes.len() as u64);
        assert!(library.position() <= (changed + BLOCK) as u64);
    }
}

#[test]
fn changed_header_avoids_both_full_reads() {
    let progress = Planning::new(PlanOptions::default());
    let mut card = Cursor::new(vec![1; 4 * BLOCK]);
    let mut target = Cursor::new(vec![2; 4 * BLOCK]);
    let result = stream(&mut card, &mut target, (4 * BLOCK) as u64, &progress).unwrap();
    assert!(matches!(result, Comparison::Different(None)));
    assert_eq!(card.position(), HEAD as u64);
    assert_eq!(target.position(), HEAD as u64);
}

#[test]
fn short_or_long_reads_are_classified_by_the_failing_side() {
    let progress = Planning::new(PlanOptions::default());
    for len in [2, 4] {
        let bytes = vec![0u8; len];
        let ok = vec![0u8; 3];
        assert!(stream(&mut bytes.as_slice(), &mut ok.as_slice(), 3, &progress).is_err());
        let result = stream(&mut ok.as_slice(), &mut bytes.as_slice(), 3, &progress).unwrap();
        assert!(matches!(result, Comparison::TargetError(_)));
    }
}

#[test]
fn cancellation_after_a_source_read_stops_before_the_corresponding_library_read() {
    struct Card<'a>(&'a AtomicBool);
    impl Read for Card<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::Relaxed);
            Ok(buffer.len())
        }
    }
    let cancel = AtomicBool::new(false);
    let progress = Planning::new(PlanOptions {
        cancel: Some(&cancel),
        progress: None,
    });
    let mut library = Cursor::new(vec![0; BLOCK]);
    let error = stream(&mut Card(&cancel), &mut library, BLOCK as u64, &progress).unwrap_err();
    assert!(error.to_string().starts_with("E_CANCELLED"));
    assert_eq!(library.position(), 0);
}
