//! Browser response projection. Session decisions do not depend on these JSON fields.
use super::{ChallengeView, VerificationView};
use serde_json::{Value, json};

pub(crate) fn verification(view: VerificationView) -> Value {
    json!({
        "participantId": view.participant_id,
        "network": view.network,
        "expiresAt": view.expires_at,
    })
}

pub(crate) fn challenge(view: ChallengeView) -> Value {
    json!({
        "participantId": view.participant_id,
        "network": view.network,
        "address": view.address,
        "addressHex": view.address_hex,
        "paymentKeyHash": view.payment_key_hash,
        "payloadHex": view.payload_hex,
        "expiresAt": view.expires_at,
    })
}
