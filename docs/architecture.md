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
    Host["Embedding Rust application"] --> Signing["Optional SigningSession"]
    Startup --> Adapter["server::Adapter: dependency owner"]
    Client --> Adapter
    Trades --> Adapter
    Signing --> Adapter
    Adapter --> Identity["Shared IdentitySessions"]
    Adapter --> Routers["A2A and browser routers"]
    Adapter --> Drain["Bounded submission shutdown"]
```

The standalone server creates the client and trade store. It starts without a
transaction. An embedding Rust application can supply a signing session.
`server::Adapter` owns those dependencies and creates identity sessions once.
Its `router()` method clones shared handles, so recreating routers preserves
sessions. Separate adapter instances do not share identity state. Existing
`router_with_a2a` and `router_with_signing` functions remain convenience wrappers.

Clients share an HTTP connection pool. Identity, signing and trade state live in
memory behind short synchronous locks. Signing additionally tracks its task
behind an async job-management lock. Network work never holds the state mutex.

On Ctrl-C or SIGTERM, the executable waits up to 5 seconds for HTTP handlers.
Embedded callers can use `Adapter::serve` to drain HTTP and submission work
concurrently with separate timeouts, or `shutdown(timeout)` to drain signing
separately. An interrupted submission has uncertain delivery. An HTTP timeout
leaves existing connections to the caller if its runtime keeps running.
A restart still loses sessions and outcomes and cannot undo a delivered transaction.

## Runtime interactions

Arrows show calls or component use. Typed results return through the same
callers and are rendered by their response modules.
See [Data flow](data-flow.md) for request, response and asynchronous-event sequences.

```mermaid
flowchart TD
    Agents["AI agents and ordinary A2A clients"] --> API["agent_api.rs"]
    Browser["Browser UI and api.js transport"] --> Web["Identity and signing HTTP routes"]
    API --> App["application.rs: action orchestration"]
    App --> Identity["identity/sessions.rs: session operations"]
    Web --> Identity
    Identity --> Menu["conversation.rs and menu.rs: typed choices and decisions"]
    Identity --> Proof["cardano/address.rs and proof.rs: ownership verification"]
    App --> Trades["TradeStore and workflow.rs rules"]
    App --> Signing["signing/service.rs: signing execution"]
    Web --> Signing
    Signing --> Model["signing/model.rs: signing rules"]
    Model --> Transaction["cardano/transaction.rs: Cardano witness operations"]
    App --> Hydra["client.rs: Hydra I/O"]
    Signing --> Hydra
    Hydra --> Cardano["cardano: decoding, IDs and submission encoding"]
    Hydra --> Confirm["confirmation.rs: observation
submission/reconciliation.rs: outcome rules"]
    Hydra -->|HTTP| Node["Hydra node"]
    Confirm -->|WebSocket observation| Node
```

`browser_http.rs` applies the shared browser HTTP policy and serves embedded
assets. Presentation modules construct JSON and links; they cannot make an
otherwise unavailable action executable. The public surface remains restricted
A2A plus the identity and optional signing routes, not a raw Hydra proxy.

### Follow a menu choice

Start in [`Application::menu`](../src/application.rs). It calls
[`IdentitySessions::resolve_menu`](../src/identity/sessions.rs) to find the
session by token and check the conversation context. While holding the session
lock, it calls [`session.state.handle(input, verified)`](../src/conversation.rs).

| Input | What reads it | What happens |
| --- | --- | --- |
| No input | `ConversationState::menu` | Show the current prompt and options. |
| Main menu number | `main_menu(verified).resolve(input)` | Return the enabled option's `MenuDecision` directly. Choice 8 sets the state to `LoadingInventory` while the application queries Hydra. |
| Asset number | `asset_menu(inventory).resolve(input)` | Create a draft with the selected asset ID and available balance. The numbered Back option returns to the main menu. |
| Quantity | `parse_quantity(available, input)` | Save a valid amount in `EnterQuantity`. After that, `next` opens `EnterAdaPrice`. |
| ADA total | `parse_ada(input)` | Convert decimal ADA to integer lovelace and open `Review` with both amounts. |
| `back` in a draft | `ConversationState::handle` | Move from review to price, price to quantity, or quantity to the asset list. |

`CreatingOffer` owns the inventory and an optional draft. With `draft: None`
it shows the asset list. Once selected, `OfferDraft` owns the asset ID, the
selected balance from that snapshot and the current `OfferStep`. Only quantity
entry can lack a quantity. Review always has a quantity and a total.
Invalid edits leave the step unchanged. `MenuView::draft` reads that same step
to build each prompt, including when the client sends no input.

The main menu and asset menu share [`Menu::resolve`](../src/conversation/menu.rs).
Only enabled options carry an action. Hidden entries keep their slots so
verifying an address hides choice 3 and leaves the remaining numbers intact.
The same input, such as `5`, can mean a funds query, an asset number or five
units. Only the current prompt determines which meaning applies.

`resolve_menu` returns `(decision, reply)` and releases the lock. The decision
tells the application whether it needs to query Hydra or the trade store.
The [`MenuReply`](../src/conversation/reply.rs) already contains the prompt,
options, identity and session token. The application fills in `reply.content`
when a query has a result to display. For choice 8, `load.finish` checks the
session again, stores the inventory and replaces the loading prompt in
`reply.menu`. The A2A handler serializes the reply directly. The decision and
the private draft stay inside the adapter.

## Where to change what

| Feature | Decisions and invariants | Effects and coordination | Presentation or wire format |
| --- | --- | --- | --- |
| Menu and funds | [`conversation.rs`](../src/conversation.rs), [`conversation/menu.rs`](../src/conversation/menu.rs) | [`application.rs`](../src/application.rs), [`identity/sessions.rs`](../src/identity/sessions.rs) | [`agent_api.rs`](../src/agent_api.rs), [`conversation/reply.rs`](../src/conversation/reply.rs) |
| Identity | [`identity.rs`](../src/identity.rs), [`cardano/address.rs`](../src/cardano/address.rs), [`cardano/proof.rs`](../src/cardano/proof.rs) | [`identity/sessions.rs`](../src/identity/sessions.rs) | [`identity/web.rs`](../src/identity/web.rs), [`identity/sessions.rs`](../src/identity/sessions.rs) (serializable views) |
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

## Cardano boundary

The adapter uses concrete Cardano types. [`cardano`](../src/cardano/mod.rs)
contains output codecs, transaction/input IDs, asset identities, protocol
parameters, addresses, ownership proofs and transaction witness operations.
`HydraClient` owns HTTP policy, Head checks and submission/confirmation
coordination; it calls these Cardano functions directly.

```mermaid
flowchart TD
    App["Application and signing services"] --> Client["HydraClient: HTTP and Head checks"]
    Client --> Decode["cardano/information.rs and utxo.rs: output decoding"]
    Client --> Submission["cardano/submission.rs: transaction ID and wire envelope"]
    Client --> Confirm["confirmation.rs and reconciliation.rs: submission evidence"]
    Client --> Node["Hydra node"]
    Confirm --> Node
    Signing["signing/model.rs: signer eligibility and lifecycle"] --> Transaction["cardano/transaction.rs: verified witnesses and exact bytes"]
    Identity["Identity sessions: challenge lifecycle and consumption"] --> Proof["cardano/address.rs and proof.rs: ownership verification"]
    Inventory["OfferInventory: owner, Head and available assets"] --> Balances["assets.rs: checked Cardano asset aggregation"]
```

Cardano's `Utxo` is `BTreeMap<TxIn, TxOut>`. Output decoding validates the entire
UTxO response before applying filters. The existing API presentation retains
supplemental metadata from that response. There is no additional `Snapshot`
wrapper: Hydra protocol snapshots are a different concept. The node's existing
`/snapshot/utxo` endpoint and confirmation-event names remain unchanged.

`signing/model.rs` owns signer eligibility, lifecycle and atomic state changes.
`cardano/transaction.rs` verifies cryptographic signatures, compares exact
payload bytes and encodes witnesses. A failed merge/encoding never replaces
accepted state. Submission outcomes and confirmation events use Cardano's
concrete transaction ID.

`assets.rs` aggregates quantities by Cardano `AssetId`, with checked arithmetic.
`OfferInventory` keeps the verified owner, Head ID and ordered balances together
for the lifetime of the offer draft.

This separation is inside one Cargo package. There is no generic ledger trait,
generic node client or runtime plugin system. Future support for Hydra on other
blockchains remains a requirement; its interface design is deferred. The
current executable and wallet flows support Cardano only.

## Follow a request

**View funds:** A2A decoding calls the application with the conversation,
credential and input. The session resolves a typed menu decision using the
conversation rules. Only a verified funds decision can start the query; the
application rechecks the session before querying the open Head and filtered
UTxOs. `MenuContent::funds` packages the result in the existing `address/l1/l2` shape.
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

A verified user can draft and review a sale for ADA with choice 8. The session
allows one inventory query at a time. Cancellation or failure restores the main
menu. Fill rules, offer publication, settlement, deposits and withdrawals
remain unfinished.

The optional signing session in the Rust library is separate from identity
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
`tests/signing.rs`, `tests/submission.rs` and `tests/utxo.rs`. Browser tests cover
wallet/key-file flows; JavaScript unit tests cover signing primitives and HTTP
transport. Keep existing behavioral assertions when moving code between modules.

Browser assets are built by `web/build.mjs` and embedded by the Rust routes.
Node is a build/test dependency, not a production service. See
[Development](../README.md#development) for checks and the [API contract](api.md)
for wire examples. Keep this guide aligned with code when responsibilities move.
