use super::*;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/signing.json")).unwrap()
}

fn session(cbor: &str, keys: &[usize]) -> SigningSession {
    let fixture = fixture();
    SigningSession::new(
        PreparedSigningRequest {
            cbor_hex: fixture[cbor].as_str().unwrap().into(),
            target: SigningTarget::L1,
            network: SigningNetwork::Preview,
            expected_signers: keys
                .iter()
                .map(|index| {
                    fixture["signerHashes"][index]
                        .as_str()
                        .unwrap()
                        .parse()
                        .unwrap()
                })
                .collect(),
        },
        "http://localhost:8080",
        Duration::from_secs(60),
    )
    .unwrap()
}

fn token(session: &SigningSession, index: usize) -> String {
    let hash = fixture()["signerHashes"][index]
        .as_str()
        .unwrap()
        .to_owned();
    session
        .0
        .lock()
        .unwrap()
        .signers
        .iter()
        .find(|s| s.key_hash.to_string() == hash)
        .unwrap()
        .token
        .clone()
}

#[test]
fn signatures_from_concurrent_pages_merge_and_submission_starts_once() {
    let s = session("cborHex", &[0, 1]);
    let a = token(&s, 0);
    let b = token(&s, 1);
    assert!(
        s.accept(&a, fixture()["signedA"].as_str().unwrap())
            .unwrap()
            .is_none()
    );
    assert!(matches!(s.view(&a), Err(WebError::Gone)));
    let (merged, _) = s
        .accept(&b, fixture()["signedB"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(Transaction::decode(&merged).unwrap().signatures.len(), 2);
    assert_eq!(s.status()["phase"], "submitting");
    assert!(s.status()["signingLinks"].as_array().unwrap().is_empty());
    assert!(matches!(s.accept(&b, &merged), Err(WebError::Gone)));
}

#[test]
fn completed_signer_cannot_cancel_another_signers_pending_request() {
    let session = session("cborHex", &[0, 1]);
    let first = token(&session, 0);
    let second = token(&session, 1);
    session
        .accept(&first, fixture()["signedA"].as_str().unwrap())
        .unwrap();

    assert!(matches!(session.cancel(&first), Err(WebError::Gone)));
    assert_eq!(session.status()["phase"], "awaitingSignatures");
    assert!(session.view(&second).is_ok());
    session.cancel(&second).unwrap();
    assert_eq!(session.status()["phase"], "cancelled");
}

#[test]
fn modified_body_wrong_key_and_invalid_signatures_leave_request_pending() {
    let s = session("cborHex", &[0]);
    let token = token(&s, 0);
    let fixture = fixture();
    for bad in [
        fixture["cborHex"].as_str().unwrap().to_owned(),
        fixture["signedOther"].as_str().unwrap().into(),
        fixture["signedA"]
            .as_str()
            .unwrap()
            .replace("004c4b40", "004c4b41"),
        format!("{}00", fixture["signedA"].as_str().unwrap()),
        "deadbeef".into(),
    ] {
        assert!(s.accept(&token, &bad).is_err());
        assert_eq!(s.status()["phase"], "awaitingSignatures");
    }
    assert!(
        s.accept(&token, fixture["signedA"].as_str().unwrap())
            .unwrap()
            .is_some()
    );
}

#[test]
fn existing_deposit_witness_cannot_be_dropped() {
    let s = session("signedB", &[0]);
    let token = token(&s, 0);
    assert!(
        s.accept(&token, fixture()["signedA"].as_str().unwrap())
            .is_err()
    );
    let mut signed = Transaction::decode(fixture()["signedA"].as_str().unwrap()).unwrap();
    signed.signatures.extend(
        Transaction::decode(fixture()["signedB"].as_str().unwrap())
            .unwrap()
            .signatures,
    );
    assert!(
        s.accept(&token, &signed.to_hex().unwrap())
            .unwrap()
            .is_some()
    );
}

#[test]
fn rejects_false_validity_flag_and_malformed_body() {
    let s = session("cborHex", &[0]);
    let token = token(&s, 0);
    let mut signed = Transaction::decode(fixture()["signedA"].as_str().unwrap()).unwrap();
    // A valid signature covers the body, but replacing the validity flag is still forbidden.
    let cbor = signed.to_hex().unwrap();
    assert!(
        s.accept(&token, &format!("{}f4f6", &cbor[..cbor.len() - 4]))
            .is_err()
    );
    signed.body.push(0);
    assert!(s.accept(&token, &signed.to_hex().unwrap()).is_err());
}

#[test]
fn valid_signatures_do_not_allow_changing_auxiliary_data_or_scripts() {
    use pallas_codec::minicbor;
    use pallas_primitives::conway::{NativeScript, Tx};

    let fixture = fixture();
    let original = fixture["signedA"].as_str().unwrap();
    // Replace auxiliary null with valid metadata: label 1 contains the string "a".
    let changed_metadata = format!("{}a1016161", &original[..original.len() - 2]);

    let bytes = hex::decode(original).unwrap();
    let mut tx: Tx<'_> = minicbor::decode(&bytes).unwrap();
    tx.transaction_witness_set.native_script = Some(
        vec![NativeScript::ScriptPubkey([0; 28].into()).into()]
            .try_into()
            .unwrap(),
    );
    let changed_script = hex::encode(minicbor::to_vec(tx).unwrap());
    let original = Transaction::decode(original).unwrap();

    for changed in [changed_metadata, changed_script] {
        // Decoding verifies the signature, so rejection must come from payload binding.
        let decoded = Transaction::decode(&changed).unwrap();
        assert_eq!(decoded.body, original.body);
        assert_eq!(decoded.signatures, original.signatures);

        let session = session("cborHex", &[0]);
        let token = token(&session, 0);
        assert!(matches!(
            session.accept(&token, &changed),
            Err(WebError::Invalid(message))
                if message == "transaction body, scripts, validity flag or auxiliary data changed"
        ));
        assert_eq!(session.status()["phase"], "awaitingSignatures");
    }
}

#[test]
fn expired_cancelled_and_unknown_links_never_accept_signatures() {
    let s = session("cborHex", &[0]);
    let token = token(&s, 0);
    assert!(matches!(s.view("unknown"), Err(WebError::Missing)));
    s.0.lock().unwrap().deadline = Instant::now();
    assert!(matches!(s.view(&token), Err(WebError::Gone)));
    assert!(
        s.accept(&token, fixture()["signedA"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(s.status()["phase"], "expired");
    let s = session("cborHex", &[0]);
    let token = super::tests::token(&s, 0);
    s.cancel(&token).unwrap();
    assert!(
        s.accept(&token, fixture()["signedA"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(s.status()["phase"], "cancelled");
}

#[test]
fn configuration_rejects_duplicate_keys_already_signed_keys_and_remote_http() {
    let f = fixture();
    let request = || PreparedSigningRequest {
        cbor_hex: f["cborHex"].as_str().unwrap().into(),
        target: SigningTarget::L1,
        network: SigningNetwork::Preview,
        expected_signers: vec![f["signerHashes"][0].as_str().unwrap().parse().unwrap()],
    };
    assert!(SigningSession::new(request(), "http://example.com", Duration::from_secs(60)).is_err());
    assert!(
        SigningSession::new(
            request(),
            "https://example.com/path",
            Duration::from_secs(60)
        )
        .is_err()
    );
    let mut duplicate = request();
    duplicate
        .expected_signers
        .push(duplicate.expected_signers[0]);
    assert!(
        SigningSession::new(duplicate, "https://example.com", Duration::from_secs(60)).is_err()
    );
    let mut signed = request();
    signed.cbor_hex = f["signedA"].as_str().unwrap().into();
    assert!(SigningSession::new(signed, "https://example.com", Duration::from_secs(60)).is_err());
}
