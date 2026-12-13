//! Shared status and connection binding for explicit library indexing jobs.
use super::*;

pub(super) type Jobs<T> = Mutex<HashMap<String, Arc<Mutex<T>>>>;

/// Workers commit before publishing terminal progress. Sample in reverse
/// order, dropping the mutex before SQLite I/O. A terminal response must
/// already include the worker's last write, even when a poll straddles it.
pub(super) fn snapshot<T: Serialize>(
    jobs: &Jobs<T>,
    id: &str,
    read_stats: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let job = jobs
        .lock()
        .map_err(|_| anyhow!("Indexing jobs unavailable"))?
        .get(id)
        .cloned();
    let progress = match job {
        Some(job) => serde_json::to_value(
            &*job
                .lock()
                .map_err(|_| anyhow!("Indexing progress unavailable"))?,
        )?,
        None => Value::Null,
    };
    let mut stats = read_stats()?;
    stats["library_id"] = json!(id);
    stats["job"] = progress;
    Ok(stats)
}

/// Pin the caller's connection, not credentials. Reconnecting in this process
/// or another one must never retarget the next item or a range fallback.
pub(super) struct JobSource {
    registry: Arc<Mutex<StorageRegistry>>,
    location: Option<(String, String)>,
}

impl JobSource {
    pub(super) fn bind(service: &Service, library: &Library) -> Result<Self> {
        let location = match &library.storage_id {
            Some(id) => Some((id.clone(), service.source(id)?.revision)),
            None => None,
        };
        Ok(Self {
            registry: Arc::clone(&service.storage),
            location,
        })
    }

    /// Only create lazy readers under the registry lock. All HTTP, hashing,
    /// parsing and local catalog writes happen outside it.
    pub(super) fn capture<T>(
        &self,
        open: impl FnOnce(&StorageRegistry, &str) -> Result<T>,
    ) -> Result<T> {
        let (id, revision) = self
            .location
            .as_ref()
            .context("E_NOT_FOUND: Remote library has no source")?;
        self.registry
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .capture(id, Some(revision), |storage| Ok(open(storage, id)))
            .context("E_CONFLICT: 存储位置已变更或不可用，请检查连接后重新开始索引。")?
    }

    /// A response may have been in flight during a change. Validate before
    /// publishing it to the catalog, including results from cached originals.
    pub(super) fn verify(&self) -> Result<()> {
        match self.location {
            Some(_) => self.capture(|_, _| Ok(())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishing_during_a_catalog_read_cannot_publish_stale_terminal_counts() {
        let jobs = Jobs::default();
        let job = Arc::new(Mutex::new(json!({"status":"running", "processed":0})));
        jobs.lock()
            .unwrap()
            .insert("photos".into(), Arc::clone(&job));
        let first = snapshot(&jobs, "photos", || {
            // The query started before the final commit, then the worker
            // finished before the old rows reached our caller.
            assert!(jobs.try_lock().is_ok());
            *job.try_lock().unwrap() = json!({"status":"completed", "processed":1});
            Ok(json!({"pending":1, "known":0}))
        })
        .unwrap();
        assert_eq!(first["job"]["status"], "running");
        assert_eq!(first["pending"], 1);
        let last = snapshot(&jobs, "photos", || Ok(json!({"pending":0, "known":1}))).unwrap();
        assert_eq!(last["job"]["status"], "completed");
        assert_eq!(last["known"], last["job"]["processed"]);
        assert_eq!(last["pending"], 0);
    }
}
