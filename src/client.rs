use crate::{
    HeadId, HeadInformation, HydraConfig, ProtocolParameters, QueryError, SubmissionOutcome,
    UtxoFilter, UtxoInformation, confirmation::TransactionUpdate,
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
#[derive(Clone)]
pub struct HydraClient {
    base_url: Url,
    http: reqwest::Client,
    options: HttpOptions,
}
impl HydraClient {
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
    pub async fn utxos(&self, filter: &UtxoFilter) -> Result<UtxoInformation, QueryError> {
        self.check_expected_head().await?;
        UtxoInformation::decode(self.get("snapshot/utxo").await?, filter)
    }

    pub async fn protocol_parameters(&self) -> Result<ProtocolParameters, QueryError> {
        self.check_expected_head().await?;
        ProtocolParameters::decode(self.get("protocol-parameters").await?)
    }
    /// Submit once after a non-atomic Head preflight. Unknown outcomes must not be
    /// interpreted as rejection or automatically retried.
    pub async fn submit_transaction(
        &self,
        request: &crate::SubmissionRequest,
    ) -> Result<crate::SubmissionOutcome, QueryError> {
        let tx_id = self.submission_preflight(request).await?;
        self.post_transaction(request, tx_id).await
    }

    async fn post_transaction(
        &self,
        request: &crate::SubmissionRequest,
        tx_id: crate::TxId,
    ) -> Result<crate::SubmissionOutcome, QueryError> {
        use crate::{SubmissionOutcome, SubmissionUncertainty};

        let url = self
            .base_url
            .join("transaction")
            .map_err(|_| QueryError::Configuration("invalid endpoint path".into()))?;
        let response = self.http.post(url).header("Accept", "application/json")
            .json(&serde_json::json!({"type":"Tx ConwayEra", "description":"", "cborHex":request.cbor_hex}))
            .send().await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                return Ok(SubmissionOutcome::Unknown {
                    head_id: request.head_id,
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
            Ok(json) => Ok(SubmissionOutcome::decode(
                status,
                json,
                request.head_id,
                tx_id,
            )),
            Err(error) => Ok(SubmissionOutcome::Unknown {
                head_id: request.head_id,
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
        request: &crate::SubmissionRequest,
    ) -> Result<crate::TxId, QueryError> {
        let tx_id = request.transaction_id()?;
        let head = self.head().await?;
        if head.head_id != Some(request.head_id) {
            return Err(QueryError::HeadMismatch {
                expected: request.head_id.to_string(),
                actual: head.head_id.map(|id| id.to_string()),
            });
        }

        if head.state != crate::HeadStateKind::Open {
            return Err(QueryError::HeadNotOpen(format!("{:?}", head.state)));
        }

        Ok(tx_id)
    }

    /// Only the bound signing workflow calls this. A transport failure may follow delivery.
    pub(crate) async fn submit_signed_l1(&self, cbor: &str) -> Value {
        if let Err(error) = self.check_expected_head().await {
            return serde_json::json!({"status":"notSubmitted", "reason":error.code()});
        }
        let url = self
            .base_url
            .join("cardano-transaction")
            .expect("fixed endpoint");
        let response = self
            .http
            .post(url)
            .header("Accept", "application/json")
            .json(&serde_json::json!({"type":"Tx ConwayEra", "description":"", "cborHex":cbor}))
            .send()
            .await;
        match response {
            Err(_) => serde_json::json!({"status":"unknown", "reason":"deliveryUncertain"}),
            Ok(response) => {
                let status = response.status().as_u16();
                match self.response_json(response).await {
                    Ok(body) if status == 200 && body["tag"] == "TransactionSubmitted" => {
                        serde_json::json!({"status":"submittedToL1"})
                    }
                    Ok(body) if status == 400 && body["tag"] == "FailedToPostTx" => {
                        serde_json::json!({"status":"rejected", "reason":"L1ValidationFailed"})
                    }
                    _ => {
                        serde_json::json!({"status":"unknown", "reason":"unexpectedResponse", "upstreamStatus":status})
                    }
                }
            }
        }
    }

    /// Submit once and observe confirmation after establishing a ready WebSocket.
    /// Pending `wait_timed_out` refers to the observer deadline for this method.
    /// If observation stops first, the in-flight HTTP request retains its own timeout.
    pub async fn submit_transaction_and_wait(
        &self,
        request: &crate::SubmissionRequest,
        confirmation_timeout: Duration,
    ) -> Result<crate::SubmissionOutcome, QueryError> {
        use crate::confirmation::ConfirmationObserver;
        use tokio::time::Instant;

        if confirmation_timeout.is_zero() {
            return Err(QueryError::Configuration(
                "confirmation timeout must be positive".into(),
            ));
        }

        let tx_id = self.submission_preflight(request).await?;
        let mut observer = ConfirmationObserver::connect_ready(
            &self.base_url,
            request.head_id,
            self.options.timeout,
            self.options.max_response_bytes,
        )
        .await?;
        let deadline = Instant::now()
            .checked_add(confirmation_timeout)
            .ok_or_else(|| QueryError::Configuration("confirmation timeout is too large".into()))?;
        let submission = self.post_transaction(request, tx_id);

        tokio::pin!(submission);

        let mut accepted = false;
        let mut http_outcome: Option<crate::SubmissionOutcome> = None;
        let mut observer_error: Option<QueryError> = None;

        loop {
            if let Some(error) = observer_error.as_ref()
                && let Some(outcome) = http_outcome.take()
            {
                if accepted {
                    return Ok(SubmissionOutcome::Pending {
                        head_id: request.head_id,
                        tx_id,
                        wait_timed_out: matches!(error, QueryError::Timeout),
                    });
                }
                // Preserve the HTTP uncertainty reason and status when neither source
                // provides acceptance or a definitive outcome.
                return Ok(outcome);
            }

            tokio::select! {
                result = &mut submission, if http_outcome.is_none() => {
                       match result {
                           Ok(outcome) => {
                              match outcome {
                                 SubmissionOutcome::Confirmed {..} => {
                                    return Ok(outcome);
                                 }
                                 SubmissionOutcome::Pending {..} => {
                                    http_outcome = Some(outcome);
                                    accepted = true;
                                 }
                                 SubmissionOutcome::Invalid {..} => {
                                    return Ok(outcome);
                                 }
                                 SubmissionOutcome::Rejected {..} => {
                                    return Ok(outcome);
                                 }
                                 SubmissionOutcome::Unknown {..} => {
                                    http_outcome = Some(outcome);
                                 }
                              }
                           }
                           Err(error) => return Err(error),
                       }
                }

                update = observer.next_update(request.head_id, tx_id, deadline), if observer_error.is_none() => {

                   match update {
                      Ok(tx_update) => {
                        match tx_update {
                           TransactionUpdate::Accepted => {
                              accepted = true;
                           }
                           TransactionUpdate::Confirmed { snapshot_number } =>
                              return Ok(crate::SubmissionOutcome::Confirmed { head_id: request.head_id, tx_id, snapshot_number: snapshot_number.to_string() }),
                           TransactionUpdate::Invalid { reason } =>
                             return Ok(crate::SubmissionOutcome::Invalid { head_id: request.head_id, tx_id, validation_error: reason }),
                        }
                      },
                      Err(err) => {
                        observer_error = Some(err);
                    }
                   }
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
