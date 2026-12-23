# Agent API

The standalone server supports `head-state` and `menu` through A2A 1.0
HTTP+JSON. An application embedding the Rust library can also enable
`signing-status` by supplying a signing session. There is no public raw-node
proxy or generic transaction submission.

The client can be an AI agent or ordinary application code. No LLM, chat UI or
installed agent skill is required to send these HTTP/JSON requests. A frontend
can display menu options as buttons while preserving the same session and
workflow contract. Requests from a separate browser origin need a backend or
same-origin proxy; the service does not configure CORS for arbitrary frontends.
The verification/signing pages remain user-operated parts of the workflow.

## Public surface

| Method | Path | Purpose |
| --- | --- | --- |
| GET (or HEAD) | `/.well-known/agent-card.json` | Discover the service and its supported skills |
| POST | `/message:send` | Execute an approved application operation |

Address-verification browser routes are listed below. Apart from those and the
optional signing routes, all other paths return `404`, including `/health`, `/v1/*`, `/message:stream`,
`/message/send`, task/push routes, and tenant-prefixed SDK routes. Wrong methods
on supported paths return `405` with `Allow`. Query parameters return `400`;
send protocol version information in the `A2A-Version` header.

The Agent Card advertises HTTP+JSON version 1.0 and the `head-state` and `menu` skills with
JSON input/output. A2A streaming, push notifications, and extended cards are not
advertised. SDK routes for those features are blocked at the public boundary.

## Send a Head-state request

```http
POST /message:send
Content-Type: application/a2a+json
A2A-Version: 1.0
```

```json
{
  "message": {
    "messageId": "head-query-1",
    "contextId": "optional-conversation-id",
    "role": "ROLE_USER",
    "parts": [{"data": {"operation": "head-state"}}]
  }
}
```

Use a fresh message ID for a new request. Omit `contextId` to have the SDK assign
one. The message must contain exactly one JSON data part. Unknown operations,
extra fields in the command, non-user roles, text/file parts, and multiple parts
are rejected before querying Hydra. A declared part `mediaType` must be
`application/json`. The SDK handles A2A envelope parsing and protocol errors.

A successful request returns HTTP `200` with a direct A2A message:

```json
{
  "message": {
    "messageId": "generated-response-id",
    "contextId": "optional-conversation-id",
    "role": "ROLE_AGENT",
    "parts": [{"data": {
      "state": "Open",
      "headId": "794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121",
      "readyToFanout": null
    }}]
  }
}
```

The response preserves the conversation context and has its own message ID. It
is not a task or a streamed result. This operation does not create a trade,
reserve funds, sign anything, or submit a transaction.

## Trade menu

Use the same A2A message envelope with this data part to open the menu:

```json
{"operation":"menu"}
```

The response's `message.parts[0].data` contains:

```json
{
  "prompt": "Select an action:",
  "options": [
    {"number": 1, "label": "[1] View Head status", "description": "View Head status", "available": true},
    {"number": 2, "label": "[2] Browse trade offers", "description": "Browse trade offers", "available": true},
    {"number": 3, "label": "[3] Connect address", "description": "Connect address", "available": true},
    {"number": 4, "label": "[4] Check address status", "description": "Check address status", "available": true},
    {"number": 5, "label": "[5] View my funds", "description": "View my funds", "available": false, "reason": "Verify an address first"},
    {"number": 6, "label": "[6] Deposit from L1", "description": "Deposit from L1", "available": false, "todo": "Find L1 funds and prepare a deposit"},
    {"number": 7, "label": "[7] Withdraw to L1 (decommit)", "description": "Withdraw to L1 (decommit)", "available": false, "todo": "Withdraw ADA or tokens with Head participant approval"},
    {"number": 8, "label": "[8] Create an offer", "description": "Create an offer", "available": false, "reason": "Verify an address first"},
    {"number": 9, "label": "[9] Accept an offer", "description": "Accept an offer", "available": false, "todo": "Join a trade and review its terms"},
    {"number": 10, "label": "[10] View my trades", "description": "View my trades", "available": false, "todo": "Show your trades and signing progress"},
    {"number": 11, "label": "[11] Cancel a trade", "description": "Cancel a trade", "available": false, "todo": "Cancel an eligible trade"}
  ],
  "sessionToken": "opaque-private-session-token",
  "identity": {"status": "notConnected"}
}
```

Display each server-provided `label` verbatim, including its action number.
Numbers stay fixed when an option disappears; never renumber by list position.
In chat, use bullets with bold labels, for example `- **[5] View my funds**`.
Keep reasons and TODO text outside the bold label. Avoid code blocks and
Markdown ordered lists so labels stay bold and action numbers stay unchanged.
The separate `number` and `description` fields remain available to clients.
Mark `available: false` entries as disabled,
showing their `reason` or `TODO: {todo}`. Do not offer to execute them. Forward
their reply unchanged as a JSON string:

```json
{"operation":"menu","input":"2","sessionToken":"opaque-private-session-token"}
```

