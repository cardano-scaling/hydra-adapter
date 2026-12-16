use crate::{
    HeadId, HeadInformation, HydraConfig, QueryError,
    cardano::{Cardano, SubmissionTransaction},
    ledger::Ledger,
    submission::{
        L1SubmissionOutcome,
        reconciliation::{SubmissionEvidence, SubmissionProgress},
    },
};
use serde_json::Value;
use std::time::Duration;
use url::Url;

#[derive(Clone, Debug)]
pub struct HttpOptions {
    pub timeout: Duration,
    pub expected_head_id: Option<HeadId>,
    pub max_response_bytes: usize,
}
impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            expected_head_id: None,
            max_response_bytes: 32 * 1024 * 1024,
        }
    }
}

/// Queries and submission to one Hydra node. Clones share the HTTP pool.
pub struct LedgerClient<L: Ledger> {
    base_url: Url,
    http: reqwest::Client,
    options: HttpOptions,
    ledger: std::marker::PhantomData<fn() -> L>,
}
pub type HydraClient = LedgerClient<Cardano>;

impl<L: Ledger> Clone for LedgerClient<L> {
    fn clone(&self) -> Self {
        Self {
            base_url: self.base_url.clone(),
            http: self.http.clone(),
            options: self.options.clone(),
            ledger: std::marker::PhantomData,
        }
    }
}

impl<L: Ledger> LedgerClient<L> {
    pub fn new(config: HydraConfig) -> Result<Self, QueryError> {
        Self::with_options(config, HttpOptions::default())
    }

