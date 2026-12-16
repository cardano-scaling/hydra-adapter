use super::model::SigningError as WebError;
use super::*;
use crate::cardano::transaction::Transaction;
use serde_json::Value;
use std::time::{Duration, Instant};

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
        .state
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
    s.state.lock().unwrap().deadline = Instant::now();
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

struct DelayedSubmission {
    client: crate::HydraClient,
    started: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
    requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for DelayedSubmission {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn delayed_submission() -> DelayedSubmission {
    use axum::{Json, Router, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::{net::TcpListener, sync::Notify};

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let requests = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/cardano-transaction",
        post({
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let requests = Arc::clone(&requests);
            move || {
                let started = Arc::clone(&started);
                let release = Arc::clone(&release);
                let requests = Arc::clone(&requests);
                async move {
                    requests.fetch_add(1, Ordering::SeqCst);
                    started.notify_one();
                    release.notified().await;
                    Json(serde_json::json!({"tag": "TransactionSubmitted"}))
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = crate::HydraClient::new(crate::HydraConfig {
        node_url: format!("http://{}", listener.local_addr().unwrap()),
    })
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    DelayedSubmission {
        client,
        started,
        release,
        requests,
        server,
    }
}

#[tokio::test]
async fn shutdown_waits_for_the_tracked_submission_and_does_not_submit_twice() {
    use std::sync::atomic::Ordering;

    let upstream = delayed_submission().await;
    let session = session("cborHex", &[0]);
    let token = token(&session, 0);
    let signed = fixture()["signedA"].as_str().unwrap().to_owned();
    session
        .accept_and_submit(&token, &signed, upstream.client.clone())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), upstream.started.notified())
        .await
        .unwrap();
    assert_eq!(session.status()["phase"], "submitting");
    assert!(matches!(
        session
            .accept_and_submit(&token, &signed, upstream.client.clone())
            .await,
        Err(WebError::Gone)
    ));

    let draining = session.shutdown(Duration::from_secs(2));
    tokio::pin!(draining);
    tokio::select! {
        _ = &mut draining => panic!("shutdown finished before the pending submission"),
        _ = tokio::time::sleep(Duration::from_millis(20)) => {}
    }
    upstream.release.notify_one();
    assert_eq!(draining.await, ShutdownOutcome::Drained);
    assert_eq!(session.status()["phase"], "finished");
    assert_eq!(session.status()["outcome"]["status"], "submittedToL1");
    assert_eq!(upstream.requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.shutdown(Duration::ZERO).await,
        ShutdownOutcome::Drained
    );
}

#[tokio::test]
async fn shutdown_deadline_records_uncertain_delivery_and_closes_registration() {
    use std::sync::atomic::Ordering;

    let upstream = delayed_submission().await;
    let session = session("cborHex", &[0]);
    let token = token(&session, 0);
    let signed = fixture()["signedA"].as_str().unwrap().to_owned();
    session
        .accept_and_submit(&token, &signed, upstream.client.clone())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), upstream.started.notified())
        .await
        .unwrap();

    assert_eq!(
        session.shutdown(Duration::from_millis(10)).await,
        ShutdownOutcome::Interrupted
    );
    assert_eq!(session.status()["phase"], "finished");
    assert_eq!(session.status()["outcome"]["status"], "unknown");
    assert_eq!(
        session.status()["outcome"]["reason"],
        "submissionInterrupted"
    );
    assert_eq!(
        session.status()["outcome"]["txId"],
        Transaction::decode(fixture()["cborHex"].as_str().unwrap())
            .unwrap()
            .id()
    );
    assert!(session.status()["outcome"].get("headId").is_none());
    assert!(matches!(
        session
            .accept_and_submit(&token, &signed, upstream.client.clone())
            .await,
        Err(WebError::Gone)
    ));
    assert_eq!(upstream.requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.shutdown(Duration::ZERO).await,
        ShutdownOutcome::Interrupted
    );
}

#[tokio::test]
async fn cancelled_shutdown_wait_does_not_detach_the_submission_job() {
    let upstream = delayed_submission().await;
    let session = session("cborHex", &[0]);
    let token = token(&session, 0);
    session
        .accept_and_submit(
            &token,
            fixture()["signedA"].as_str().unwrap(),
            upstream.client.clone(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), upstream.started.notified())
        .await
        .unwrap();

    assert!(
        tokio::time::timeout(
            Duration::from_millis(10),
            session.shutdown(Duration::from_secs(2)),
        )
        .await
        .is_err()
    );
    upstream.release.notify_one();
    assert_eq!(
        session.shutdown(Duration::from_secs(2)).await,
        ShutdownOutcome::Drained
    );
    assert_eq!(session.status()["outcome"]["status"], "submittedToL1");
}

#[test]
fn expiry_is_a_deterministic_transition_and_does_not_cancel_submission() {
    use super::model::Phase;

    let session = session("cborHex", &[0]);
    let mut state = session.state.lock().unwrap();
    let deadline = state.deadline;
    state.expire(deadline - Duration::from_nanos(1));
    assert_eq!(state.phase, Phase::AwaitingSignatures);
    state.expire(deadline);
    assert_eq!(state.phase, Phase::Expired);
    state.phase = Phase::Submitting;
    state.expire(deadline + Duration::from_secs(1));
    assert_eq!(state.phase, Phase::Submitting);
}

#[test]
fn rejected_signature_preserves_previously_merged_witnesses() {
    let session = session("cborHex", &[0, 1]);
    let first = token(&session, 0);
    let second = token(&session, 1);
    session
        .accept(&first, fixture()["signedA"].as_str().unwrap())
        .unwrap();
    let before = session.state.lock().unwrap().transaction.to_hex().unwrap();

    assert!(
        session
            .accept(&second, fixture()["signedOther"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(
        session.state.lock().unwrap().transaction.to_hex().unwrap(),
        before
    );
    assert_eq!(session.status()["phase"], "awaitingSignatures");
    assert!(session.view(&second).is_ok());
}

#[test]
fn submission_outcome_finishes_only_a_submitting_session() {
    use super::model::{Outcome, Phase};

    let session = session("cborHex", &[0, 1]);
    let first = token(&session, 0);
    let second = token(&session, 1);
    let mut state = session.state.lock().unwrap();
    let now = Instant::now();
    let head_id = "ab".repeat(28).try_into().unwrap();
    state.target = SigningTarget::L2 { head_id };
    let outcome = crate::SubmissionOutcome::Confirmed {
        head_id,
        tx_id: state.transaction.id().as_str().try_into().unwrap(),
        snapshot_number: "42".into(),
    };

    state.finish(Outcome::L2(outcome.clone()));
    assert_eq!(state.phase, Phase::AwaitingSignatures);
    assert!(state.outcome.is_none());

    assert!(
        state
            .accept(&first, fixture()["signedA"].as_str().unwrap(), now)
            .unwrap()
            .is_none()
    );
    let (_, target) = state
        .accept(&second, fixture()["signedB"].as_str().unwrap(), now)
        .unwrap()
        .unwrap();
    assert!(matches!(target, SigningTarget::L2 { head_id: actual } if actual == head_id));
    assert_eq!(state.phase, Phase::Submitting);

    state.finish(Outcome::L2(outcome.clone()));
    assert_eq!(state.phase, Phase::Finished);
    state.finish(Outcome::Interrupted);
    assert_eq!(state.phase, Phase::Finished);
    match &state.outcome {
        Some(Outcome::L2(actual)) => assert_eq!(actual, &outcome),
        _ => panic!("expected the original submission outcome"),
    }
}

#[tokio::test]
async fn shutdown_before_signing_closes_submission_registration() {
    let session = session("cborHex", &[0]);
    let token = token(&session, 0);
    let client = crate::HydraClient::new(crate::HydraConfig {
        node_url: "http://127.0.0.1:1".into(),
    })
    .unwrap();

    assert_eq!(
        session.shutdown(Duration::ZERO).await,
        ShutdownOutcome::Drained
    );
    assert!(matches!(
        session
            .accept_and_submit(&token, fixture()["signedA"].as_str().unwrap(), client)
            .await,
        Err(WebError::Gone)
    ));
    assert_eq!(session.status()["phase"], "awaitingSignatures");
}
