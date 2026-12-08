# Hydra adapter

[![CI](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml)

A Rust service connecting AI agents to Cardano Hydra. This repository owns the
agent communication interface as well as access to Hydra data, transaction
submission, and reporting transaction outcomes to agents.

The current implementation queries hydra-node on demand and exposes an HTTP API
for Head state, UTxOs, protocol parameters, and signed transaction submission.
A reusable Rust client powers the server. Agent communication and waiting for
snapshot confirmation are planned; the default build currently has no background
polling or WebSocket connection.

The first use case is agents buying API access through atomic swaps. The trading
adapter builds the transaction; a separate signing component authorizes it.
See the [commerce proposal](https://gist.github.com/v0d1ch/c43a1151fd88559badbb071eb2f37990).
Transaction construction, signing and key custody, API credential issuance, and
Head administration belong to the respective trading, signing, gateway, and
operator components. This service currently reports the outcome returned during
submission; observing subsequent snapshot confirmation is the next step.

## Agent communication and workflow

The planned agent interface will receive agent requests, expose Hydra operations,
and return structured results that agents can use to continue a trade. Designing
and implementing that communication layer belongs in this repository. Its
protocol and agent framework integration have not yet been selected.

The intended commerce workflow is:

1. An agent requests Head information, UTxOs, and ledger parameters through this
   service.
2. The trading component constructs the agreed transaction, and the signing
   component authorizes and signs it.
3. This service submits the signed L2 transaction and reports its outcome to the
   agent, including snapshot confirmation when observed.
4. The gateway verifies the confirmed payment and trade conditions before granting
   API access.

Next milestones are to observe confirmation by matching the Head and transaction
ID in `SnapshotConfirmed`, then add agent communication and demonstrate the full
workflow. The current HTTP API provides the Hydra operations for that work;
the complete agent-to-agent commerce workflow is not implemented yet.

## Run the server

Use the Nix shell, or a compatible Rust toolchain (the pinned shell supplies
Rust 1.91.1). The defaults listen locally, with a ten-second upstream timeout
and a 32 MiB response limit.

```sh
nix develop
cargo run --locked --bin server -- --node-url http://127.0.0.1:4001
```

All options are available through flags or environment variables:

| Flag | Environment | Default |
| --- | --- | --- |
| --node-url | HYDRA_NODE_URL | Required |
| --listen | HYDRA_LISTEN | 127.0.0.1:8080 |
| --timeout-ms | HYDRA_TIMEOUT_MS | 10000 |
| --expected-head-id | HYDRA_EXPECTED_HEAD_ID | No identity preflight |
| --max-response-bytes | HYDRA_MAX_RESPONSE_BYTES | 33554432 |

The node URL may include a reverse-proxy path prefix. Credentials, queries and
fragments in that URL are rejected. Invalid configuration fails startup.
Ctrl-C and SIGTERM stop accepting requests and let in-flight requests finish.
Submission always checks the request's Head ID, regardless of this optional flag.

## Query from an agent or trading component

```sh
curl --fail-with-body http://127.0.0.1:8080/health
curl --fail-with-body http://127.0.0.1:8080/v1/head
curl --fail-with-body http://127.0.0.1:8080/v1/utxos
curl --fail-with-body http://127.0.0.1:8080/v1/protocol-parameters
```

The health response is `{"status":"ok"}`. An open Head response looks like:

```json
{"state":"Open","headId":"794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121","readyToFanout":null}
```

Filter UTxOs by address and/or native asset with URL-encoded query parameters:

```sh
curl --fail-with-body --get http://127.0.0.1:8080/v1/utxos \
  --data-urlencode "address=$BUYER_ADDRESS"
curl --fail-with-body --get http://127.0.0.1:8080/v1/utxos \
  --data-urlencode "asset=$POLICY_ID.$ASSET_NAME_HEX"
```

Set those variables to actual address/asset values. Both filters together mean
AND. Empty results return `{"utxos":[]}`; an unavailable snapshot is a 404 error.
See the [complete API contract](docs/api.md) for response fields, numeric encoding,
errors, Head-state variants, and expected-Head semantics.

Amounts and protocol-parameter numbers are strings so JavaScript clients do not
lose precision. Datum/script CBOR is preserved. Separate queries are separate
observations: an expected-Head preflight does not atomically bind a later UTxO
response to that Head, and querying does not reserve outputs. Consumers must
check lifecycle state and handle inputs being spent before submission. Upstream
loss returns an error, never a stale cached response.

## Submit a signed transaction

Send `POST /v1/transactions` with `Content-Type: application/json` and two fields:
`headId` (the intended 28-byte hex Head ID) and `cborHex` (a complete signed Conway
transaction encoded as hex). With those fields saved in `submission.json`:

```sh
curl --fail-with-body http://127.0.0.1:8080/v1/transactions \
  --json @submission.json
```

The adapter checks CBOR structure and that the intended Head is currently Open,
then forwards the original transaction once. It returns `confirmed`, `pending`,
`invalid`, `rejected`, or `unknown`, with the transaction ID. Pending is not
confirmation. A timeout or lost response can leave the result unknown even if
Hydra processed the transaction; do not automatically resubmit it. The Head
preflight is a separate observation, not an atomic submission guarantee.
See the [submission contract](docs/api.md#transaction-submission) for limits,
response fields, and HTTP statuses.

## Use the Rust library

`HydraClient::new(HydraConfig { node_url })` creates the HTTP client.
Use `head().await`, `utxos(&UtxoFilter::default()).await`, and
`protocol_parameters().await`. `with_options` accepts timeout, response limit,
and optional expected Head ID. Clones share the connection pool.
Use `submit_transaction(&SubmissionRequest { head_id, cbor_hex }).await` for
signed submission. Request/preflight errors return `Err(QueryError)`; attempted
submissions return `Ok(SubmissionOutcome)`, including uncertain outcomes.

The executable example requests all three information resources:

```sh
cargo run --locked --example query -- http://127.0.0.1:4001
```

## Cardano data and compatibility

The initial target is hydra-node 2.5.0 at revision
`d72a30e6445006ad50510fc2a1a9358dc9cb163e`. Unknown state tags and incompatible
required fields fail explicitly. Only required Head fields are projected; the
full protocol-parameter object is retained with lossless numeric strings.

Pallas 1.5.2 provides fixed-size hashes, address parsing, ledger values/outputs,
and datum/script CBOR codecs. Our wire adapter handles Hydra's JSON layout and
transaction_hash#index keys, including the ledger's 16-bit output-index bound.
Inline datums require inlineDatumRaw; malformed CBOR and unsupported reference
script versions are rejected. Decoding is not script execution or ledger
validation. See [fixture provenance](tests/fixtures/README.md).

## Optional legacy WebSocket interface

The previous WebSocket client is isolated behind the `websocket` feature and
renamed `WebSocketClient`. `HydraClient` now means the on-demand HTTP client.
The default information server never uses the event-derived cache. The legacy
cache still lacks replay/order/disconnection freshness guarantees; it is not
an authoritative query interface. It remains available for transport experiments
and future transaction notifications, not as a server dependency.

```sh
cargo run --locked --features websocket --example connect
```

That legacy example uses the node URL in its source. No additional lifecycle
cache development is required for the information service.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
```

CI runs both the default service and optional WebSocket checks. Tests start local
HTTP/WebSocket servers; they never require a live node. HTTP tests exercise fresh
queries, all Head states, filtering, exact values, datum/script preservation,
expected-Head preflights, errors, timeouts, and recovery.
Submission tests use local mocks for all outcomes, malformed requests, Head
checks, size limits, and uncertain delivery without retries or redirects.

Main modules: client (upstream HTTP), information (query response mapping),
submission (transaction validation and outcomes), server
(HTTP routes), utxo (Hydra/Pallas decoding), types (Cardano identifiers), and the
optional websocket/connection modules. The server executable lives in src/bin.
