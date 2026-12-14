# Operator-prepared transaction signing

Use this only when the user asks about a prepared transaction and the Agent Card
advertises `signing-status`. This is a shared operator-configured request, not a
transaction authorized by the user's verified address session. The agent cannot
create/replace it or submit arbitrary CBOR through A2A.

Send `{"operation":"signing-status"}` as the data part of the normal A2A
envelope, without `sessionToken`. Inspect `phase`, `txId`, `target`, `expiresAt`,
`signingLinks` and `outcome`.

Each signing link contains `keyHash` and `url`. Match it to the user's known
public payment key hash; if that association is unknown, ask for the public
hash or operator guidance. Do not guess by link order or distribute other
participants' links. Check the URL origin against the adapter before sharing
it. Give the matching link to the user, who reviews the transaction, destination
and outputs and signs in their own browser. Never handle their private key or
control wallet approval. After all required signatures arrive, the service
submits automatically; the agent must not separately submit the transaction.

Check status when requested. If the user explicitly asks you to wait, poll at
most once every five seconds for up to one minute, stopping on a terminal
result, expiry, cancellation, an error or a request to stop. On reaching the
limit, report the last observed state and let the user request another check.
Do not promise background monitoring after the turn ends.

`phase` can be `awaitingSignatures`, `submitting`, `finished`, `expired` or
`cancelled`. `finished` means the submission attempt ended; inspect
`outcome.status` before reporting success:

| Status | Meaning |
| --- | --- |
| `submittedToL1` | Accepted for L1 submission; not confirmation or spendable Head funds |
| `confirmed` | L2 confirmation observed; report the transaction ID and snapshot number |
| `pending` | L2 acceptance observed; confirmation still pending |
| `invalid` / `rejected` | Validation or submission failed |
| `notSubmitted` | Preflight failed before submission |
| `unknown` | Delivery/result uncertain; do not automatically retry |

In this prototype, a finished `pending` or `unknown` outcome does not start
ongoing tracking. More polling may return the same stored result. State is lost
on restart. Do not infer that a missing request failed, or ask the operator to
reload/resubmit the manifest automatically; prior delivery may have succeeded.