Reuse the response's `contextId` and `sessionToken`, and send a fresh `messageId`.
The context ID alone does not authenticate a session. Missing `sessionToken`
creates a new guest session; an invalid, expired or context-mismatched token
returns an A2A error. Treat the token as a bearer credential, keep it out of
shared logs and other conversations, and never send it to the browser page.
For numbered menus, the adapter trims surrounding whitespace and accepts only
an available choice.
Selecting `"1"` queries fresh Head status without requiring address verification.
The response retains the menu and session, with a `head` field containing
`status: "available"`, `state`, `headId` and `readyToFanout`. If the query fails,
`head` contains `status: "unavailable"`, `code` and `message` instead; do not
treat that as a Head state.

Selecting `"2"` returns the same prompt and options with an `offers` field
containing UUID strings for trades currently in the Offered state. It reads the
shared in-memory store without calling Hydra or changing a trade. These IDs are
not menu numbers or details of the assets for sale.

On numbered menus, unavailable selections and other strings, including empty input, return HTTP
`200` with the same menu and
`"error":"Choose one of the available numbers"` in the message data. They do not
execute an action or include an `offers` result. Missing input (or `null`) opens
the menu without an error. Numeric input such as `1` and unknown command fields
are malformed requests and produce A2A errors instead.

The server starts with an empty store and cannot yet publish offers through A2A,
so browsing currently returns `"offers":[]`. Deposited Head assets do not
automatically become offers. This menu does not yet create, accept or cancel
trades or handle deposits or withdrawals. Choice 7 is the planned withdrawal
action for returning ADA or tokens to Cardano L1 without closing the Head.
The asset owner signs the withdrawal; completion requires approval from all
Head participants. The owner does not need to be a Head participant, but cannot
force an independent exit. Choice 7 remains disabled until this flow is implemented.

Selecting `"3"` returns a `verificationUrl` and `verificationExpiresAt` (Unix
seconds). Give the link to the user, who enters an address and proves control in
the browser. Never request private keys in chat or agent tools. Repeating `"3"`
while verification is pending returns the same link. An expired or cancelled
request can be replaced by selecting `"3"` again.

Selecting `"4"` reads the session's `identity`. Status is `notConnected`,
`pending`, `expired`, `cancelled`, or `verified`. A verified identity includes
`participantId`, `address` and `network`; choice 3 is then removed. One address
is allowed per session. To use another address, start a new session. No wallet
balance or Hydra query happens during verification.

Selecting `"8"` in a verified session loads the address’s native assets in the open
Head. The reply contains an asset menu. Its numbered Back option returns to the
main menu. A failed query returns the main menu with an `inventoryUnavailable` field.

Selecting an asset returns a quantity prompt with `"options":[]`. Keep the same
session and send each input as a separate string, for example `"input":"5"`.

| Prompt | Accepted input | Effect of `back` |
| --- | --- | --- |
| Quantity | A positive whole number up to the displayed balance, or `all`. Edit the number or send `next` once a quantity is set. | Discard the draft and show the original asset list. |
| Total ADA | The total requested for the entire quantity. For example, `2.5` means 2,500,000 lovelace. | Keep the quantity and clear any previous total. |
| Review | Check the Head ID, policy ID, asset name in hex, quantity and ADA total. Only `back` is available. | Return to price entry and show the previous total. |

Use a positive ADA amount with a whole part and up to six fractional digits.
The server rejects excess precision and amounts above 18,446,744,073,709.551615 ADA.
It never rounds the input. Invalid input returns an `error` and keeps the last
valid values. Missing input redisplays the current prompt. The commands `all`,
`next` and `back` ignore case and surrounding whitespace. At the asset list,
use the numbered Back option to leave the draft flow.

The draft uses the inventory loaded by choice 8. Editing and reviewing it do
not query Hydra, reserve funds, publish an offer or initiate signing.

Selecting `"5"` requires a verified session and returns `funds` for its exact
address. The request does not accept an address override. Each selection queries
Hydra again; it does not reserve inputs or create an offer. Example with no L2
outputs:

```json
{
  "address": "addr_test1...",
  "l1": {"status": "notConfigured", "message": "L1 query is not configured"},
  "l2": {"status": "available", "headId": "<head-id>", "utxos": []}
}
```

Each UTxO contains `txIn`, `address`, `lovelace`, `assets`, and datum/script
information. Asset entries contain `policyId`, hex `assetName`, and `quantity`.
Amounts are decimal strings to preserve exact integers; one ADA is 1,000,000
lovelace. These are holdings, not sale listings, and only cover the verified
address, not every address in a wallet.

An L2 query failure returns `status: "unavailable"`, `code` and `message`, with
no `utxos` field. A Head that is not Open returns code `head_not_open`. Do not
interpret failure or L1 `notConfigured` as a zero balance. The Head check and
UTxO query are separate observations; funds must be checked again before a
trade. L1 funds and pending deposits are not included in this view.

