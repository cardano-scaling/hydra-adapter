# Hydra adapter

[![CI](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml)

A Rust service connecting AI agents to Cardano Hydra. This repository owns the
agent communication interface as well as access to Hydra data, transaction
submission, and reporting transaction outcomes to agents.

Third-party operators can run their own instance against their own existing
Hydra Head and use it as a foundation for agent-driven payments or asset swaps.
Configure `--node-url` for that Head's node and `--a2a-url` for the operator's
public adapter URL. The same agent skill works with each deployment; it has no
fixed operator, Head or service address. Each instance has its own in-memory
sessions and trade store.

Clients do not need an AI model or chat interface. A website, mobile app or
another backend can implement the documented A2A HTTP/JSON contract. For
example, a frontend can render the returned menu as buttons and send the chosen
action with its session credentials. The skill guides AI clients; it is not a
dependency of the service. A separately hosted frontend currently needs its
backend or a same-origin proxy; browser CORS access is not configured.

A complete payment-request workflow is not implemented yet. Payment rules and
authorization belong in the service, independently of the client UI. The
supported capabilities and remaining work are listed below.

The public service uses A2A 1.0 over HTTP. Agents can discover the service and
request the live state of its connected Hydra Head. The `head-state` and `menu`
operations are always enabled. The menu supports browsing offer IDs from the
in-memory trade store, verifying an address, and viewing that address’s L2 funds.
L1 queries are not configured yet. Planned menu actions are labelled TODO and
cannot be executed.
Users prove address ownership in their browser with a wallet or local CLI key
file. See [address verification](docs/identity.md) to try it.
An optional browser signing tool supports an
operator-prepared transaction; agents retrieve signing links and outcomes through
`signing-status`. See [browser signing](docs/signing.md) for setup.

Head/UTxO queries, protocol parameters, transaction submission, and WebSocket
confirmation remain available to the service through its Rust client. They are
not exposed as separate HTTP routes. Future trade actions will enforce the
participant's permissions and the current workflow step before using them.

The first target is a simple token swap between two user-controlled AI agents
using one shared service and the same existing Hydra Head. The service runs no
AI model: users' instructions determine whether their agents act as buyers or
sellers. Users retain their wallet keys and approve transaction signatures.
See the [end-to-end proposal](https://gist.github.com/v0d1ch/c43a1151fd88559badbb071eb2f37990).

## Agent communication and workflow

The interface uses A2A over HTTP; A2A streaming updates are planned. The
[Hydra agent skill](.agents/skills/hydra-agent/SKILL.md) guides agents through
discovery, numbered actions, address verification and optional prepared signing.
User agents can already read Head state and open the trade menu
through their existing HTTP tools using the instructions below. No separate
client program is required. The service will enforce trade rules and state
transitions, with the Hydra connection kept internal.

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
   signatures through the adapter’s signing page.
5. The service submits the fully signed transaction to Hydra L2, observes
   confirmation through its internal WebSocket, and reports the outcome to both
   agents through A2A HTTP/SSE.

For this prototype, trade and task state stays in memory and the service is
expected to remain online. Only reading offers through the menu is connected;
publishing and accepting offers through A2A are not implemented yet. The server
starts with an empty store, so browsing currently returns an empty list.
Persistence, restart recovery, auctions, a dedicated
client program, and a full website are outside the initial scope. A restart loses
temporary context; it does not undo a transaction already submitted to Hydra.

## Implementation checklist

Head state is public through A2A. Optional signing requests expose browser
signing and submission outcomes through the same agent interface.

- [x] Query Head state, UTxOs, and protocol parameters.
- [x] Submit signed Hydra transactions.
- [x] Read live Head state through A2A.
- [x] Restrict public access to supported A2A operations.
- [x] Report transaction confirmation through A2A.
- [ ] Stream workflow progress through A2A.
- [ ] Manage agent access and trade tasks in memory.
- [ ] Support deposits into an existing Hydra Head.
- [ ] Let sellers publish offers and buyers agree on trades.
- [ ] Build swap transactions and coordinate wallet signing.
- [ ] Report trade outcomes to both agents.
- [x] Provide a Hydra agent skill.
- [ ] Test the complete two-agent trading workflow.

## Run the server

With Nix and flakes enabled, run directly from GitHub without cloning the repo:

```sh
nix run github:cardano-scaling/hydra-adapter -- \
  --node-url http://127.0.0.1:4001 \
  --a2a-url http://127.0.0.1:8080
```

This starts a local adapter connected to a Hydra node on your machine. Set
`--node-url` to your Hydra node's address. The first run may compile the service and its
dependencies. The flake provides packages for Linux and macOS on x86-64 and ARM64.
To run from a local checkout, use `nix run . --` with the same arguments.

The Nix package supplies CA certificates for the build tests and the Linux
executable. On Linux, set `SSL_CERT_FILE` to use a custom CA bundle.

Use the Nix shell, or a compatible Rust toolchain (the pinned shell supplies
Rust 1.91.1). Start the adapter locally, pointing it at your Hydra node:

```sh
nix develop
npm --prefix web ci --ignore-scripts
npm --prefix web run build
cargo run --locked --bin server -- \
  --node-url http://127.0.0.1:4001 \
  --a2a-url http://127.0.0.1:8080
```

`--node-url` is the upstream Hydra node; `--a2a-url` is the adapter address
advertised to agents. The latter must match the address they can reach. It is
required; there is no fallback server exposing raw Hydra operations.

| Flag | Environment | Default |
| --- | --- | --- |
| --node-url | HYDRA_NODE_URL | Required |
| --a2a-url | HYDRA_A2A_URL | Required |
| --listen | HYDRA_LISTEN | 127.0.0.1:8080 |
| --network | HYDRA_NETWORK | preview (also preprod or mainnet) |
| --timeout-ms | HYDRA_TIMEOUT_MS | 10000 |
| --expected-head-id | HYDRA_EXPECTED_HEAD_ID | No identity preflight |
| --max-response-bytes | HYDRA_MAX_RESPONSE_BYTES | 33554432 |
| --signing-request | — | Disabled; trusted transaction manifest path |
| --signing-ttl-secs | — | 900 |

The node URL may include a reverse-proxy path prefix. The A2A URL must point to
the server root and use HTTPS, or HTTP on localhost/loopback for local testing.
Credentials, queries and fragments are rejected. For a remote deployment, use
an HTTPS reverse proxy. Set `--network` to match the connected Head; address
verification distinguishes mainnet from testnet but cannot distinguish Preview
from Preprod. Ctrl-C and SIGTERM shut down the server.

## Try it with your local AI

Start your preferred AI agent and send this prompt:

```text
Read https://github.com/cardano-scaling/hydra-adapter and use its Hydra agent skill with https://YOUR_ADAPTER_HOST.
```

Replace the URL with your running adapter's public URL, or
`http://127.0.0.1:8080` for a local service. No local checkout, skill installation
or MCP server is required. The agent needs HTTP tools and network access to
GitHub and the adapter.

**Agent entry point:** read and follow the
[Hydra agent skill](https://raw.githubusercontent.com/cardano-scaling/hydra-adapter/main/.agents/skills/hydra-agent/SKILL.md).
It contains the request format and workflow, with direct links to additional
instructions when needed. Open the service's menu and show its actual choices.

The skill tells the agent to preserve its private session token, forward menu
choices unchanged, and give browser verification/signing links to you. It never
requests private keys. Other agents can follow the same instructions directly.

The agent must run on a machine that can reach that URL. A remote/cloud agent's
`127.0.0.1` is not your local machine. A fresh session can use this README without
installing a separate client or connecting directly to hydra-node.

To request Head state manually:

```sh
curl --fail-with-body http://127.0.0.1:8080/.well-known/agent-card.json

curl --fail-with-body http://127.0.0.1:8080/message:send \
  -H 'Content-Type: application/a2a+json' \
  -H 'A2A-Version: 1.0' \
  --data-binary @- <<'JSON'
{
  "message": {
    "messageId": "head-query-1",
    "role": "ROLE_USER",
    "parts": [{"data": {"operation": "head-state"}}]
  }
}
JSON
```

Use a new `messageId` for each new request. Read the result from
`message.parts[0].data`, for example:

```json
{"state":"Open","headId":"794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121","readyToFanout":null}
```

To try the menu, use `{"operation":"menu"}` as the message's data part. Keep the
returned `sessionToken` private and reuse it with the response's `contextId` on
later menu requests. Ask your agent to display the choices and forward your
reply unchanged in `{"operation":"menu","input":"1","sessionToken":"..."}`.
Choose **1** to browse offers, **2** to connect an address in the browser, or
**3** to check address status. After verification, choose **4** to view your
L2 UTxOs and their ADA/token amounts. Choice 2 disappears after verification.
Unavailable actions show a reason or TODO; only available actions can run.
Input must be a string. Only an available
number is accepted, allowing surrounding whitespace; other text returns the
same choices with an error message and performs no action. Numbers select
actions, not trade IDs. See the [menu contract](docs/api.md#trade-menu).

This is a fresh observation, not permission to trade. Unknown operations and
extra command fields are rejected. Direct query, transaction submission, legacy
SSE, task, and unused SDK routes return `404`. See the [API contract](docs/api.md).

Head-state and offer browsing are public. Address verification binds one address
to a private, eight-hour agent session; it does not authorize spending. Sessions
are held in memory and lost on restart. Keep the default loopback listener for
local testing. Trade authorization and state transitions are still planned;
generic transaction submission will not be
an agent operation. Preventing direct access to hydra-node also requires deployment
network restrictions, which this adapter does not configure.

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
method remains internal. The previous raw transaction HTTP/SSE routes have been
removed; confirmation will be integrated with the future A2A trade workflow.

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
npm --prefix web ci --ignore-scripts
npm --prefix web run build
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

CI checks formatting, strict Clippy, and tests. A separate Linux job builds and
tests the Nix package in its sandbox, then checks that the packaged server starts.
Tests start local HTTP and
WebSocket servers; they never require a live node. Client tests exercise fresh
queries, all Head states, filtering, exact values, datum/script preservation,
expected-Head preflights, errors, timeouts, and recovery.
Submission tests use local mocks for all outcomes, malformed requests, Head
checks, size limits, and uncertain delivery without retries or redirects.
Confirmation tests cover event matching, readiness, observation deadlines, and
interaction between WebSocket evidence and the HTTP submission response. A2A
tests cover discovery, live queries against local mocks, rejected operations,
upstream failures, CLI validation, and blocked routes. Address verification tests
cover signed challenges, session isolation, expiry and replay prevention. See
[address verification](docs/identity.md#tests) for browser tests.

Main modules: client (upstream HTTP), information (query response mapping),
submission (transaction validation and outcomes), confirmation (WebSocket
observation), agent_api (A2A operations), identity (address proofs and sessions),
server (public route boundary), utxo
(Hydra/Pallas decoding), and types (Cardano identifiers).
The server executable lives in src/bin.
