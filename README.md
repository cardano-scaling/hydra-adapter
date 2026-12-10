# Hydra adapter

[![CI](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml)

A Rust service connecting AI agents to Cardano Hydra. This repository owns the
agent communication interface as well as access to Hydra data, transaction
submission, and reporting transaction outcomes to agents.

The current implementation queries hydra-node on demand and exposes an HTTP API
for Head state, UTxOs, protocol parameters, and signed transaction submission.
A reusable Rust client powers the server and supports bounded confirmation
waiting through a WebSocket connection to hydra-node. The current HTTP submission
route returns hydra-node's submission result without invoking that additional
observer. A2A requests and streamed task updates are not implemented yet.

The first target is a simple token swap between two user-controlled AI agents
using one shared service and the same existing Hydra Head. The service runs no
AI model: users' instructions determine whether their agents act as buyers or
sellers. Users retain their wallet keys and approve transaction signatures.
See the [end-to-end proposal](https://gist.github.com/v0d1ch/c43a1151fd88559badbb071eb2f37990).

## Agent communication and workflow

The planned interface uses A2A over HTTP, with Server-Sent Events (SSE) for task
updates. User agents call it directly through their existing HTTP tools, guided
by a Hydra agent skill kept in this repository. No separate client program is
required. A2A carries requests and updates; the service implements the trading
rules and keeps the Hydra connection internal.

The intended workflow is:

1. Sellers deposit tokens and any required ADA; buyers deposit ADA into the same
   Head. The service supplies deposit transaction CBOR for users to sign, submits
   the signed deposit to Cardano L1, and waits until the funds are spendable in
   the Head. Users with sufficient Head funds can skip another deposit.
2. The seller publishes an offer. The buyer browses offers and instructs their
   agent which token to buy and within which quantity and spending limits.
   Deposited assets are not automatically offers for sale.
3. The agents agree on terms. The service checks available UTxOs and builds one
   exchange transaction using existing Rust Cardano transaction-building tools.
4. Both users review and sign the same transaction with their wallets, returning
   signatures or signed CBOR through their agents.
5. The service submits the fully signed transaction to Hydra L2, observes
   confirmation through its internal WebSocket, and reports the outcome to both
   agents through A2A HTTP/SSE.

For this prototype, trade and task state stays in memory and the service is
expected to remain online. Persistence, restart recovery, auctions, a dedicated
client program, and a full website are outside the initial scope. A restart loses
temporary context; it does not undo a transaction already submitted to Hydra.

## Implementation checklist

- [x] Query Head state, UTxOs, and protocol parameters.
- [x] Submit signed Hydra transactions.
- [ ] Observe transaction confirmation through HTTP.
- [ ] Expose A2A communication over HTTP with SSE progress updates.
- [ ] Manage agent access and trade tasks in memory.
- [ ] Support deposits into an existing Hydra Head.
- [ ] Let sellers publish offers and buyers agree on trades.
- [ ] Build swap transactions and coordinate wallet signing.
- [ ] Report trade outcomes to both agents.
- [ ] Provide a Hydra agent skill and test the complete two-agent workflow.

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

Use `submit_transaction_and_wait(&request, confirmation_timeout).await` to
establish a ready WebSocket observer before submitting once, then wait for a
matching confirmation or another outcome. The confirmation timeout bounds the
observation period; setup and the HTTP request have their own timeouts. This
method is available in the library but is not wired into the HTTP server yet.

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

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

CI checks formatting, strict Clippy, and tests. Tests start local HTTP and
WebSocket servers; they never require a live node. HTTP tests exercise fresh
queries, all Head states, filtering, exact values, datum/script preservation,
expected-Head preflights, errors, timeouts, and recovery.
Submission tests use local mocks for all outcomes, malformed requests, Head
checks, size limits, and uncertain delivery without retries or redirects.
Confirmation tests cover event matching, readiness, observation deadlines, and
interaction between WebSocket evidence and the HTTP submission response.

Main modules: client (upstream HTTP), information (query response mapping),
submission (transaction validation and outcomes), confirmation (WebSocket
observation), server (HTTP routes), utxo (Hydra/Pallas decoding), and types
(Cardano identifiers).
The server executable lives in src/bin.
