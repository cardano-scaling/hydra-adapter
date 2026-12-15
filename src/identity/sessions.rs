use super::{OwnershipChallenge, ParticipantAddress, proof::OwnershipProof};
use crate::{signing::SigningNetwork, workflow::ParticipantId};
use serde_json::{Value, json};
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

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UserAction {
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    CheckAddressStatus,
    ViewFunds,
    CreateOffer,
}

pub(crate) fn parse_user_action(input: &str) -> Option<UserAction> {
    match input.trim() {
        "1" => Some(UserAction::ViewHeadStatus),
        "2" => Some(UserAction::BrowseOffers),
        "3" => Some(UserAction::ConnectAddress),
        "4" => Some(UserAction::CheckAddressStatus),
        "5" => Some(UserAction::ViewFunds),
        "8" => Some(UserAction::CreateOffer),
        _ => None,
    }
}

fn menu_option(number: u8, description: &str, available: bool) -> Value {
    json!({
        "number": number,
        "label": format!("[{number}] {description}"),
        "description": description,
        "available": available,
    })
}

#[derive(Clone)]
pub(crate) struct IdentitySessions {
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    pub(super) origin: String,
    network: SigningNetwork,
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
    pub(crate) fn new(endpoint: &str, network: SigningNetwork) -> Result<Self, String> {
        let url = url::Url::parse(endpoint).map_err(|_| "invalid service URL")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || (url.scheme() == "http" && local))
            || url.host_str().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(
                "address verification requires an HTTPS root URL (HTTP allowed on loopback)".into(),
            );
        }
        Ok(Self {
            sessions: Arc::default(),
            origin: url.origin().ascii_serialization(),
            network,
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, HashMap<String, Session>>, IdentityError> {
        self.sessions.lock().map_err(|_| IdentityError::Unavailable)
    }

    pub(crate) fn menu(
        &self,
        context: &str,
        credential: Option<&str>,
        input: Option<&str>,
    ) -> Result<Value, IdentityError> {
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
        let verified = matches!(session.verification, Verification::Verified { .. });
        let mut options = vec![
            menu_option(1, "View Head status", true),
            menu_option(2, "Browse trade offers", true),
        ];
        if !verified {
            options.push(menu_option(3, "Connect address", true));
        }
        options.push(menu_option(4, "Check address status", true));
        let mut funds = menu_option(5, "View my funds", verified);
        if !verified {
            funds["reason"] = json!("Verify an address first");
        }
        options.push(funds);
        for (number, description, todo) in [
            (6, "Deposit from L1", "Find L1 funds and prepare a deposit"),
            (
                7,
                "Withdraw to L1 (decommit)",
                "Withdraw ADA or tokens with Head participant approval",
            ),
            (8, "Create an offer", "Choose assets and set trade terms"),
            (9, "Accept an offer", "Join a trade and review its terms"),
            (
                10,
                "View my trades",
                "Show your trades and signing progress",
            ),
            (11, "Cancel a trade", "Cancel an eligible trade"),
        ] {
            let mut option = menu_option(number, description, false);
            option["todo"] = json!(todo);
            options.push(option);
        }
        let mut data = json!({"prompt":"Select an action:","options":options,"sessionToken":token});
        match (input, input.and_then(parse_user_action)) {
            (None, _)
            | (
                _,
                Some(
                    UserAction::ViewHeadStatus
                    | UserAction::BrowseOffers
                    | UserAction::CheckAddressStatus,
                ),
            ) => {}
            (_, Some(UserAction::ViewFunds)) if verified => {}
            (_, Some(UserAction::ConnectAddress)) if !verified => {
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
                if let Verification::Pending {
                    token,
                    expires_unix,
                    ..
                } = &session.verification
                {
                    data["verificationUrl"] = json!(format!("{}/identity/{token}/", self.origin));
                    data["verificationExpiresAt"] = json!(expires_unix);
                }
            }
            _ => data["error"] = json!("Choose one of the available numbers"),
        }
        data["identity"] = match &session.verification {
            Verification::NotStarted => json!({"status":"notConnected"}),
            Verification::Pending { expires_at, .. } => {
                json!({"status":if now >= *expires_at {"expired"} else {"pending"}})
            }
            Verification::Cancelled { .. } => json!({"status":"cancelled"}),
            Verification::Verified { address, .. } => json!({
                "status":"verified", "participantId":session.participant_id,
                "address":address.address.to_bech32().map_err(|_| IdentityError::Unavailable)?,
                "network":self.network,
            }),
        };
        Ok(data)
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

    pub(super) fn view(&self, token: &str) -> Result<Value, IdentityError> {
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        let Verification::Pending { expires_unix, .. } = &session.verification else {
            return Err(IdentityError::Gone);
        };
        Ok(
            json!({"participantId":session.participant_id,"network":self.network,"expiresAt":expires_unix}),
        )
    }

    pub(super) fn challenge(&self, token: &str, text: &str) -> Result<Value, IdentityError> {
        if text.len() > 256 {
            return Err(IdentityError::Invalid("Address is too long".into()));
        }
        let address = ParticipantAddress::try_from(text.trim())
            .map_err(|e| IdentityError::Invalid(e.to_string()))?;
        let expected = if matches!(self.network, SigningNetwork::Mainnet) {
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
        Ok(json!({
            "participantId":challenge.participant_id, "network":self.network,
            "address":challenge.address.address.to_bech32().map_err(|_| IdentityError::Unavailable)?,
            "addressHex":hex::encode(challenge.address.address.to_vec()),
            "paymentKeyHash":challenge.address.payment_key_hash().to_string(),
            "payloadHex":hex::encode(&challenge.payload), "expiresAt":expires_unix,
        }))
    }

    pub(super) fn verify(
        &self,
        token: &str,
        proof: &OwnershipProof,
    ) -> Result<Value, IdentityError> {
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
        Ok(json!({"status":"verified"}))
    }

    pub(super) fn cancel(&self, token: &str) -> Result<Value, IdentityError> {
        let mut sessions = self.lock()?;
        let session = Self::pending(&mut sessions, token, Instant::now())?;
        session.verification = Verification::Cancelled {
            token: token.into(),
        };
        Ok(json!({"status":"cancelled"}))
    }
}
