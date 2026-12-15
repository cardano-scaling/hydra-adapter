//! Shared signing state and execution of the effects allowed by its transitions.
use super::{
    PreparedSigningRequest, SigningTarget,
    model::{Outcome, Phase, Session, Signer, SigningError},
    response::{self, SigningRequest, SigningStatus},
    web,
};
use crate::{HydraClient, SubmissionRequest, config::ServiceEndpoint};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};

/// One prepared transaction. Clones share its state and tracked submission job.
#[derive(Clone)]
pub struct SigningSession {
    pub(super) state: Arc<Mutex<Session>>,
    pub(super) endpoint: Arc<ServiceEndpoint>,
    expires_at: u64,
    jobs: Arc<AsyncMutex<SubmissionJob>>,
}

#[derive(Default)]
struct SubmissionJob {
    closing: bool,
    task: Option<JoinHandle<()>>,
    drained: Option<ShutdownOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownOutcome {
    Drained,
    Interrupted,
}

impl SigningSession {
    pub fn new(
        request: PreparedSigningRequest,
        base_url: &str,
        ttl: Duration,
    ) -> Result<Self, String> {
        let endpoint = ServiceEndpoint::parse(base_url)?;
        if ttl.is_zero() || ttl > Duration::from_secs(86400) {
            return Err("signing lifetime must be between 1 second and 24 hours".into());
        }
        let mut expected_signers = request.expected_signers;
        expected_signers.sort_unstable();
        let signers = expected_signers
            .into_iter()
            .map(|key_hash| Signer {
                key_hash,
                token: uuid::Uuid::new_v4().simple().to_string(),
            })
            .collect();
        Ok(Self {
            state: Arc::new(Mutex::new(Session::new(
                &request.cbor_hex,
                request.target,
                request.network,
                signers,
                Instant::now() + ttl,
            )?)),
            endpoint: Arc::new(endpoint),
            expires_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "invalid system time")?
                .as_secs()
                + ttl.as_secs(),
            jobs: Arc::default(),
        })
    }

    /// Compatibility response facade; application code can use the typed view.
    pub fn status(&self) -> Value {
        serde_json::to_value(self.status_view()).expect("serializable signing status")
    }

    pub(crate) fn status_view(&self) -> SigningStatus {
        let mut session = self.state.lock().expect("signing session lock");
        session.expire(Instant::now());
        response::status(&session, &self.endpoint, self.expires_at)
    }

    pub(crate) fn router(&self, client: HydraClient) -> axum::Router {
        web::router(self.clone(), client)
    }

    pub(super) fn view(&self, token: &str) -> Result<SigningRequest, SigningError> {
        let mut session = self.state.lock().expect("signing session lock");
        let signer = session.pending_signer(token, Instant::now())?;
        response::request(&session, signer, self.expires_at)
    }

    pub(super) fn cancel(&self, token: &str) -> Result<SigningStatus, SigningError> {
        let mut session = self.state.lock().expect("signing session lock");
        session.cancel(token, Instant::now())?;
        Ok(response::status(&session, &self.endpoint, self.expires_at))
    }

    pub(super) fn accept(
        &self,
        token: &str,
        cbor: &str,
    ) -> Result<Option<(String, SigningTarget)>, SigningError> {
        self.state
            .lock()
            .expect("signing session lock")
            .accept(token, cbor, Instant::now())
    }

    pub(super) async fn accept_and_submit(
        &self,
        token: &str,
        cbor: &str,
        client: HydraClient,
    ) -> Result<(), SigningError> {
        let mut job = self.jobs.lock().await;
        if job.closing {
            return Err(SigningError::Gone);
        }
        if let Some((cbor, target)) = self.accept(token, cbor)? {
            // No await separates the transition from job registration. Cancellation of
            // the browser request cannot leave an accepted submission untracked.
            let session = self.clone();
            job.task = Some(tokio::spawn(async move {
                session.submit(client, cbor, target).await;
            }));
        }
        Ok(())
    }

    async fn submit(&self, client: HydraClient, cbor: String, target: SigningTarget) {
        let outcome = match target {
            SigningTarget::L2 { head_id } => match client
                .submit_transaction_and_wait(
                    &SubmissionRequest {
                        head_id,
                        cbor_hex: cbor,
                    },
                    Duration::from_secs(30),
                )
                .await
            {
                Ok(outcome) => Outcome::L2(outcome),
                Err(error) => Outcome::NotSubmitted {
                    reason: error.code().into(),
                },
            },
            SigningTarget::L1 => Outcome::L1(client.submit_signed_l1(&cbor).await),
        };
        self.state
            .lock()
            .expect("signing session lock")
            .finish(outcome);
    }

    /// Close registration and wait for the submission independently of HTTP clients.
    /// An interrupted task has uncertain delivery and must never be retried blindly.
    pub async fn shutdown(&self, timeout: Duration) -> ShutdownOutcome {
        // This lock only serializes job registration/draining. The signing-state
        // mutex is never held while waiting for network work.
        let mut job = self.jobs.lock().await;
        job.closing = true;
        if let Some(outcome) = job.drained {
            return outcome;
        }
        let outcome = if let Some(task) = job.task.as_mut() {
            match tokio::time::timeout(timeout, &mut *task).await {
                Ok(Ok(())) => ShutdownOutcome::Drained,
                result => {
                    if result.is_err() {
                        task.abort();
                        let _ = (&mut *task).await;
                    }
                    let mut session = self.state.lock().expect("signing session lock");
                    if session.phase == Phase::Submitting {
                        session.finish(Outcome::Interrupted);
                        ShutdownOutcome::Interrupted
                    } else {
                        ShutdownOutcome::Drained
                    }
                }
            }
        } else {
            ShutdownOutcome::Drained
        };
        job.task = None;
        job.drained = Some(outcome);
        outcome
    }
}
