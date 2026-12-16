# Architecture and contributor guide

This page describes the implemented architecture. The adapter is one Rust
process with an A2A interface and browser pages for address verification and
signing. It connects to one configured Hydra node and runs no AI model.

The organizing rule is: keep related decisions together, execute their effects
separately, and render responses at the boundary. A JSON field never authorizes
an action. Feature modules contain the relevant rules, services and presentation
code; there is no generic workflow engine or dependency-injection framework.

## Assembly and ownership

```mermaid
flowchart TD
    Startup["bin/server.rs: CLI and lifecycle"] --> Config["config.rs: validated endpoint and network"]
    Startup --> Client["Shared HydraClient"]
    Startup --> Trades["Shared TradeStore"]
    Startup --> Signing["Optional SigningSession"]
    Startup --> Adapter["server::Adapter: dependency owner"]
    Client --> Adapter
    Trades --> Adapter
    Signing --> Adapter
    Adapter --> Identity["Shared IdentitySessions"]
    Adapter --> Routers["A2A and browser routers"]
    Adapter --> Drain["Bounded submission shutdown"]
```

Startup creates the client, trade store and optional prepared signing session.
`server::Adapter` owns those dependencies and creates identity sessions once.
Its `router()` method clones shared handles, so recreating routers preserves
sessions. Separate adapter instances do not share identity state. Existing
`router_with_a2a` and `router_with_signing` functions remain convenience wrappers.

Clients share an HTTP connection pool. Identity, signing and trade state live in
memory behind short synchronous locks. Signing additionally tracks its task
behind an async job-management lock. Network work never holds the state mutex.

On Ctrl-C or SIGTERM, `Adapter::serve` stops admission and starts both drains:
HTTP handlers get up to 5 seconds and tracked submission work gets up to 45
seconds. A stalled request cannot postpone the submission deadline. The returned
report distinguishes HTTP timeout from interrupted submission; interrupted
delivery is uncertain, not rejected. The executable then exits its runtime,
closing remaining HTTP connections. Embedded callers retaining a runtime must
handle remaining connections after an HTTP timeout. They can use `serve` for
the coordinated lifecycle or `shutdown(timeout)` to drain signing separately.
A restart still loses sessions and outcomes and cannot undo a delivered transaction.

## Runtime interactions

Arrows show calls or component use. Typed results return through the same
callers and are rendered by their response modules.
See [Data flow](data-flow.md) for request, response and asynchronous-event sequences.

```mermaid
flowchart TD
    Agents["AI agents and ordinary A2A clients"] --> API["agent_api.rs and presentation"]
    Browser["Browser UI and api.js transport"] --> Web["Identity and signing HTTP routes"]
    API --> App["application.rs: action orchestration"]
    App --> Menu["conversation.rs and menu.rs: typed choices and decisions"]
    App --> Identity["identity/sessions.rs: session operations"]
    Web --> Identity
    Identity --> Menu
    Identity --> Proof["cardano/address.rs and proof.rs: ownership verification"]
    App --> Trades["TradeStore and workflow.rs rules"]
    App --> Signing["signing/service.rs: signing execution"]
    Web --> Signing
    Signing --> Model["signing/model.rs: signing rules"]
    Model --> Transaction["SigningTransaction: Cardano witness operations"]
    App --> Hydra["client.rs: Hydra I/O"]
    Signing --> Hydra
    Hydra --> Ledger["ledger::Ledger: typed ledger operations"]
    Ledger --> Cardano["cardano: decoding, IDs and submission encoding"]
    Hydra --> Confirm["confirmation.rs: observation
submission/reconciliation.rs: outcome rules"]
    Hydra -->|HTTP| Node["Hydra node"]
    Confirm -->|WebSocket observation| Node
```

`browser_http.rs` applies the shared browser HTTP policy and serves embedded
assets. Presentation modules construct JSON and links; they cannot make an
otherwise unavailable action executable. The public surface remains restricted
A2A plus the identity and optional signing routes, not a raw Hydra proxy.

Menu choices are typed before rendering. `conversation.rs` defines the main
actions, descriptions and availability in one place. `conversation/menu.rs`
assigns one-based numbers before filtering hidden entries, so hiding Connect
address preserves the remaining main-menu numbers. A session builds one
`Menu<UserAction>` for both input resolution and the response presenter;
unavailable or hidden choices cannot resolve to actions.

`Menu<Action>` also supports other screens with their own action enums. Its
resolver only selects from that menu's entries. Secondary offer screens and
their session transitions remain future integration work; this shared type
does not enable offer creation by itself.

