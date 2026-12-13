# Agent API

The public API is a restricted A2A 1.0 HTTP+JSON interface. It supports one
always-available application operation: `head-state`. When started with
`--signing-request`, it also supports `signing-status` for the operator-prepared
transaction. Hydra access happens through internal Rust
methods. There is no public raw-node proxy or generic transaction submission.

## Public surface

| Method | Path | Purpose |
| --- | --- | --- |
| GET (or HEAD) | `/.well-known/agent-card.json` | Discover the service and its Head-state skill |
| POST | `/message:send` | Execute an approved application operation |

With signing disabled, all other paths return `404`, including `/health`, `/v1/*`, `/message:stream`,
`/message/send`, task/push routes, and tenant-prefixed SDK routes. Wrong methods
on supported paths return `405` with `Allow`. Query parameters return `400`;
send protocol version information in the `A2A-Version` header.

The Agent Card advertises HTTP+JSON version 1.0 and the `head-state` skill with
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
errors (HTTP `500`). The response has no successful `message` field. Upstream
bodies and private node diagnostics are not forwarded.

Errors rejected by the outer route boundary use
`{"error":{"code":"...","message":"..."}}` with `not_found`,
`method_not_allowed`, or `invalid_query` codes. Do not assume all error envelopes
use the same schema; check the HTTP status before reading success data.

A2A request bodies use the SDK's 10 MiB limit. Hydra requests default to a
10-second timeout and a 32 MiB response cap, configurable at startup. There are
no automatic retries of this operation in the adapter.

## Workflow boundary

Without a signing manifest, only the Head-state operation is available. UTxO queries, protocol parameters, transaction submission and snapshot
confirmation remain internal Rust capabilities. Future A2A trade operations must
check participant authorization, current trade state, approved transaction terms
and signatures before invoking them. Those trade rules are not implemented yet.

There is no unrestricted submit-CBOR operation, and the old transaction HTTP/SSE routes
are removed. The optional signing page accepts CBOR only for its bound request. The internal WebSocket confirmation observer remains available for
the future trade workflow. No A2A task subscriptions or reconnection recovery are
implemented in this milestone.

The local read-only prototype has no participant authentication. Loopback is the
default listener. Deployment must restrict access to hydra-node separately if
agents must not be able to bypass the adapter by contacting the node directly.

See the [README](../README.md#try-it-with-your-local-ai) for startup commands and
a prompt for a local AI agent. No separate client program is required.

## Optional signing workflow

With `--signing-request`, the Agent Card also advertises `signing-status`. Send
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

See [browser signing](signing.md) for the manifest, key formats, outcome semantics
and the prototype’s access-control limitations.
