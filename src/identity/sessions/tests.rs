use super::*;
use crate::config::Network as SigningNetwork;
use serde_json::Value;

// Preserve wire-contract assertions while exercising typed session operations.
impl IdentitySessions {
    fn menu(
        &self,
        context: &str,
        credential: Option<&str>,
        input: Option<&str>,
    ) -> Result<Value, IdentityError> {
        self.resolve_menu(context, credential, input)
            .map(|(_, reply)| serde_json::to_value(reply).expect("serialize menu reply"))
    }

    fn challenge(&self, token: &str, address: &str) -> Result<Value, IdentityError> {
        self.prepare_challenge(token, address)
            .map(|view| serde_json::to_value(view).expect("serialize challenge"))
    }
}

use coset::{
    CborSerializable, CoseKey, CoseSign1Builder, Header, Label, RegisteredLabel,
    TaggedCborSerializable, cbor::value::Value as Cbor, iana,
};
use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};
use pallas_crypto::{hash::Hasher, key::ed25519::SecretKey};

fn setup() -> IdentitySessions {
    IdentitySessions::new(
        &ServiceEndpoint::parse("http://localhost:8080").unwrap(),
        SigningNetwork::Preview,
    )
}

fn begin(sessions: &IdentitySessions, context: &str) -> (String, String) {
    let menu = sessions.menu(context, None, Some("3")).unwrap();
    let token = menu["sessionToken"].as_str().unwrap().to_owned();
    let browser = menu["verificationUrl"]
        .as_str()
        .unwrap()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert_ne!(token, browser);
    (token, browser)
}

