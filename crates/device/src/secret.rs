//! Credentials. They live in the operating system's credential store and only ever pass through [`Secret`],
//! which cannot be printed or serialised by accident.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use async_trait::async_trait;
use zeroize::Zeroizing;

use crate::error::{Error, Result};

/// Text that must not leak: `Debug` is redacted, there is no `Display` or `Serialize`, and the memory is wiped.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Zeroizing::new(text.into()))
    }

    /// The text itself. Never log or store the result.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() { "Secret(empty)" } else { "Secret(…)" })
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

/// Which credential of a printer is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// API key, access token of a third-party service, or 3DPrinterOS session.
    ApiKey,
    Password,
    /// LAN access code of a Bambu printer or check code of a Flashforge printer.
    AccessCode,
    RefreshToken,
}

impl SecretKind {
    pub const ALL: [Self; 4] = [Self::ApiKey, Self::Password, Self::AccessCode, Self::RefreshToken];

    fn name(self) -> &'static str {
        match self {
            Self::ApiKey => "api-key",
            Self::Password => "password",
            Self::AccessCode => "access-code",
            Self::RefreshToken => "refresh-token",
        }
    }
}

/// Where credentials are kept, keyed by the printer's id.
#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn get(&self, printer: &str, kind: SecretKind) -> Result<Option<Secret>>;
    async fn set(&self, printer: &str, kind: SecretKind, secret: &Secret) -> Result<()>;
    /// Deleting a credential that does not exist is not an error.
    async fn delete(&self, printer: &str, kind: SecretKind) -> Result<()>;
}

/// The operating system's store: Keychain on macOS, Credential Manager on Windows, Secret Service on Linux.
#[derive(Debug, Clone)]
pub struct SystemSecretStore {
    service: &'static str,
}

impl Default for SystemSecretStore {
    fn default() -> Self {
        Self { service: "rslicer printer" }
    }
}

impl SystemSecretStore {
    /// The stores block, sometimes on a dialog that waits for the user, so they never run on an async worker.
    async fn run<T: Send + 'static>(
        &self,
        printer: &str,
        kind: SecretKind,
        action: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        let (service, account) = (self.service, format!("{printer}/{}", kind.name()));
        let outcome =
            tokio::task::spawn_blocking(move || keyring::Entry::new(service, &account).and_then(action))
                .await
                .map_err(|error| Error::SecretStore(error.to_string()))?;
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // `BadEncoding` carries the stored bytes; its message does not, but do not risk it.
            Err(keyring::Error::BadEncoding(_)) => {
                Err(Error::SecretStore("the stored value is not text".into()))
            }
            Err(error) => Err(Error::SecretStore(error.to_string())),
        }
    }
}

#[async_trait]
impl SecretStore for SystemSecretStore {
    async fn get(&self, printer: &str, kind: SecretKind) -> Result<Option<Secret>> {
        Ok(self.run(printer, kind, |entry| entry.get_password()).await?.map(Secret::new))
    }

    async fn set(&self, printer: &str, kind: SecretKind, secret: &Secret) -> Result<()> {
        let secret = secret.clone();
        self.run(printer, kind, move |entry| entry.set_password(secret.expose())).await.map(drop)
    }

    async fn delete(&self, printer: &str, kind: SecretKind) -> Result<()> {
        self.run(printer, kind, |entry| entry.delete_credential()).await.map(drop)
    }
}

/// Keeps credentials for the life of the process: for tests, and for users who do not want them stored.
#[derive(Debug, Default)]
pub struct MemorySecretStore(Mutex<HashMap<(String, SecretKind), Secret>>);

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn get(&self, printer: &str, kind: SecretKind) -> Result<Option<Secret>> {
        Ok(crate::lock(&self.0).get(&(printer.to_owned(), kind)).cloned())
    }

    async fn set(&self, printer: &str, kind: SecretKind, secret: &Secret) -> Result<()> {
        crate::lock(&self.0).insert((printer.to_owned(), kind), secret.clone());
        Ok(())
    }

    async fn delete(&self, printer: &str, kind: SecretKind) -> Result<()> {
        crate::lock(&self.0).remove(&(printer.to_owned(), kind));
        Ok(())
    }
}

/// The credentials of one printer, loaded when a connection is made.
#[derive(Debug, Clone, Default)]
pub struct Credentials {
    pub api_key: Secret,
    pub password: Secret,
    pub access_code: Secret,
    pub refresh_token: Secret,
}

impl Credentials {
    pub async fn load(store: &dyn SecretStore, printer: &str) -> Result<Self> {
        Ok(Self {
            api_key: store.get(printer, SecretKind::ApiKey).await?.unwrap_or_default(),
            password: store.get(printer, SecretKind::Password).await?.unwrap_or_default(),
            access_code: store.get(printer, SecretKind::AccessCode).await?.unwrap_or_default(),
            refresh_token: store.get(printer, SecretKind::RefreshToken).await?.unwrap_or_default(),
        })
    }

    /// Stores what is set and deletes what is empty.
    pub async fn save(&self, store: &dyn SecretStore, printer: &str) -> Result<()> {
        for (kind, secret) in [
            (SecretKind::ApiKey, &self.api_key),
            (SecretKind::Password, &self.password),
            (SecretKind::AccessCode, &self.access_code),
            (SecretKind::RefreshToken, &self.refresh_token),
        ] {
            if secret.is_empty() {
                store.delete(printer, kind).await?;
            } else {
                store.set(printer, kind, secret).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_never_printed() {
        let credentials = Credentials { api_key: "hunter2".into(), ..Default::default() };
        let text = format!("{credentials:?}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[tokio::test]
    async fn credentials_round_trip_and_empty_ones_are_deleted() {
        let store = MemorySecretStore::default();
        let mut credentials =
            Credentials { api_key: "k".into(), access_code: "c".into(), ..Default::default() };
        credentials.save(&store, "p1").await.unwrap();
        assert_eq!(Credentials::load(&store, "p1").await.unwrap().access_code.expose(), "c");
        assert!(Credentials::load(&store, "p2").await.unwrap().api_key.is_empty());
        credentials.api_key = Secret::default();
        credentials.save(&store, "p1").await.unwrap();
        assert_eq!(store.get("p1", SecretKind::ApiKey).await.unwrap(), None);
    }
}
