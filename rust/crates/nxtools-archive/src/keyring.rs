//! Operation-scoped passwords and the member each one was proven to open.
//! Secrets stay zeroized on drop and never reach a frame, a snapshot or a diagnostic.
use crate::{ArchiveError, Result, interaction::SecretPassword};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

/// An encrypted listing is unlocked before any member ordinal exists.
#[cfg(feature = "isolated-codecs")]
pub(crate) const LISTING: u64 = u64::MAX;
const MAX_SECRETS: usize = 256;

/// Why one candidate failed, and whether a different password could still succeed.
pub(crate) enum Refusal {
    /// The candidate does not fit; a later answer may.
    Password(ArchiveError),
    /// The candidate fits but the payload is damaged; only another known candidate may still fit.
    Data(ArchiveError),
    /// Unrelated to the password.
    Stop(ArchiveError),
}
impl Refusal {
    /// Classify one encrypted member decode. Unless the format can tell a wrong password apart
    /// (`authenticated`), sizes and codec properties read with one may be garbage.
    pub(crate) fn member(error: ArchiveError, authenticated: bool) -> Self {
        match error {
            ArchiveError::PasswordRequired | ArchiveError::WrongPassword => Self::Password(error),
            ArchiveError::AuthenticationOrDataError if authenticated => Self::Data(error),
            ArchiveError::AuthenticationOrDataError
            | ArchiveError::ResourceLimit
            | ArchiveError::UnsupportedMethod
                if !authenticated =>
            {
                Self::Password(error)
            }
            _ => Self::Stop(error),
        }
    }
    pub(crate) fn error(self) -> ArchiveError {
        match self {
            Self::Password(error) | Self::Data(error) | Self::Stop(error) => error,
        }
    }
}

/// A complete verified decode. `secret` is empty for a payload that needs no password.
#[derive(Clone)]
pub(crate) struct Proof {
    secret: Option<Arc<SecretPassword>>,
    pub bytes: u64,
}
impl Proof {
    pub(crate) fn password(&self) -> Option<&str> {
        self.secret.as_deref().map(SecretPassword::expose)
    }
    /// The same password verified another member.
    #[cfg(all(windows, feature = "isolated-codecs"))]
    pub(crate) fn with_bytes(&self, bytes: u64) -> Self {
        Self {
            secret: self.secret.clone(),
            bytes,
        }
    }
}

struct Blocked {
    key: u64,
    member: Option<String>,
    refused: Vec<Arc<SecretPassword>>,
}
#[derive(Default)]
struct State {
    secrets: Vec<Arc<SecretPassword>>,
    proofs: HashMap<u64, Proof>,
    /// Key the newest secret was typed for; a preset secret was typed for whatever comes first.
    asked: Option<u64>,
    blocked: Option<Blocked>,
    source: Option<[u8; 32]>,
}
impl State {
    fn proven(&self, secret: &str) -> bool {
        self.proofs
            .values()
            .any(|proof| proof.password() == Some(secret))
    }
}

#[derive(Default)]
pub(crate) struct Keyring(Mutex<State>);
impl Keyring {
    fn state(&self) -> Result<MutexGuard<'_, State>> {
        self.0.lock().map_err(|_| ArchiveError::IoFailure)
    }
    /// Proofs are reusable only while every attempt reads the same source revision.
    pub(crate) fn bind(&self, digest: [u8; 32]) -> Result<()> {
        let mut state = self.state()?;
        if state.source.is_some_and(|bound| bound != digest) {
            return Err(ArchiveError::SourceChanged);
        }
        state.source = Some(digest);
        Ok(())
    }
    /// Add a candidate without replacing the ones other members already depend on.
    pub(crate) fn offer(&self, secret: SecretPassword, asked: Option<u64>) -> Result<()> {
        let mut state = self.state()?;
        if state.secrets.len() >= MAX_SECRETS {
            return Err(ArchiveError::ResourceLimit);
        }
        state.secrets.push(Arc::new(secret));
        state.asked = asked;
        Ok(())
    }
    pub(crate) fn blocked(&self) -> Result<Option<(u64, Option<String>)>> {
        Ok(self
            .state()?
            .blocked
            .as_ref()
            .map(|blocked| (blocked.key, blocked.member.clone())))
    }
    pub(crate) fn proof(&self, key: u64) -> Result<Option<Proof>> {
        Ok(self.state()?.proofs.get(&key).cloned())
    }
    /// Remember a payload that decoded completely without a password.
    pub(crate) fn record_plain(&self, key: u64, bytes: u64) -> Result<()> {
        self.state()?.proofs.insert(
            key,
            Proof {
                secret: None,
                bytes,
            },
        );
        Ok(())
    }
    #[cfg(all(windows, feature = "isolated-codecs"))]
    pub(crate) fn record(&self, key: u64, proof: Proof) -> Result<()> {
        self.state()?.proofs.insert(key, proof);
        Ok(())
    }
    #[cfg(feature = "isolated-codecs")]
    pub(crate) fn proven(&self, secret: &str) -> Result<bool> {
        Ok(self.state()?.proven(secret))
    }
    /// Try the known passwords, newest first, until one completes `decode` for `key`.
    /// `decode` must verify the whole payload: a short verifier alone can match by chance.
    pub(crate) fn resolve(
        &self,
        key: u64,
        member: Option<&str>,
        mut decode: impl FnMut(Option<&str>) -> std::result::Result<u64, Refusal>,
    ) -> Result<Proof> {
        let (secrets, refused) = {
            let state = self.state()?;
            if let Some(proof) = state.proofs.get(&key) {
                return Ok(proof.clone());
            }
            let refused = state
                .blocked
                .as_ref()
                .filter(|blocked| blocked.key == key)
                .map(|blocked| blocked.refused.clone())
                .unwrap_or_default();
            (state.secrets.clone(), refused)
        };
        let mut newest = None;
        let mut damaged = None;
        for secret in secrets
            .iter()
            .rev()
            .filter(|secret| !refused.iter().any(|known| Arc::ptr_eq(known, secret)))
        {
            match decode(Some(secret.expose())) {
                Ok(bytes) => {
                    let proof = Proof {
                        secret: Some(secret.clone()),
                        bytes,
                    };
                    let mut state = self.state()?;
                    state.proofs.insert(key, proof.clone());
                    state.blocked = None;
                    return Ok(proof);
                }
                Err(Refusal::Password(error)) => {
                    newest.get_or_insert(error);
                }
                Err(Refusal::Data(error)) => {
                    damaged.get_or_insert(error);
                }
                Err(Refusal::Stop(error)) => return Err(error),
            }
        }
        if secrets.is_empty() {
            match decode(None) {
                Ok(bytes) => {
                    self.record_plain(key, bytes)?;
                    return Ok(Proof {
                        secret: None,
                        bytes,
                    });
                }
                Err(Refusal::Password(error)) => newest = Some(error),
                Err(refusal) => return Err(refusal.error()),
            }
        }
        if let Some(error) = damaged {
            return Err(error);
        }
        let mut state = self.state()?;
        // A password that already opened something else was never an answer for this member.
        let answered = secrets.last().is_none_or(|secret| {
            state.asked == Some(key)
                || state.asked.is_none() && !state.proven(secret.expose())
        });
        state.blocked = Some(Blocked {
            key,
            member: member.map(str::to_owned),
            refused: secrets,
        });
        Err(if answered {
            newest.unwrap_or(ArchiveError::PasswordRequired)
        } else {
            ArchiveError::PasswordRequired
        })
    }
}
