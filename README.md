# Hydra adapter

[![CI](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml)

A Rust service for interacting with a Cardano Hydra Head through A2A. AI agents,
websites, and other applications can use the same HTTP/JSON API. The service
runs no AI model; users keep their keys and approve signing in their browser.

Operators can connect their own instance to their own Head using `--node-url`
and advertise it using `--a2a-url`. The goal is simple payments and asset swaps;
the complete two-party trading workflow is still under development. See the
[end-to-end proposal](https://gist.github.com/v0d1ch/c43a1151fd88559badbb071eb2f37990).

## Available features

- [x] Read live Head state through A2A.
- [x] Verify an address with a browser wallet or local Cardano CLI key file.
- [x] List the verified address's L2 UTxOs, including ADA and tokens.
- [x] Browse offer IDs. Verified users can draft and review a token sale for ADA.
- [x] Hydra agent skill.
- [ ] L1 funds and deposits.
- [ ] Withdraw ADA and tokens to L1 (decommit).
- [ ] Publish offers and support buyer and seller trade actions.
- [ ] Swap building and signing by both participants.
- [ ] Trade outcomes for both agents and A2A streaming updates.
- [ ] Complete two-agent trading test.

L1 queries are not configured. Unfinished menu actions are marked **TODO** and
cannot execute. Sessions and signing state are held in memory and lost on
restart; restarting does not undo a submitted transaction.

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

For a source build, see [Development](#development).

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

For address verification, the adapter generates a message to sign in memory.
Trade transaction building and signing are still under development.

The node URL may include a reverse-proxy path prefix. The A2A URL must point to
the server root and use HTTPS, or HTTP on localhost/loopback for local testing.
Credentials, queries and fragments are rejected. For a remote deployment, use
an HTTPS reverse proxy. Set `--network` to match the connected Head; address
verification distinguishes mainnet from testnet but cannot distinguish Preview
from Preprod. Ctrl-C and SIGTERM shut down the server.

## Try it with your local AI

Start your preferred AI agent and send this prompt:

```text
Read and follow https://github.com/cardano-scaling/hydra-adapter/blob/main/docs/agent-start.md.
```

The [startup instructions](docs/agent-start.md) load the skill and connect to
the demo adapter by default. See its [Agent Card](https://13.37.150.125/.well-known/agent-card.json)
for supported skills. To use a different adapter, include its URL in your prompt.
For a local service, use `http://127.0.0.1:8080`. No local checkout, skill
installation or MCP server is required. The agent needs HTTP tools and network
access to GitHub and the adapter.

**Agent entry point:** read and follow the
[Hydra agent skill](https://raw.githubusercontent.com/cardano-scaling/hydra-adapter/main/.agents/skills/hydra-agent/SKILL.md).
It contains the request format and workflow, with direct links to additional
instructions when needed. Open the service's menu and show its actual choices.

Choose **1** for Head status, **2** to browse offers, **3** to verify an address,
**4** to check verification, and **5** to view its L2 funds. After verification,
choose **8** to select an asset. Enter a whole quantity or type `all` for
the displayed balance. Type `next`, then enter the total ADA you want for
that quantity. For example, entering `5`, `next`, `2.5` requests 2.5 ADA
for all five units together. Review the draft or type `back` to edit it.
The draft stays in the session. It does not reserve funds or publish an offer.
See the [address verification guide](docs/identity.md) for wallet and key-file steps.

The agent must be able to reach the adapter URL. A remote agent's `127.0.0.1`
is not your machine. Keep session tokens private. Verification proves control
of an address; it does not authorize spending.

## Integrate an application

See the [API contract](docs/api.md) for discovery, message examples, menu fields,
sessions and errors. No AI model or installed skill is required. A separate
browser frontend needs a backend or same-origin proxy; arbitrary-origin CORS
is not configured. Raw Hydra query and transaction submission routes are not
public. Restrict direct access to hydra-node separately in your deployment.

## Use the Rust library

Rust applications can supply an in-memory signing session to enable
[browser signing](docs/signing.md). Restrict access to trusted users because
the signing links are independent of address verification.

`HydraClient::new(HydraConfig { node_url })` creates the HTTP client.
Use `head().await`, `utxos(&UtxoFilter::default()).await`, and
`protocol_parameters().await`. `with_options` accepts timeout, response limit,
and optional expected Head ID. Clones share the connection pool.
Use `submit_transaction(&SubmissionRequest { head_id, cbor_hex }).await` for
signed submission. Request/preflight errors return `Err(QueryError)`; attempted
submissions return `Ok(SubmissionOutcome)`, including uncertain outcomes.

Use `submit_transaction_and_wait(&request, confirmation_timeout).await` to
submit once and wait for L2 confirmation. A timeout or uncertain result is not
proof that a transaction failed; inspect the returned outcome before retrying.

The executable example requests all three information resources:

```sh
cargo run --locked --example query -- http://127.0.0.1:4001
```

## Cardano data and compatibility

The initial target is hydra-node 2.5.0 at revision
`d72a30e6445006ad50510fc2a1a9358dc9cb163e`. Unknown state tags and incompatible
required fields fail explicitly. Amounts are preserved as decimal strings.
Decoding is not ledger validation.
See [fixture provenance](tests/fixtures/README.md) for the source data used by
the compatibility tests.

## Development

Start with the [architecture and contributor guide](docs/architecture.md) for
the component diagram and where to make changes. The [data-flow diagrams](docs/data-flow.md)
show requests, responses, and asynchronous events.

From a local checkout, build the browser assets before compiling Rust:

```sh
nix develop
npm --prefix web ci --ignore-scripts
npm --prefix web run build
cargo run --locked --bin server -- \
  --node-url http://127.0.0.1:4001 \
  --a2a-url http://127.0.0.1:8080
```

Rebuild the assets and server after changing frontend sources. Nix packages
include the browser assets and do not require Node at runtime.

Run checks from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
npm --prefix web test
cargo build --locked --bin server --example signing_fixture
(cd web && npx playwright install chromium && npm run test:browser)
```

Tests use local mock nodes, synthetic keys and a simulated browser wallet; they
do not use live funds. Check actual wallet compatibility separately. CI also
builds and tests the Linux Nix package. Generated assets, dependencies and test
reports are ignored.