## Where to change what

| Feature | Decisions and invariants | Effects and coordination | Presentation or wire format |
| --- | --- | --- | --- |
| Menu and funds | [`conversation.rs`](../src/conversation.rs), [`conversation/menu.rs`](../src/conversation/menu.rs) | [`application.rs`](../src/application.rs), [`identity/sessions.rs`](../src/identity/sessions.rs) | [`agent_api.rs`](../src/agent_api.rs), [`agent_api/presentation.rs`](../src/agent_api/presentation.rs) |
| Identity | [`identity.rs`](../src/identity.rs), [`cardano/address.rs`](../src/cardano/address.rs), [`cardano/proof.rs`](../src/cardano/proof.rs) | [`identity/sessions.rs`](../src/identity/sessions.rs) | [`identity/web.rs`](../src/identity/web.rs), [`identity/presentation.rs`](../src/identity/presentation.rs) |
| Trade state | [`workflow.rs`](../src/workflow.rs) | [`trade_store.rs`](../src/trade_store.rs) | A2A presentation; trade actions remain disabled |
| Asset identity and amounts | [`cardano/assets.rs`](../src/cardano/assets.rs), [`assets.rs`](../src/assets.rs) | Head queries through `HydraClient` | [`cardano/information.rs`](../src/cardano/information.rs), [`cardano/utxo.rs`](../src/cardano/utxo.rs) |
| Signing | [`signing/model.rs`](../src/signing/model.rs), [`cardano/transaction.rs`](../src/cardano/transaction.rs) | [`signing/service.rs`](../src/signing/service.rs) | [`signing/web.rs`](../src/signing/web.rs), [`signing/response.rs`](../src/signing/response.rs) |
| Submission outcomes | [`submission/reconciliation.rs`](../src/submission/reconciliation.rs) | [`client.rs`](../src/client.rs), [`confirmation.rs`](../src/confirmation.rs) | [`submission.rs`](../src/submission.rs) and Hydra event decoding |
| Browser signing primitives | [`web/src/signer.js`](../web/src/signer.js) | [`web/src/worker.js`](../web/src/worker.js), [`web/src/api.js`](../web/src/api.js) | [`web/src/app.js`](../web/src/app.js), [`web/src/identity.js`](../web/src/identity.js) |
| Deployment and HTTP policy | [`config.rs`](../src/config.rs) | [`server.rs`](../src/server.rs), [`bin/server.rs`](../src/bin/server.rs) | [`browser_http.rs`](../src/browser_http.rs) |

`types.rs` supplies the Hydra Head identifier and endpoint configuration;
`cardano/types.rs` supplies Cardano transaction identifiers and inputs.
`error.rs` supplies query errors.
`lib.rs` defines the public Rust library surface. The existing
`signing::SigningNetwork` name remains an alias of the shared configuration type.
Opaque Hydra metadata can remain JSON; validated asset identities and balance
arithmetic use bytes and integers internally. Public amounts remain decimal
strings, and asset names remain exact hex strings.

## Ledger boundary

The crate contains a dedicated [`cardano`](../src/cardano/mod.rs) module.
[`Ledger`](../src/ledger.rs) defines the operations used by
`LedgerClient<L>`: full snapshot decoding, output filtering/presentation,
protocol parameters, transaction identity and submission encoding. The client
owns HTTP policy, Head checks and submission/confirmation coordination.
The ledger implementation performs no network I/O and does not evaluate
transactions; Hydra remains responsible for ledger validation.

```mermaid
flowchart TD
    Service["Current application, identity and signing services"] --> Default["HydraClient = LedgerClient&lt;Cardano&gt;"]
    Default --> Core["Shared Hydra transport and confirmation"]
    Core --> Interface["Ledger: associated transaction, ID, UTxO and query types"]
    Cardano["cardano::Cardano"] -.->|implements| Interface
    Core --> Node["Hydra node API"]
    Signing["Shared SigningState"] --> SigningInterface["SigningTransaction operations"]
    Witnesses["cardano::transaction"] -.->|implements| SigningInterface
    Cardano --> Codecs["Conway outputs, protocol parameters and transaction envelope"]
    Identity["Identity sessions: challenge lifecycle and consumption"] --> Proof["cardano: addresses and ownership proofs"]
    Balances["Shared checked balance aggregation"] --> Keys["Generic ordered asset identities"]
```

