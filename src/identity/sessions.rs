use super::{OwnershipChallenge, ParticipantAddress, proof::OwnershipProof};
use crate::{
    config::{Network, ServiceEndpoint},
    conversation::{MenuDecision, MenuInput, UserAction, decide, main_menu, menu::Menu},
    workflow::ParticipantId,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CHALLENGE_TTL: Duration = Duration::from_secs(300);
const SESSION_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const MAX_SESSIONS: usize = 1024;

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(crate) struct VerifiedParticipant {
    pub participant_id: ParticipantId,
    pub address: String,
    pub network: Network,
}

pub(crate) enum IdentityView {
    NotConnected,
    Pending,
    Expired,
    Cancelled,
    Verified(VerifiedParticipant),
}

pub(crate) struct VerificationLink {
    pub url: String,
    pub expires_at: u64,
}

pub(crate) struct MenuSession {
    pub token: String,
    pub identity: IdentityView,
    pub decision: MenuDecision,
    pub menu: Menu<UserAction>,
    pub verification: Option<VerificationLink>,
}

pub(crate) struct VerificationView {
    pub participant_id: ParticipantId,
    pub network: Network,
    pub expires_at: u64,
}

pub(crate) struct ChallengeView {
    pub participant_id: ParticipantId,
    pub network: Network,
    pub address: String,
    pub address_hex: String,
    pub payment_key_hash: String,
    pub payload_hex: String,
    pub expires_at: u64,
}

#[derive(Clone)]
pub(crate) struct IdentitySessions {
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    pub(super) origin: String,
    network: Network,
}

struct Session {
    participant_id: ParticipantId,
    context_id: String,
    expires_at: Instant,
    verification: Verification,
}

enum Verification {
    NotStarted,
    Pending {
        token: String,
        expires_at: Instant,
        expires_unix: u64,
        challenge: Option<OwnershipChallenge>,
    },
    Verified {
        token: String,
        address: ParticipantAddress,
    },
    Cancelled {
        token: String,
    },
}

#[derive(Debug)]
pub(crate) enum IdentityError {
    Invalid(String),
    Missing,
    Gone,
    Unavailable,
    Capacity,
}

impl IdentitySessions {
    pub(crate) fn new(endpoint: &str, network: Network) -> Result<Self, String> {
        let endpoint = ServiceEndpoint::parse(endpoint)?;
        Ok(Self {
            sessions: Arc::default(),
            origin: endpoint.origin().to_owned(),
            network,
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, HashMap<String, Session>>, IdentityError> {
        self.sessions.lock().map_err(|_| IdentityError::Unavailable)
    }

    pub(crate) fn resolve_menu(
        &self,
        context: &str,
        credential: Option<&str>,
        input: Option<&str>,
    ) -> Result<MenuSession, IdentityError> {
        if context.len() > 256 || credential.is_some_and(|token| token.len() != 32) {
            return Err(IdentityError::Invalid(
                "Invalid session or conversation context".into(),
            ));
        }
        let now = Instant::now();
        let mut sessions = self.lock()?;
        sessions.retain(|_, session| now < session.expires_at);
        let token = match credential {
            Some(token) => token.to_owned(),
            None => {
                if sessions.len() >= MAX_SESSIONS {
                    return Err(IdentityError::Capacity);
                }
                let token = uuid::Uuid::new_v4().simple().to_string();
                sessions.insert(
                    token.clone(),
                    Session {
                        participant_id: ParticipantId::new(),
                        context_id: context.into(),
                        expires_at: now + SESSION_TTL,
                        verification: Verification::NotStarted,
                    },
                );
                token
            }
        };
        let session = sessions
            .get_mut(&token)
            .filter(|s| s.context_id == context)
            .ok_or_else(|| {
                IdentityError::Invalid(
                    "Invalid or expired session token or conversation context".into(),
                )
            })?;
        let verified = match &session.verification {
            Verification::Verified { address, .. } => Some(VerifiedParticipant {
                participant_id: session.participant_id,
                address: address
                    .address
                    .to_bech32()
                    .map_err(|_| IdentityError::Unavailable)?,
                network: self.network,
            }),
            _ => None,
        };
        let menu = main_menu(verified.is_some());
        let decision = decide(MenuInput::parse(input, &menu), verified.clone());
        let verification = if matches!(decision, MenuDecision::ConnectAddress) {
            let existing = matches!(&session.verification, Verification::Pending { expires_at, .. } if now < *expires_at);
            if !existing {
                let lifetime = CHALLENGE_TTL.min(session.expires_at.duration_since(now));
                let expires_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| IdentityError::Unavailable)?
                    .as_secs()
                    + lifetime.as_secs();
                session.verification = Verification::Pending {
                    token: uuid::Uuid::new_v4().simple().to_string(),
                    expires_at: now + lifetime,
                    expires_unix,
                    challenge: None,
                };
            }
            let Verification::Pending {
                token,
                expires_unix,
                ..
            } = &session.verification
            else {
                return Err(IdentityError::Unavailable);
            };
            Some(VerificationLink {
                url: format!("{}/identity/{token}/", self.origin),
                expires_at: *expires_unix,
            })
        } else {
            None
        };
        let identity = match &session.verification {
            Verification::NotStarted => IdentityView::NotConnected,
            Verification::Pending { expires_at, .. } if now >= *expires_at => IdentityView::Expired,
            Verification::Pending { .. } => IdentityView::Pending,
            Verification::Cancelled { .. } => IdentityView::Cancelled,
            Verification::Verified { .. } => {
                IdentityView::Verified(verified.ok_or(IdentityError::Unavailable)?)
            }
        };
        Ok(MenuSession {
            token,
            identity,
            decision,
            menu,
            verification,
        })
    }

    pub(crate) fn verified_address(
        &self,
        context: &str,
        credential: &str,
    ) -> Result<String, IdentityError> {
        let sessions = self.lock()?;
        let session = sessions
            .get(credential)
            .filter(|session| session.context_id == context && Instant::now() < session.expires_at)
            .ok_or_else(|| IdentityError::Invalid("Invalid or expired session".into()))?;
        match &session.verification {
            Verification::Verified { address, .. } => address
                .address
                .to_bech32()
                .map_err(|_| IdentityError::Unavailable),
            _ => Err(IdentityError::Invalid("Verify an address first".into())),
        }
    }

    fn pending<'a>(
        sessions: &'a mut HashMap<String, Session>,
        token: &str,
        now: Instant,
    ) -> Result<&'a mut Session, IdentityError> {
        let session = sessions
            .values_mut()
            .find(|s| match &s.verification {
                Verification::NotStarted => false,
                Verification::Pending { token: t, .. }
                | Verification::Verified { token: t, .. }
                | Verification::Cancelled { token: t } => t == token,
            })
            .ok_or(IdentityError::Missing)?;
        if now >= session.expires_at {
            return Err(IdentityError::Gone);
        }
        match &session.verification {
            Verification::Pending { expires_at, .. } if now < *expires_at => Ok(session),
            _ => Err(IdentityError::Gone),
        }
    }

    pub(super) fn view(&self, token: &str) -> Result<VerificationView, IdentityError> {
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        let Verification::Pending { expires_unix, .. } = &session.verification else {
            return Err(IdentityError::Gone);
        };
        Ok(VerificationView {
            participant_id: session.participant_id,
            network: self.network,
            expires_at: *expires_unix,
        })
    }

    pub(super) fn prepare_challenge(
        &self,
        token: &str,
        text: &str,
    ) -> Result<ChallengeView, IdentityError> {
        if text.len() > 256 {
            return Err(IdentityError::Invalid("Address is too long".into()));
        }
        let address = ParticipantAddress::try_from(text.trim())
            .map_err(|e| IdentityError::Invalid(e.to_string()))?;
        let expected = if matches!(self.network, Network::Mainnet) {
            1
        } else {
            0
        };
        if address.address.network().value() != expected {
            return Err(IdentityError::Invalid(
                "Address is on the wrong network".into(),
            ));
        }
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        let Verification::Pending {
            challenge,
            expires_at,
            expires_unix,
            ..
        } = &mut session.verification
        else {
            return Err(IdentityError::Gone);
        };
        if !challenge.as_ref().is_some_and(|c| c.address == address) {
            *challenge = Some(OwnershipChallenge::new(
                session.participant_id,
                address,
                &self.origin,
                *expires_at,
            ));
        }
        let challenge = challenge.as_ref().ok_or(IdentityError::Unavailable)?;
        Ok(ChallengeView {
            participant_id: challenge.participant_id,
            network: self.network,
            address: challenge
                .address
                .address
                .to_bech32()
                .map_err(|_| IdentityError::Unavailable)?,
            address_hex: hex::encode(challenge.address.address.to_vec()),
            payment_key_hash: challenge.address.payment_key_hash().to_string(),
            payload_hex: hex::encode(&challenge.payload),
            expires_at: *expires_unix,
        })
    }

    pub(super) fn verify(&self, token: &str, proof: &OwnershipProof) -> Result<(), IdentityError> {
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        let Verification::Pending {
            challenge: Some(challenge),
            ..
        } = &session.verification
        else {
            return Err(IdentityError::Invalid(
                "Choose an address before signing".into(),
            ));
        };
        if challenge.is_expired(Instant::now()) {
            return Err(IdentityError::Gone);
        }
        proof.verify(challenge)?;
        if challenge.is_expired(Instant::now()) {
            return Err(IdentityError::Gone);
        }
        // The lock covers verification and consumption: two submissions cannot both succeed.
        session.verification = Verification::Verified {
            token: token.into(),
            address: challenge.address.clone(),
        };
        Ok(())
    }

    pub(super) fn cancel(&self, token: &str) -> Result<(), IdentityError> {
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        session.verification = Verification::Cancelled {
            token: token.into(),
        };
        Ok(())
    }
}
