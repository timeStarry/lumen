//! Sequential card I/O with bounded, in-order SHA-256. The private staging
//! handle never leaves the caller. A digest must cover every accepted byte.
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    sync::mpsc,
    thread,
};

const BLOCK: usize = 256 * 1024;
const BUFFERS: usize = 3;

pub(super) fn stage(
    reader: &mut dyn Read,
    file: &mut File,
    mut written: impl FnMut(u64),
) -> io::Result<(u64, String)> {
    let mut buffer = vec![0; BLOCK];
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    // Sidecars and small files avoid threads and additional buffers entirely.
    while size <= 1024 * 1024 {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            file.sync_all()?;
            return Ok((size, hex::encode(hasher.finalize())));
        }
        file.write_all(&buffer[..n])?;
        size += n as u64;
        written(size);
        hasher.update(&buffer[..n]);
    }
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<(Vec<u8>, usize)>();
        let (recycle, buffers) = mpsc::channel();
        let mut pipeline = hasher.clone();
        let worker = thread::Builder::new()
            .name("import-hash".into())
            .spawn_scoped(scope, move || {
                for (chunk, len) in rx {
                    pipeline.update(&chunk[..len]);
                    let _ = recycle.send(chunk);
                }
                hex::encode(pipeline.finalize())
            });
        let Ok(worker) = worker else {
            // A lack of worker threads must not make a memory card unusable.
            loop {
                let n = reader.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n])?;
                hasher.update(&buffer[..n]);
                size += n as u64;
                written(size);
            }
            file.sync_all()?;
            return Ok((size, hex::encode(hasher.finalize())));
        };
        let mut slots = 1;
        let stopped = || io::Error::other("Import checksum worker stopped");
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])?;
            size += n as u64;
            written(size);
            tx.send((buffer, n)).map_err(|_| stopped())?;
            // At most BUFFERS blocks exist, even if hashing lags disk writes.
            buffer = if slots < BUFFERS {
                buffers.try_recv().unwrap_or_else(|_| {
                    slots += 1;
                    vec![0; BLOCK]
                })
            } else {
                buffers.recv().map_err(|_| stopped())?
            };
        }
        drop(tx);
        file.sync_all()?;
        let digest = worker.join().map_err(|_| stopped())?;
        Ok((size, digest))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Seek};

    #[test]
    fn bounded_pipeline_preserves_byte_order_hash_and_progress() {
        for len in [0, 37, BLOCK, 4 * BLOCK, 4 * BLOCK + 1, 15 * BLOCK + 113] {
            let input: Vec<_> = (0..len).map(|n| (n ^ (n >> 9) ^ (n >> 19)) as u8).collect();
            let mut file = tempfile::tempfile().unwrap();
            let mut last = 0;
            let (size, hash) = stage(&mut Cursor::new(&input), &mut file, |n| {
                assert!(n > last && n <= len as u64);
                last = n;
            })
            .unwrap();
            assert_eq!(last, len as u64);
            assert_eq!(size, last);
            assert_eq!(hash, hex::encode(Sha256::digest(&input)));
            file.rewind().unwrap();
            let mut output = Vec::new();
            file.read_to_end(&mut output).unwrap();
            assert_eq!(output, input);
        }
    }

    #[test]
    fn failed_read_joins_pipeline_and_returns_no_receipt() {
        struct Partial(usize);
        impl Read for Partial {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::Error::other("card removed"));
                }
                self.0 -= 1;
                bytes.fill(6);
                Ok(bytes.len())
            }
        }
        let mut file = tempfile::tempfile().unwrap();
        let error = stage(&mut Partial(10), &mut file, |_| {}).unwrap_err();
        assert_eq!(error.to_string(), "card removed");
    }
}