Sessions expire eight hours after creation, are limited to 1,024 per process,
and are lost on restart. Verification links expire after five minutes or at
session expiry, whichever comes first. Proofs are single use and bound to the
service origin, participant and address. Invalid signatures do not verify the
session or consume the challenge. See [the walkthrough](identity.md).

## Address-verification browser routes

These routes serve only a pending verification link issued by menu choice 3:

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/identity/{token}/` | Connect wallet or enter address, review and sign a challenge |
| GET | `/identity/{token}/request` | Participant, network and expiry |
| POST | `/identity/{token}/challenge` | Prepare a challenge for `{ "address": "addr…" }` |
| POST | `/identity/{token}/proof` | Verify a public key and signature |
| POST | `/identity/{token}/cancel` | Cancel verification |
| GET | `/identity/{token}/{asset}` | Fixed local page assets |

Browser tokens are distinct from agent session tokens. Unknown tokens return
404; completed, expired and cancelled links return 410 while their session is
retained. Replaced or purged tokens return 404. POST requires an Origin matching
the configured service origin. Body size is limited to 32 KiB; responses use
no-store, no-referrer and a restrictive Content Security Policy.

The page submits either `{ "kind": "wallet", "signature": "COSE_Sign1 hex",
"key": "COSE_Key hex" }`, or `{ "kind": "keyFile", "publicKey": "32-byte hex",
"signature": "64-byte hex" }`. The latter signs the exact decoded `payloadHex`
returned by the challenge endpoint. The server checks the signature and that the
public key matches the address's payment credential. Only Shelley addresses with
a key payment credential are supported. A key file never belongs in a request.

## Head information

Each request calls the configured hydra-node's `GET /head`. No Head response is
cached. Message responses carry `Cache-Control: no-store`; Agent Cards use the
SDK's discovery cache headers.

`state` preserves Idle, Open, Closed, FanoutProgress, and Finalized. `headId` is
null for Idle and a lowercase 28-byte hex identifier otherwise. `readyToFanout`
is the node's `readyToFanoutSent` boolean for Closed/FanoutProgress, and null
otherwise. It describes an observation, not permission for another operation.
Unknown upstream states and malformed required fields fail explicitly.

When `--expected-head-id` is configured, a different Head (including Idle with
no ID) produces an error. Upstream failures never return an earlier successful
observation as a substitute.

## Errors and limits

The SDK maps malformed/unsupported A2A requests to HTTP client errors and an A2A
`error` envelope. Hydra failures, malformed node responses, timeouts, excessive
node response sizes, and expected-Head mismatches currently map to A2A internal
errors (HTTP `500`) for `head-state`, with no successful `message` field.
Menu Head queries instead report these failures in `head`, and funds queries
in `funds.l2`, with `status: "unavailable"`, retaining the menu. Funds responses
also retain L1 status. Upstream bodies and
private node diagnostics are not forwarded.

Errors rejected by the outer route boundary use
`{"error":{"code":"...","message":"..."}}` with `not_found`,
`method_not_allowed`, or `invalid_query` codes. Do not assume all error envelopes
use the same schema; check the HTTP status before reading success data.

A2A request bodies use the SDK's 10 MiB limit. Hydra requests default to a
10-second timeout and a 32 MiB response cap, configurable at startup. The adapter does
not automatically retry upstream requests.

## Workflow boundary

Head-state and offer browsing are public. Verified sessions can query their
own address's L2 funds. L1 queries, deposits and trade actions are not available.

There is no unrestricted submit-CBOR operation. The optional signing page
accepts signatures only for its prepared transaction. A2A streaming, task
subscriptions and restart recovery are not supported.

Address verification authenticates a payment address for its agent session. The library’s
optional signing workflow is independent of participant sessions. Loopback is the
default listener. Deployment must restrict access to hydra-node separately if
agents must not be able to bypass the adapter by contacting the node directly.

See the [README](../README.md#try-it-with-your-local-ai) for startup commands and
a prompt for a local AI agent. No separate client program is required.

## Optional signing workflow for Rust applications

When the host supplies a `SigningSession`, the Agent Card advertises
`signing-status`. Send
`{"operation":"signing-status"}` in the same A2A message format. It returns
pending user signing links and the submission outcome. There is no public
operation to create or replace the prepared transaction.

Browser routes are mounted only when a signing request is configured:

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/signing/{token}/` | Review and sign a pending request |
| GET | `/signing/{token}/request` | Prepared CBOR, signer and destination |
| POST | `/signing/{token}/request` | Return `{ "cborHex": "..." }` for that request |
| POST | `/signing/{token}/cancel` | Cancel the pending transaction request |
| GET | `/signing/{token}/{asset}` | Fixed local page assets only |

Unknown tokens/assets return 404; completed, expired and cancelled links return
410. POST requires an Origin equal to the configured public service origin.
Request bodies are bounded to the transaction hex limit plus JSON overhead.
Responses use no-store, no-referrer and a restrictive Content Security Policy.
Submission starts once, after every expected signature is verified.
The A2A route whitelist otherwise remains unchanged.

See [browser signing](signing.md) for session setup, key formats, outcome semantics
and the prototype’s access-control limitations.
