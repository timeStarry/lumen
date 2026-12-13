//! Independent desktop and CLI processes share the settings file and keyring.
//! Serialize read/modify/publish on a stable sibling; the JSON itself is
//! atomically replaced so a lock on its old inode cannot protect a new writer.
use super::{
    environment_credentials, AvailabilityCell, SourceState, StorageConfig, StorageRegistry,
};
use anyhow::{Context, Result};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::Path,
    sync::Arc,
};

pub(super) fn read_configs(path: &Path) -> Result<Vec<StorageConfig>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).context("Cannot read storage settings"),
    }
}

pub(super) fn new_state(config: &mut StorageConfig) -> SourceState {
    config.connected = false;
    let credentials = environment_credentials(config);
    config.credential_status = if config.kind == "local" {
        "not_required"
    } else if credentials.is_some() {
        "session"
    } else if config.remember_credentials {
        "system"
    } else {
        "missing"
    }
    .into();
    SourceState {
        from_environment: credentials.is_some(),
        credentials,
        credential_status: config.credential_status.clone(),
        availability: Arc::new(AvailabilityCell::default()),
        write: Arc::default(),
        prefix_writes: Arc::default(),
    }
}

impl StorageRegistry {
    fn registry_lock(&self, exclusive: bool) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.config_path.with_file_name("storage.lock"))?;
        if exclusive {
            file.lock()?;
        } else {
            file.lock_shared()?;
        }
        Ok(file)
    }

    /// The caller keeps this handle through publication or candidate
    /// construction. A network request never runs while it is held.
    pub(super) fn locked_snapshot(&mut self, exclusive: bool) -> Result<File> {
        let guard = self.registry_lock(exclusive)?;
        let mut latest = read_configs(&self.config_path)?;
        let old: HashMap<_, _> = self.configs.iter().map(|c| (c.id.as_str(), c)).collect();
        let mut unchanged = HashSet::new();
        let mut added = HashMap::new();
        for config in &mut latest {
            if let Some(previous) = old.get(config.id.as_str()) {
                // The serialized status is advisory, local session state is authoritative.
                config
                    .credential_status
                    .clone_from(&previous.credential_status);
                config.connected = false;
                if config == *previous {
                    unchanged.insert(config.id.clone());
                    continue;
                }
            }
            added.insert(config.id.clone(), new_state(config));
        }
        let states = self
            .states
            .get_mut()
            .map_err(|_| anyhow::anyhow!("Credential state is unavailable"))?;
        let clients = self
            .clients
            .get_mut()
            .map_err(|_| anyhow::anyhow!("Storage connection lock is unavailable"))?;
        // A changed revision includes a password-only rotation. Discard old
        // cached credentials, certificate clients and prior write grants.
        states.retain(|id, _| unchanged.contains(id));
        clients.retain(|id, _| unchanged.contains(id));
        states.extend(added);
        self.configs = latest;
        Ok(guard)
    }

    /// Construct a lazy snapshot against the latest settings and keyring.
    /// Callers perform actual network I/O only after this method returns.
    pub fn capture<T>(
        &mut self,
        id: &str,
        revision: Option<&str>,
        capture: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let _guard = self.locked_snapshot(false)?;
        if let Some(expected) = revision {
            anyhow::ensure!(
                self.config(id)?.revision == expected,
                "E_CONFLICT: Storage location changed; reopen its connection settings"
            );
        }
        capture(self)
    }

    /// Hold the settings lock through lazy credential resolution only.
    /// A changed account can expose a different folder at the same URL.
    pub fn open_reviewed_writer(
        &mut self,
        id: &str,
        revision: &str,
    ) -> Result<super::RemoteWriter> {
        let _guard = self.locked_snapshot(false)?;
        anyhow::ensure!(
            self.config(id)?.revision == revision,
            "E_CONFLICT: Storage location changed; review the import plan again"
        );
        self.open_writer(id)
    }

    /// Refresh a long-lived service before listing locations or constructing
    /// connection snapshots. This is local only, including for remote sources.
    pub fn refresh(&mut self) -> Result<()> {
        drop(self.locked_snapshot(false)?);
        Ok(())
    }
}
