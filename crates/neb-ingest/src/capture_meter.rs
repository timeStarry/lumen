use super::{still_header, EXIF_READ_BUDGET, HEADER_WINDOW};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

struct Meter {
    file: File,
    bytes: usize,
}

impl Read for Meter {
    fn read(&mut self, dest: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(dest)?;
        self.bytes += n;
        Ok(n)
    }
}

impl Seek for Meter {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        self.file.seek(offset)
    }
}

#[test]
fn a_large_tiff_reads_only_the_windows_containing_exif_fields() -> io::Result<()> {
    for date_at in [44u32, 4 * 1024 * 1024] {
        const LEN: u64 = 18 * 1024 * 1024;
        let mut file = tempfile::tempfile()?;
        file.set_len(LEN)?;
        file.write_all(b"II*\0\x08\0\0\0")?;
        for (tag, typ, len, offset) in [(0x8769u16, 4u16, 1u32, 26u32), (0x9003, 2, 20, date_at)] {
            file.write_all(&1u16.to_le_bytes())?;
            file.write_all(&tag.to_le_bytes())?;
            file.write_all(&typ.to_le_bytes())?;
            file.write_all(&len.to_le_bytes())?;
            file.write_all(&offset.to_le_bytes())?;
            file.write_all(&0u32.to_le_bytes())?;
        }
        file.seek(SeekFrom::Start(u64::from(date_at)))?;
        file.write_all(b"2026:12:06 14:12:13\0")?;
        file.rewind()?;
        let mut measured = Meter { file, bytes: 0 };
        assert_eq!(
            still_header(&mut measured, "nef", LEN).day.as_deref(),
            Some("2026-12-06")
        );
        println!(
            "{LEN} bytes on disk, EXIF at {date_at}: {} bytes read",
            measured.bytes
        );
        assert!(measured.bytes <= HEADER_WINDOW * if date_at == 44 { 1 } else { 2 });
        // Reproduce the old full-container probe on the same descriptor.
        measured.file.rewind()?;
        measured.bytes = 0;
        let limit = super::Limited::new(&mut measured);
        assert!(exif::Reader::new()
            .read_from_container(&mut io::BufReader::new(limit))
            .is_err());
        assert_eq!(measured.bytes, EXIF_READ_BUDGET);
    }
    Ok(())
}