`HydraClient` and the existing root exports remain Cardano compatibility APIs.
Other library users can implement `Ledger` and instantiate `LedgerClient<L>`.
Its `submit` and `submit_and_wait` methods take that ledger's typed transaction;
the existing Cardano `submit_transaction` methods decode their `cborHex`
request before any I/O. Outcomes and confirmation events carry the selected
ledger's transaction ID. Cardano submissions retain the exact supplied bytes.

`cardano` owns concrete asset identities, network selection, addresses, ownership
proof verification, UTxO codecs, transaction hashing and witness handling.
`assets.rs` owns checked aggregation over any ordered asset identity.
`SigningState<T>` owns signer eligibility, lifecycle and atomic state changes;
`SigningTransaction` provides signature verification, payload comparison and
witness combination. Its associated transaction-ID type also determines the
stored submission outcome through `Finished`. A failed merge/encoding never
replaces accepted state.

This is an implementation boundary inside one Cargo package, not a separate
crate or a runtime plugin system. The current executable, browser wallet flow,
identity views, offer asset labels and prepared-signing configuration still
select Cardano. A second production ledger needs its wallet integration and
service composition. The shared client also assumes the current Hydra endpoint,
event and 28-byte Head ID contracts; a different Hydra API requires adapting
those contracts. L1 submission remains a Cardano-specific convenience path.
There is no bridge or cross-chain asset transfer.

Tests use a non-Cardano implementation with vector outputs, string transaction
IDs and a different submission envelope. They exercise production HTTP and
WebSocket paths, Head checks and the shared signing state machine. This checks
the boundary without claiming another blockchain is supported in production.

## Follow a request

**View funds:** A2A decoding calls the application with the conversation,
credential and input. The session resolves a typed menu decision using the
conversation rules. Only a verified funds decision can start the query; the
application rechecks the session before querying the open Head and filtered
UTxOs. The presenter renders the result in the existing `address/l1/l2` shape.
L1 remains `notConfigured`; an L2 failure never becomes an empty balance.

**Verify an address:** the session issues a bound browser challenge. The browser
signs it using a wallet or local key file. Proof rules check the signature and
binding; the session consumes the proof atomically and records the verified
address. Typed views are projected into browser responses afterward. Address
verification proves control, not permission to spend.

**Sign a prepared transaction:** the model checks signer eligibility, unchanged
payload and witnesses, then merges signatures. The service registers a tracked
submission when all signatures are present, without an await between that
transition and task registration. Browser disconnection does not cancel the
job. The model stores typed outcomes; the response module renders status and
links. `SigningSession::status()` remains a JSON compatibility facade.

**Observe submission:** the client performs HTTP and WebSocket I/O. Typed evidence
is passed to `SubmissionProgress`, whose rules distinguish acceptance,
confirmation, rejection, invalidity and unknown delivery. No transaction POST
is automatically retried. L1 submission uses Hydra's `cardano-transaction`
endpoint; there is no direct Cardano-node socket connection.

## Current scope and invariants

Offer creation, trade settlement, deposits and withdrawals remain unfinished.
Create offer is explicitly rejected by menu rules. Typed asset aggregation is
available as internal groundwork; disabled query branches are not exposed as
working features. Future asset selection needs its own conversation state so
an asset number cannot be interpreted as a main-menu action.

The optional operator-prepared signing workflow is separate from identity
sessions and the future buyer/seller trade flow. Keep its trusted deployment
boundary described in [Browser signing](signing.md).

Preserve context/token binding, expiry, single-use proofs, atomic signature
merging, exact signed bytes, checked asset arithmetic and uncertain-delivery
semantics. When moving work outside a lock, revalidate state before committing
a transition. Do not turn a non-atomic Head/UTxO query into a balance reservation.

## Tests and changes

Rule tests live beside conversation, asset, signing-model and reconciliation
logic. Session/signing tests also cover expiry, concurrency and job draining.
HTTP contract and mock-node tests live in `tests/a2a.rs`, `tests/http.rs`,
`tests/signing.rs`, `tests/submission.rs`, `tests/utxo.rs` and `tests/ledger.rs`. Browser tests cover
wallet/key-file flows; JavaScript unit tests cover signing primitives and HTTP
transport. Keep existing behavioral assertions when moving code between modules.

Browser assets are built by `web/build.mjs` and embedded by the Rust routes.
Node is a build/test dependency, not a production service. See
[Development](../README.md#development) for checks and the [API contract](api.md)
for wire examples. Keep this guide aligned with code when responsibilities move.