    pub fn with_options(config: HydraConfig, options: HttpOptions) -> Result<Self, QueryError> {
        let mut url = Url::parse(&config.node_url).map_err(|_| {
            QueryError::Configuration("node URL must be an absolute HTTP(S) URL".into())
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(QueryError::Configuration(
                "node URL must use HTTP(S), with no credentials, query or fragment".into(),
            ));
        }
        if options.timeout.is_zero() || options.max_response_bytes == 0 {
            return Err(QueryError::Configuration(
                "timeout and response byte limit must be positive".into(),
            ));
        }
        // Treat a supplied path as a reverse-proxy prefix, with or without '/'.
        if !url.path().ends_with('/') {
            url.set_path(&format!("{}/", url.path()));
        }
        let http = reqwest::Client::builder()
            .timeout(options.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| QueryError::Configuration("could not initialize HTTP client".into()))?;
        Ok(Self {
            base_url: url,
            http,
            options,
            ledger: std::marker::PhantomData,
        })
    }

    async fn response_json(&self, mut response: reqwest::Response) -> Result<Value, QueryError> {
        if response
            .content_length()
            .is_some_and(|n| n > self.options.max_response_bytes as u64)
        {
            return Err(QueryError::ResponseTooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if chunk.len() > self.options.max_response_bytes.saturating_sub(body.len()) {
                return Err(QueryError::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|e| QueryError::InvalidResponse(e.to_string()))
    }

    async fn get(&self, path: &str) -> Result<Value, QueryError> {
        let url = self
            .base_url
            .join(path)
            .map_err(|_| QueryError::Configuration("invalid endpoint path".into()))?;
        let response = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(transport_error)?;
        if !response.status().is_success() {
            return Err(
                if path == "snapshot/utxo" && response.status().as_u16() == 404 {
                    QueryError::SnapshotUnavailable
                } else {
                    QueryError::UpstreamStatus(response.status().as_u16())
                },
            );
        }
        self.response_json(response).await
    }

    pub async fn head(&self) -> Result<HeadInformation, QueryError> {
        let head = HeadInformation::decode(self.get("head").await?)?;
        if let Some(expected) = self.options.expected_head_id
            && head.head_id != Some(expected)
        {
            return Err(QueryError::HeadMismatch {
                expected: expected.to_string(),
                actual: head.head_id.map(|id| id.to_string()),
            });
        }
        Ok(head)
    }

    async fn check_expected_head(&self) -> Result<(), QueryError> {
        if self.options.expected_head_id.is_some() {
            self.head().await?;
        }
        Ok(())
    }

    /// An expected-Head preflight is a separate observation, not an atomic binding.
    pub async fn utxos(&self, filter: &L::UtxoFilter) -> Result<L::UtxoInformation, QueryError> {
        self.check_expected_head().await?;
        let snapshot = L::decode_utxo(self.get("snapshot/utxo").await?)?;
        L::utxo_information(snapshot, filter)
    }

    pub async fn protocol_parameters(&self) -> Result<L::ProtocolParameters, QueryError> {
        self.check_expected_head().await?;
        L::protocol_parameters(self.get("protocol-parameters").await?)
    }
    /// Submit once after a non-atomic Head preflight. Unknown outcomes must not be
    /// interpreted as rejection or automatically retried.
    pub async fn submit(
        &self,
        head_id: HeadId,
        transaction: &L::Transaction,
    ) -> Result<crate::SubmissionOutcome<L::TransactionId>, QueryError> {
        let tx_id = self.submission_preflight(head_id, transaction).await?;
        self.post_transaction(head_id, transaction, tx_id).await
    }

    async fn post_transaction(
        &self,
        head_id: HeadId,
        transaction: &L::Transaction,
        tx_id: L::TransactionId,
    ) -> Result<crate::SubmissionOutcome<L::TransactionId>, QueryError> {
        use crate::{SubmissionOutcome, SubmissionUncertainty};

        let url = self
            .base_url
            .join("transaction")
            .map_err(|_| QueryError::Configuration("invalid endpoint path".into()))?;
        let response = self
            .http
            .post(url)
            .header("Accept", "application/json")
            .json(&L::transaction_payload(transaction))
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                return Ok(SubmissionOutcome::Unknown {
                    head_id,
                    tx_id,
                    reason: if error.is_timeout() {
                        SubmissionUncertainty::Timeout
                    } else {
                        SubmissionUncertainty::Transport
                    },
                    upstream_status: None,
                });
            }
        };
        let status = response.status().as_u16();
        match self.response_json(response).await {
            Ok(json) => Ok(SubmissionOutcome::decode(status, json, head_id, tx_id)),
            Err(error) => Ok(SubmissionOutcome::Unknown {
                head_id,
                tx_id,
                upstream_status: Some(status),
                reason: match error {
                    QueryError::Timeout => SubmissionUncertainty::Timeout,
                    QueryError::Unavailable => SubmissionUncertainty::Transport,
                    QueryError::ResponseTooLarge => SubmissionUncertainty::ResponseTooLarge,
                    _ => SubmissionUncertainty::InvalidResponse,
                },
            }),
        }
    }

    async fn submission_preflight(
        &self,
        head_id: HeadId,
        transaction: &L::Transaction,
    ) -> Result<L::TransactionId, QueryError> {
        let tx_id = L::transaction_id(transaction);
        let head = self.head().await?;
        if head.head_id != Some(head_id) {
            return Err(QueryError::HeadMismatch {
                expected: head_id.to_string(),
                actual: head.head_id.map(|id| id.to_string()),
            });
        }

        if head.state != crate::HeadStateKind::Open {
            return Err(QueryError::HeadNotOpen(format!("{:?}", head.state)));
        }

        Ok(tx_id)
    }

    /// Submit once and observe confirmation after establishing a ready WebSocket.
    /// Pending `wait_timed_out` refers to the observer deadline for this method.
    /// If observation stops first, the in-flight HTTP request retains its own timeout.
    pub async fn submit_and_wait(
        &self,
        head_id: HeadId,
        transaction: &L::Transaction,
        confirmation_timeout: Duration,
    ) -> Result<crate::SubmissionOutcome<L::TransactionId>, QueryError> {
        use crate::confirmation::ConfirmationObserver;
        use tokio::time::Instant;

        if confirmation_timeout.is_zero() {
            return Err(QueryError::Configuration(
                "confirmation timeout must be positive".into(),
            ));
        }

        let tx_id = self.submission_preflight(head_id, transaction).await?;
        let mut observer = ConfirmationObserver::<L::TransactionId>::connect_ready(
            &self.base_url,
            head_id,
            self.options.timeout,
            self.options.max_response_bytes,
        )
        .await?;
        let deadline = Instant::now()
            .checked_add(confirmation_timeout)
            .ok_or_else(|| QueryError::Configuration("confirmation timeout is too large".into()))?;
        let submission = self.post_transaction(head_id, transaction, tx_id.clone());

        tokio::pin!(submission);

        let mut progress = SubmissionProgress::new(head_id, tx_id.clone());
        loop {
            let evidence = tokio::select! {
                result = &mut submission, if progress.awaiting_http() => {
                    SubmissionEvidence::Http(result?)
                }
                update = observer.next_update(head_id, &tx_id, deadline), if progress.observing() => {
                    match update {
                        Ok(update) => SubmissionEvidence::Observed(update),
                        Err(error) => SubmissionEvidence::ObservationEnded {
                            timed_out: matches!(error, QueryError::Timeout),
                        },
                    }
                }
            };
            if let Some(outcome) = progress.apply(evidence) {
                return Ok(outcome);
            }
        }
    }
}

impl LedgerClient<Cardano> {
    /// Cardano compatibility entry point. Decoding precedes any network request.
    pub async fn submit_transaction(
        &self,
        request: &crate::SubmissionRequest,
    ) -> Result<crate::SubmissionOutcome, QueryError> {
        let transaction = SubmissionTransaction::from_hex(&request.cbor_hex)?;
        self.submit(request.head_id, &transaction).await
    }

    pub async fn submit_transaction_and_wait(
        &self,
        request: &crate::SubmissionRequest,
        confirmation_timeout: Duration,
    ) -> Result<crate::SubmissionOutcome, QueryError> {
        if confirmation_timeout.is_zero() {
            return Err(QueryError::Configuration(
                "confirmation timeout must be positive".into(),
            ));
        }
        let transaction = SubmissionTransaction::from_hex(&request.cbor_hex)?;
        self.submit_and_wait(request.head_id, &transaction, confirmation_timeout)
            .await
    }
    /// Only the bound signing workflow calls this. A transport failure may follow delivery.
    pub(crate) async fn submit_signed_l1(&self, cbor: &str) -> L1SubmissionOutcome {
        if let Err(error) = self.check_expected_head().await {
            return L1SubmissionOutcome::NotSubmitted {
                reason: error.code().into(),
            };
        }
        let url = self
            .base_url
            .join(crate::cardano::submission::L1_SUBMISSION_PATH)
            .expect("fixed endpoint");
        let response = self
            .http
            .post(url)
            .header("Accept", "application/json")
            .json(&crate::cardano::submission::envelope(cbor))
            .send()
            .await;
        match response {
            Err(_) => L1SubmissionOutcome::Unknown {
                reason: "deliveryUncertain".into(),
                upstream_status: None,
            },
            Ok(response) => {
                let status = response.status().as_u16();
                match self.response_json(response).await {
                    Ok(body) if status == 200 && body["tag"] == "TransactionSubmitted" => {
                        L1SubmissionOutcome::SubmittedToL1
                    }
                    Ok(body) if status == 400 && body["tag"] == "FailedToPostTx" => {
                        L1SubmissionOutcome::Rejected {
                            reason: "L1ValidationFailed".into(),
                        }
                    }
                    _ => L1SubmissionOutcome::Unknown {
                        reason: "unexpectedResponse".into(),
                        upstream_status: Some(status),
                    },
                }
            }
        }
    }
}

fn transport_error(error: reqwest::Error) -> QueryError {
    if error.is_timeout() {
        QueryError::Timeout
    } else {
        QueryError::Unavailable
    }
}
