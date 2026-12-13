//! An endpoint can show a different filesystem to each account. A library
//! cannot safely carry cached originals, hashes or sidecar writes across them.
use super::{
    atomic_json, credentials, credentials_valid, Credentials, StorageConfig, StorageRegistry,
};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

/// A per-connection comparison tag for the public account identifier only.
/// Never derive it from passwords, secret keys or session tokens. This is a
/// change detector, not authentication or proof of server-side ownership.
pub(super) fn tag(config: &StorageConfig, credentials: &Credentials) -> String {
    let account = if config.kind == "s3" {
        credentials.access_key.as_deref()
    } else {
        credentials.username.as_deref()
    };
    let mut hash = Sha256::new();
    hash.update(b"Lumen account binding v1\0");
    hash.update(config.id.as_bytes());
    hash.update([0]);
    hash.update(config.kind.as_bytes());
    hash.update([0, u8::from(account.is_some())]);
    if let Some(account) = account {
        hash.update(account.as_bytes());
    }
    hex::encode(hash.finalize())
}

/// The tag belongs solely to the private settings file. StorageConfig's
/// normal serialization never exposes it to CLI, UI or catalog consumers.
pub(super) fn save(path: &Path, configs: &[StorageConfig]) -> Result<()> {
    #[derive(Serialize)]
    struct Stored<'a> {
        #[serde(flatten)]
        config: &'a StorageConfig,
        #[serde(skip_serializing_if = "Option::is_none")]
        account_binding: Option<&'a str>,
    }
    let saved = configs
        .iter()
        .map(|config| Stored {
            config,
            account_binding: config.account_binding.as_deref(),
        })
        .collect::<Vec<_>>();
    atomic_json(path, &saved)
}

pub(super) fn check_library(
    config: &StorageConfig,
    previous: Option<&StorageConfig>,
    confirmed_legacy: bool,
    is_bound: impl FnOnce(&str) -> Result<bool>,
) -> Result<()> {
    let Some(previous) = previous else {
        return Ok(());
    };
    if config.kind == "local"
        || config.account_binding == previous.account_binding
        || !is_bound(&config.id)?
    {
        return Ok(());
    }
    if previous.account_binding.is_none() {
        ensure!(confirmed_legacy,
            "E_CONFIRM_ACCOUNT: Cannot identify the previous library account. Confirm this is the same account before reconnecting");
        return Ok(());
    }
    bail!("E_CONFLICT: Cannot change the account of a linked library. Use the original account or a separate storage location")
}

pub(super) fn check_runtime(config: &StorageConfig, current: &Credentials) -> Result<()> {
    if let Some(expected) = &config.account_binding {
        ensure!(expected == &tag(config, current),
            "E_CONFLICT: Credentials do not match the linked storage account. Reconnect with the original account");
    }
    Ok(())
}

impl StorageRegistry {
    /// Environment variables are session-only overrides. In particular,
    /// renaming a saved location must not persist an override to the vault.
    pub(super) fn credentials_for_edit(&self, config: &StorageConfig) -> Result<Credentials> {
        let overridden = self
            .states
            .lock()
            .map_err(|_| anyhow::anyhow!("Credential state is unavailable"))?
            .get(&config.id)
            .is_some_and(|state| state.from_environment);
        if !overridden {
            return self.credentials_for(config);
        }
        ensure!(
            config.remember_credentials,
            "Credentials are missing; enter them again to save this connection"
        );
        let secret = self
            .credential_store
            .load(&self.credential_key(config))?
            .context(
                "Saved credentials were not found in the system credential store; enter them again",
            )?;
        let credentials = credentials::decode(&secret)?;
        ensure!(
            credentials_valid(&config.kind, &credentials),
            "Saved credential record is unreadable"
        );
        check_runtime(config, &credentials)?;
        Ok(credentials)
    }
}
