# Agent API v1

This service queries one configured Hydra node on demand. It has no database,
background poller, or WebSocket requirement. Responses describe observations,
not reservations of funds or a guarantee that a transaction will succeed.

## Supported upstream contract

The initial compatibility target is hydra-node 2.5.0 at
[d72a30e](https://github.com/cardano-scaling/hydra/tree/d72a30e6445006ad50510fc2a1a9358dc9cb163e).
The HTTP handler returns the full HeadState for GET /head, a snapshot UTxO for
GET /snapshot/utxo (404 when unavailable), and ledger parameters for
GET /protocol-parameters. The service requests JSON. A newer node's unknown
HeadState is an explicit error, not silently treated as Idle.

## Routes

All responses have `Cache-Control: no-store`. HEAD follows HTTP GET semantics
without a response body on GET routes. Unknown query parameters are errors on
versioned routes. `/health` is process liveness, not upstream readiness.

| Route | Successful response | Upstream request |
| --- | --- | --- |
| GET /health | `{"status":"ok"}` | None |
| GET /v1/head | Head object below | GET /head |
| GET /v1/utxos | `{"utxos":[...]}` | GET /snapshot/utxo |
| GET /v1/protocol-parameters | `{"parameters":{...}}` | GET /protocol-parameters |
| POST /v1/transactions | Submission outcome below | GET /head, then POST /transaction |

### Head information

```json
{"state":"Open","headId":"794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121","readyToFanout":null}
```

`state` preserves the upstream variants: Idle, Open, Closed, FanoutProgress,
Finalized. `headId` is null for Idle and a 28-byte lowercase hex identifier for
all other variants, including Finalized. `readyToFanout` is the upstream
`readyToFanoutSent` boolean for Closed/FanoutProgress and null otherwise. It is
an observed node flag, not authorization to perform a lifecycle operation.
Unlike Greetings, Finalized is not collapsed into Idle here. Unneeded internal
chain/coordinator data is omitted.

### UTxOs

Each item has these fields:

```json
{
  "txIn":"0000000000000000000000000000000000000000000000000000000000000000#0",
  "address":"addr_test1...",
  "lovelace":"10000000000",
  "assets":[{"policyId":"abababababababababababababababababababababababababababab","assetName":"ff00","quantity":"2"}],
  "datum":null,
  "datumHash":null,
  "inlineDatum":null,
  "inlineDatumCbor":null,
  "inlineDatumHash":null,
  "referenceScript":null
}
```

Addresses are rendered by Pallas (Bech32 for Shelley, Base58 for Byron).
Transaction references use Hydra's hash#index format. Asset names are hex, may
be empty, and are never assumed to be UTF-8. Lovelace and quantities are decimal
strings. Datum JSON retains its structure with numbers converted to strings;
inlineDatumCbor preserves the original inlineDatumRaw hex. Reference scripts
retain the Hydra scriptLanguage/script envelope, including original cborHex.
Hash fields preserve the upstream hex. Absent optional fields are null. The
entire upstream UTxO is validated with the existing Hydra/Pallas decoder before
filtering; invalid values, malformed raw CBOR, and unsupported scripts fail the
request. Debug formatting is not used for serialization.

`?address=<address>` filters by decoded address bytes. `?asset=<policyHex>.<nameHex>`
filters native assets; a dot with an empty name is valid. Hex is case insensitive.
Both filters together mean AND. A match retains the whole output (all its assets).
Filtering does not change Hydra state, reserve inputs, or require an index.
An empty snapshot or no matches returns `{"utxos":[]}`; unavailable snapshot
returns an error. Duplicate, unknown, or malformed filter parameters return 400.

### Protocol parameters and numeric precision

The full upstream parameter object is retained under `parameters`, including
cost models and additional fields. **Every JSON number becomes a string**,
recursively: integers, negative cost-model entries, and decimal/exponent values.
This avoids JavaScript integer rounding and floating-point changes inside the
adapter. Use arbitrary-precision parsing in the consuming transaction builder;
do not convert large integers through JavaScript Number.

For example `txFeeFixed: 0` becomes `"txFeeFixed":"0"`, and a cost model
`[100788,-900]` becomes `["100788","-900"]`. Strings, booleans and null stay
unchanged. Required builder fields are checked for expected shapes: fees,
transaction/value sizes, UTxO cost, collateral limits, protocol version, execution
prices, maximum transaction execution units and nonempty integer cost models.
This is compatibility validation, not full ledger validation of every parameter.

### Transaction submission

`POST /v1/transactions` accepts `Content-Type: application/json`, no query
parameters, and exactly these fields (replace the CBOR placeholder):

```json
{
  "headId":"794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121",
  "cborHex":"<complete signed Conway transaction CBOR in hex>"
}
```

The adapter validates hex and the structure of a complete Conway transaction,
rejects trailing CBOR, and computes `txId` from the original transaction-body
bytes. This does not verify signatures or ledger validity. Hydra performs those
checks. The adapter neither builds nor signs transactions.

The decoded transaction resource cap is 512 KiB. The HTTP JSON body cap is
1,049,600 bytes: twice the CBOR cap for hex plus 1 KiB for fields and whitespace.
These are adapter resource limits chosen independently of the Head's ledger
`maxTxSize`; they are not advertised ledger limits. Requests must satisfy both
caps. Escaped hex and excessive whitespace can reach the JSON cap sooner.

Before submission the adapter queries `/head`: it must match the request's
mandatory `headId`, match the configured expected Head if present, and be Open.
A failed preflight returns the error envelope below and makes no submission.
The check is **not atomic**: Hydra can change before the POST, and its submission
endpoint does not accept an expected Head ID. Response `headId` records the
requested identity checked during preflight, not independently verified
confirmation provenance.

The upstream POST body is a `Tx ConwayEra` text envelope with an empty description
and the original `cborHex`, without re-encoding the transaction. The adapter
attempts the POST once, without retries or redirects. Its response has `status`,
`headId`, and a lowercase 32-byte hex `txId`, plus the fields below:

| HTTP | status | Additional fields and meaning |
| --- | --- | --- |
| 200 | confirmed | `snapshotNumber`: decimal string; Hydra returned SubmitTxConfirmed |
| 202 | pending | `waitTimedOut`: boolean; Hydra returned SubmitTxSubmitted, not confirmation |
| 400 | invalid | `validationError`: Hydra's validation message |
| 503 | rejected | `reason`: Hydra's rejection message |
| 504 | unknown | `reason: "timeout"`; the POST or response read timed out |
| 503 | unknown | `reason: "transport"`; connection or response read failed |
| 502 | unknown | `reason`: invalidResponse, unexpectedStatus, or responseTooLarge |

Unknown outcomes also include `upstreamStatus` (integer or null when no status
was received). All outcomes include the computed transaction ID. For example:

```json
{"status":"pending","headId":"794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121","txId":"0183949c8eab2d1e5b17d36faa7197b1af3002a1285f05ebf8c3a0aadf304797","waitTimedOut":false}
```

`waitTimedOut: true` means Hydra returned its timeout message with HTTP 202;
it does not mean rejection. A client-side timeout instead produces `unknown`.
Missing, malformed, oversized or incompatible replies after the POST are also
unknown: the transaction may already have been processed. **Do not infer failure
or automatically retry from pending or unknown.** Retain the transaction ID for
reconciliation. This version has no transaction tracking endpoint or persistent
submission history. The same timeout and response limit configured for queries
apply to submission. Preflight and POST each have their own timeout interval.

## Query and submission preflight failures

```json
{"error":{"code":"upstream_timeout","message":"Hydra request timed out"}}
```

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | invalid_query | Invalid/duplicate/unknown information query parameter |
| 400 | invalid_request | Malformed JSON, missing/unknown fields, or invalid field types |
| 400 | invalid_transaction | Invalid, oversized or unsupported transaction CBOR |
| 413 | request_too_large | Submission JSON body exceeds 1,049,600 bytes |
| 415 | unsupported_media_type | Submission requires application/json |
| 404 | snapshot_unavailable | Upstream has no snapshot UTxO |
| 404 | not_found | Unknown server route |
| 405 | method_not_allowed | Unsupported HTTP method |
| 409 | head_mismatch | Requested/configured Head differs, or the node is Idle |
| 409 | head_not_open | Submission preflight found a matching Head that is not Open; includes actualState |
| 502 | upstream_error | Upstream non-success; includes upstreamStatus |
| 502 | invalid_upstream_response | Malformed JSON or incompatible required data |
| 502 | unsupported_head_state | Unrecognized HeadState tag |
| 502 | upstream_response_too_large | Configured upstream body limit exceeded |
| 503 | upstream_unavailable | Connection/TLS/read failure |
| 504 | upstream_timeout | Upstream request exceeded its timeout |

Internal configuration errors prevent startup; they are not returned as a
successful liveness response. Error responses never forward an upstream error
body or URL containing deployment details. Submission outcomes above are a
separate response shape; invalid/rejected outcomes include Hydra's explicit
validation/rejection message. Head mismatch includes expectedHeadId
and actualHeadId (possibly null).

## Expected Head and freshness

With expected-head-id configured, /v1/head checks the fetched identity. UTxO and
parameter requests first make a separate /head query and stop on mismatch.
This is a preflight check, **not atomic binding of the subsequent response to
that Head**. Hydra can change between requests. Finalized retains its historical
identity and can pass this check; consumers must also inspect lifecycle state.

There is no composite transaction-context endpoint: separate calls are separate
observations. /snapshot/utxo does not provide a snapshot number or Head ID, so
this service does not invent that provenance. Consumers must handle rejection
and rebuild if their inputs are spent before submission. Timeout or upstream
loss produces an error, not last-known data. Each following request tries again;
recovery does not require a service restart. No retries or redirects are made
inside a request. The configured timeout applies to each upstream request,
including reading its body; a preflight can add a second such interval.