fn address(key: &SecretKey) -> String {
    ShelleyAddress::new(
        Network::Testnet,
        ShelleyPaymentPart::Key(Hasher::<224>::hash(key.public_key().as_ref())),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap()
}

fn key_proof(key: &SecretKey, challenge: &Value) -> OwnershipProof {
    let payload = hex::decode(challenge["payloadHex"].as_str().unwrap()).unwrap();
    OwnershipProof::KeyFile {
        public_key: hex::encode(key.public_key().as_ref()),
        signature: hex::encode(key.sign(payload).as_ref()),
    }
}

fn wallet_proof(
    key: &SecretKey,
    challenge: &Value,
    address: &[u8],
    tagged: bool,
    hashed: bool,
) -> OwnershipProof {
    let algorithm = Some(coset::Algorithm::Assigned(iana::Algorithm::EdDSA));
    let signed = CoseSign1Builder::new()
        .protected(Header {
            alg: algorithm.clone(),
            rest: vec![(Label::Text("address".into()), Cbor::Bytes(address.to_vec()))],
            ..Default::default()
        })
        .unprotected(Header {
            rest: vec![(Label::Text("hashed".into()), Cbor::Bool(hashed))],
            ..Default::default()
        })
        .payload(hex::decode(challenge["payloadHex"].as_str().unwrap()).unwrap())
        .create_signature(&[], |bytes| key.sign(bytes).as_ref().to_vec())
        .build();
    let cose_key = CoseKey {
        kty: RegisteredLabel::Assigned(iana::KeyType::OKP),
        alg: algorithm,
        params: vec![
            (Label::Int(-1), Cbor::Integer(6.into())),
            (
                Label::Int(-2),
                Cbor::Bytes(key.public_key().as_ref().to_vec()),
            ),
        ],
        ..Default::default()
    };
    OwnershipProof::Wallet {
        signature: hex::encode(if tagged {
            signed.to_tagged_vec().unwrap()
        } else {
            signed.to_vec().unwrap()
        }),
        key: hex::encode(cose_key.to_vec().unwrap()),
    }
}

#[test]
fn verification_binds_address_to_one_session_and_consumes_the_browser_link() {
    let sessions = setup();
    let key = SecretKey::from([7; 32]);
    let (token, browser) = begin(&sessions, "buyer");
    let (other, _) = begin(&sessions, "seller");
    let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
    let payload: Value =
        serde_json::from_slice(&hex::decode(challenge["payloadHex"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(payload["origin"], "http://localhost:8080");
    assert_eq!(payload["purpose"], "hydra-adapter/address-ownership/v1");
    assert_eq!(payload["participantId"], challenge["participantId"]);
    assert_eq!(payload["address"], challenge["addressHex"]);
    assert_eq!(
        uuid::Uuid::parse_str(payload["nonce"].as_str().unwrap())
            .unwrap()
            .get_version_num(),
        4
    );
    assert!(sessions.menu("seller", Some(&token), Some("4")).is_err());
    assert!(sessions.menu("buyer", Some(&browser), Some("4")).is_err());
    assert!(sessions.view(&token).is_err());
    sessions
        .verify(&browser, &key_proof(&key, &challenge))
        .unwrap();
    let status = sessions.menu("buyer", Some(&token), Some("4")).unwrap();
    assert_eq!(status["identity"]["status"], "verified");
    assert_eq!(status["identity"]["address"], address(&key));
    assert_eq!(
        status["identity"]["participantId"],
        challenge["participantId"]
    );
    assert_eq!(
        sessions.menu("seller", Some(&other), Some("4")).unwrap()["identity"]["status"],
        "pending"
    );
    assert!(matches!(
        sessions.verify(&browser, &key_proof(&key, &challenge)),
        Err(IdentityError::Gone)
    ));
    assert!(matches!(sessions.view(&browser), Err(IdentityError::Gone)));
    assert!(
        sessions
            .menu("buyer", Some(&token), Some("3"))
            .unwrap()
            .get("error")
            .is_some()
    );
}

#[test]
fn supports_tagged_and_untagged_wallet_proofs() {
    for tagged in [true, false] {
        let sessions = setup();
        let key = SecretKey::from([8; 32]);
        let (_, browser) = begin(&sessions, "wallet");
        let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
        let addr = hex::decode(challenge["addressHex"].as_str().unwrap()).unwrap();
        sessions
            .verify(
                &browser,
                &wallet_proof(&key, &challenge, &addr, tagged, false),
            )
            .unwrap();
    }
}

#[test]
fn rejects_invalid_cose_parameters_signatures_and_trailing_data() {
    let sessions = setup();
    let key = SecretKey::from([15; 32]);
    let (_, browser) = begin(&sessions, "wallet");
    let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
    let addr = hex::decode(challenge["addressHex"].as_str().unwrap()).unwrap();
    let OwnershipProof::Wallet { signature, key } =
        wallet_proof(&key, &challenge, &addr, false, false)
    else {
        panic!()
    };
    for change in 0..7 {
        let mut signed = coset::CoseSign1::from_slice(&hex::decode(&signature).unwrap()).unwrap();
        let mut cose_key = CoseKey::from_slice(&hex::decode(&key).unwrap()).unwrap();
        match change {
            0 => signed.signature[0] ^= 1,
            1 => {
                signed.protected.original_data = None;
                signed.protected.header.alg =
                    Some(coset::Algorithm::Assigned(iana::Algorithm::ES256));
            }
            2 => cose_key.alg = Some(coset::Algorithm::Assigned(iana::Algorithm::ES256)),
            3 => cose_key.kty = RegisteredLabel::Assigned(iana::KeyType::EC2),
            4 => cose_key.params[0].1 = Cbor::Integer(4.into()),
            5 => cose_key
                .params
                .push((Label::Int(-4), Cbor::Bytes(vec![0; 32]))),
            6 => cose_key.params[1].1 = Cbor::Bytes(vec![0; 31]),
            _ => unreachable!(),
        }
        let proof = OwnershipProof::Wallet {
            signature: hex::encode(signed.to_vec().unwrap()),
            key: hex::encode(cose_key.to_vec().unwrap()),
        };
        assert!(
            matches!(
                sessions.verify(&browser, &proof),
                Err(IdentityError::Invalid(_))
            ),
            "mutation {change}"
        );
    }
    for proof in [
        OwnershipProof::Wallet {
            signature: format!("{signature}00"),
            key: key.clone(),
        },
        OwnershipProof::Wallet {
            signature: signature.clone(),
            key: format!("{key}00"),
        },
        OwnershipProof::Wallet {
            signature: "00".repeat(16 * 1024),
            key: key.clone(),
        },
    ] {
        assert!(matches!(
            sessions.verify(&browser, &proof),
            Err(IdentityError::Invalid(_))
        ));
    }
    sessions
        .verify(&browser, &OwnershipProof::Wallet { signature, key })
        .unwrap();
}

#[test]
fn rejects_wrong_keys_cross_session_and_modified_wallet_proofs() {
    let sessions = setup();
    let key = SecretKey::from([9; 32]);
    let (_, a) = begin(&sessions, "a");
    let (_, b) = begin(&sessions, "b");
    let challenge = sessions.challenge(&a, &address(&key)).unwrap();
    let other = sessions.challenge(&b, &address(&key)).unwrap();
    assert_ne!(challenge["payloadHex"], other["payloadHex"]);
    let bytes = hex::decode(challenge["addressHex"].as_str().unwrap()).unwrap();
    let wrong = SecretKey::from([10; 32]);
    for proof in [
        key_proof(&wrong, &challenge),
        key_proof(&key, &other),
        wallet_proof(&key, &challenge, &[0; 29], false, false),
        wallet_proof(&key, &challenge, &bytes, false, true),
        wallet_proof(&key, &other, &bytes, false, false),
    ] {
        assert!(matches!(
            sessions.verify(&a, &proof),
            Err(IdentityError::Invalid(_))
        ));
        assert!(sessions.view(&a).is_ok());
    }
    sessions.verify(&a, &key_proof(&key, &challenge)).unwrap();
}

#[test]
fn changing_address_invalidates_the_previous_challenge() {
    let sessions = setup();
    let a = SecretKey::from([11; 32]);
    let b = SecretKey::from([12; 32]);
    let (_, browser) = begin(&sessions, "context");
    let first = sessions.challenge(&browser, &address(&a)).unwrap();
    assert_eq!(sessions.challenge(&browser, &address(&a)).unwrap(), first);
    let second = sessions.challenge(&browser, &address(&b)).unwrap();
    assert!(sessions.verify(&browser, &key_proof(&a, &first)).is_err());
    sessions.verify(&browser, &key_proof(&b, &second)).unwrap();
}

#[test]
fn expiration_and_cancellation_block_proofs_and_allow_new_requests() {
    for cancel in [true, false] {
        let sessions = setup();
        let key = SecretKey::from([13; 32]);
        let (token, browser) = begin(&sessions, "context");
        let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
        if cancel {
            sessions.cancel(&browser).unwrap();
        } else {
            let mut map = sessions.lock().unwrap();
            let Verification::Pending { expires_at, .. } =
                &mut map.get_mut(&token).unwrap().verification
            else {
                panic!()
            };
            *expires_at = Instant::now();
        }
        assert!(matches!(
            sessions.verify(&browser, &key_proof(&key, &challenge)),
            Err(IdentityError::Gone)
        ));
        let renewed = sessions.menu("context", Some(&token), Some("3")).unwrap();
        assert!(
            !renewed["verificationUrl"]
                .as_str()
                .unwrap()
                .contains(&browser)
        );
        assert!(sessions.view(&browser).is_err());
    }
}

#[test]
fn concurrent_valid_proofs_succeed_only_once() {
    let sessions = setup();
    let key = SecretKey::from([14; 32]);
    let (_, browser) = begin(&sessions, "context");
    let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
    std::thread::scope(|scope| {
        let a = scope.spawn(|| sessions.verify(&browser, &key_proof(&key, &challenge)));
        let b = scope.spawn(|| sessions.verify(&browser, &key_proof(&key, &challenge)));
        assert_ne!(a.join().unwrap().is_ok(), b.join().unwrap().is_ok());
    });
}

#[test]
fn rejects_wrong_networks_and_insecure_service_urls() {
    assert!(ServiceEndpoint::parse("http://example.com").is_err());
    assert!(ServiceEndpoint::parse("https://example.com/path").is_err());
    assert!(ServiceEndpoint::parse("https://example.com").is_ok());
    let sessions = setup();
    let (_, browser) = begin(&sessions, "context");
    let address = ShelleyAddress::new(
        Network::Mainnet,
        ShelleyPaymentPart::Key([1; 28].into()),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap();
    assert!(sessions.challenge(&browser, &address).is_err());
}

#[test]
fn bounds_memory_and_reclaims_expired_sessions() {
    let sessions = setup();
    let mut first = None;
    for _ in 0..MAX_SESSIONS {
        let menu = sessions.menu("context", None, None).unwrap();
        first.get_or_insert(menu["sessionToken"].as_str().unwrap().to_owned());
    }
    assert!(matches!(
        sessions.menu("context", None, None),
        Err(IdentityError::Capacity)
    ));
    sessions
        .lock()
        .unwrap()
        .get_mut(first.as_ref().unwrap())
        .unwrap()
        .expires_at = Instant::now();
    assert!(sessions.menu("context", first.as_deref(), None).is_err());
    assert!(sessions.menu("context", None, None).is_ok());
    assert!(sessions.menu(&"x".repeat(257), None, None).is_err());
}

fn verified_seller() -> (IdentitySessions, String) {
    let sessions = setup();
    let key = SecretKey::from([23; 32]);
    let (token, browser) = begin(&sessions, "seller");
    let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
    sessions
        .verify(&browser, &key_proof(&key, &challenge))
        .unwrap();
    (sessions, token)
}

#[test]
fn funds_and_inventory_queries_use_the_verified_session_participant() {
    let (sessions, token) = verified_seller();
    let expected = sessions.verified_participant("seller", &token).unwrap();
    for (input, decision) in [
        ("5", MenuDecision::ViewFunds),
        ("8", MenuDecision::CreateOffer),
    ] {
        let (action, guest) = sessions.resolve_menu("guest", None, Some(input)).unwrap();
        assert_eq!(action, MenuDecision::ShowMenu);
        assert!(guest.menu.error.is_some());
        assert!(
            sessions
                .verified_participant("guest", &guest.token)
                .is_err()
        );

        let (action, reply) = sessions
            .resolve_menu("seller", Some(&token), Some(input))
            .unwrap();
        assert_eq!(action, decision);
        let IdentityView::Verified(owner) = reply.identity else {
            panic!("expected a verified participant");
        };
        assert_eq!(owner, expected);
        assert_eq!(
            sessions
                .verified_participant("seller", &reply.token)
                .unwrap(),
            expected
        );
    }
}

#[test]
fn inventory_load_blocks_duplicate_requests_and_can_retry_after_failure() {
    let (sessions, token) = verified_seller();
    let create = || {
        sessions
            .resolve_menu("seller", Some(&token), Some("8"))
            .unwrap()
    };
    assert_eq!(create().0, MenuDecision::CreateOffer);
    let load = sessions.guard_inventory_load("seller", &token);
    let (decision, duplicate) = create();
    assert_eq!(decision, MenuDecision::ShowMenu);
    let loading = serde_json::to_value(duplicate).unwrap();
    assert_eq!(loading["prompt"], "Loading your assets...");
    assert_eq!(loading["options"], serde_json::json!([]));
    assert!(loading.get("error").is_none());

    assert_eq!(load.finish(None).unwrap().prompt, "Select an action:");
    assert!(matches!(
        sessions.finish_inventory_load("seller", &token, None),
        Err(IdentityError::Invalid(_))
    ));
    assert_eq!(create().0, MenuDecision::CreateOffer);
}

#[tokio::test]
async fn cancelling_a_pending_inventory_request_allows_the_same_session_to_retry() {
    use crate::{HydraClient, HydraConfig, TradeStore, application::Application};

    let (sessions, token) = verified_seller();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = HydraClient::new(HydraConfig {
        node_url: format!("http://{}", listener.local_addr().unwrap()),
    })
    .unwrap();
    let app = Application::new(
        client,
        None,
        Arc::new(Mutex::new(TradeStore::default())),
        sessions.clone(),
    );

    // Accept the connection but withhold the response so cancellation happens
    // while the request is waiting for Hydra, without relying on a sleep.
    let mut pending = Box::pin(app.menu("seller", Some(&token), Some("8")));
    let (_connection, _) = tokio::select! {
        _ = &mut pending => panic!("inventory request finished before the node replied"),
        result = tokio::time::timeout(Duration::from_secs(3), listener.accept()) => {
            result.unwrap().unwrap()
        }
    };
    let duplicate = app.menu("seller", Some(&token), Some("8")).await.unwrap();
    assert_eq!(duplicate.menu.prompt, "Loading your assets...");
    drop(pending);

    let (decision, _) = sessions
        .resolve_menu("seller", Some(&token), Some("8"))
        .unwrap();
    assert_eq!(decision, MenuDecision::CreateOffer);
}

#[test]
fn rejected_inventory_owner_does_not_leave_the_session_loading() {
    let (sessions, token) = verified_seller();
    let create = || {
        sessions
            .resolve_menu("seller", Some(&token), Some("8"))
            .unwrap()
    };
    let (_, reply) = create();
    let IdentityView::Verified(mut owner) = reply.identity else {
        panic!("expected a verified seller");
    };
    let load = sessions.guard_inventory_load("seller", &token);
    owner.participant_id = ParticipantId::new();
    let inventory = OfferInventory::new(
        owner,
        "ab".repeat(28).try_into().unwrap(),
        crate::assets::AssetBalances::default(),
    );
    assert!(matches!(
        load.finish(Some(inventory)),
        Err(IdentityError::Invalid(_))
    ));
    assert_eq!(create().0, MenuDecision::CreateOffer);
}

#[test]
fn funds_access_requires_a_verified_unexpired_session_in_the_same_context() {
    let sessions = setup();
    let key = SecretKey::from([22; 32]);
    let (token, browser) = begin(&sessions, "buyer");
    assert!(sessions.verified_participant("buyer", &token).is_err());
    let challenge = sessions.challenge(&browser, &address(&key)).unwrap();
    sessions
        .verify(&browser, &key_proof(&key, &challenge))
        .unwrap();
    assert_eq!(
        sessions
            .verified_participant("buyer", &token)
            .unwrap()
            .address
            .to_bech32()
            .unwrap(),
        address(&key)
    );
    assert!(sessions.verified_participant("seller", &token).is_err());
    assert!(sessions.verified_participant("buyer", &browser).is_err());
    sessions.lock().unwrap().get_mut(&token).unwrap().expires_at = Instant::now();
    assert!(sessions.verified_participant("buyer", &token).is_err());
}
