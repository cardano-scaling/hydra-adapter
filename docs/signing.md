# Browser signing in the Rust library

The standalone server supports [address verification](identity.md). It creates
an ownership challenge in memory. Trade transaction building and signing are
still under development.

## Create a session in Rust

A trusted application can create a `PreparedSigningRequest` for one unsigned
or partially signed Conway transaction. The application supplies the CBOR,
network, L1 or L2 target and payment key hashes for all remaining signers.
It must check the inputs and intended signers. Existing signatures must remain
on the transaction.

Call `SigningSession::new(request, base_url, ttl)` and pass `Some(session)` to
`server::Adapter::new` or `server::router_with_signing`. See the
[local browser test fixture](../examples/signing_fixture.rs) for an example
using a synthetic transaction and a mock Hydra node.

Use HTTPS outside loopback. Restrict access to trusted users, including access
to the A2A endpoint that distributes signing links. The signing session is
independent of address verification. Agents cannot create signing requests
or submit arbitrary CBOR.

## Get the signing link

Ask your agent to send this data part through `/message:send`:

```json
{"operation":"signing-status"}
```

Or use:

```sh
curl --fail-with-body http://127.0.0.1:8080/message:send \
  -H 'Content-Type: application/a2a+json' -H 'A2A-Version: 1.0' \
  --data '{"message":{"messageId":"signing-1","role":"ROLE_USER","parts":[{"data":{"operation":"signing-status"}}]}}'
```

The response data includes `phase`, `txId`, `target`, `expiresAt`, `outcome`, and
`signingLinks` containing a separate link per expected signer. The agent gives
each user the link for their payment key hash. It must not ask for key files,
recovery phrases, wallet backups or remote control of the signing page.

On the page, review the network, L1/L2 destination, outputs, fee and complete
transaction body. Input balances are not resolved on this page. Approve signing,
then select a key file or browser wallet. A wallet must be on the correct network;
CIP-30 distinguishes mainnet from testnet, but cannot distinguish Preview from
Preprod. The user must select the correct testnet in their wallet.

Supported CLI files:

- `PaymentSigningKeyShelley_ed25519`: ordinary 32-byte payment key.
- `PaymentExtendedSigningKeyShelley_ed25519_bip32`: 96/128-byte extended key.

The adapter accepts only the expected signatures for the prepared transaction.
It preserves existing signatures and combines signatures from both users.

Once every required signature has arrived, the adapter submits once through
Hydra to the L1 or L2 destination in the request. Agents and browsers must not
submit it again.

## Session lifetime and outcomes

A link can sign only its prepared transaction and becomes unusable after that
signer completes, the request is cancelled, or the deadline passes. After
successful return the page disables itself; the agent polls `signing-status`
for the outcome. The shared adapter stays online. Already downloaded JavaScript
cannot be revoked, and browser memory erasure is not guaranteed.

`phase` is `awaitingSignatures`, `submitting`, `finished`, `expired` or `cancelled`.
`finished` means the submission attempt ended; inspect `outcome.status`:

- `submittedToL1`: accepted for L1 submission, not confirmation or spendable Head funds.
- `confirmed`: observed L2 confirmation, with `snapshotNumber`.
- `pending`: L2 acceptance observed, confirmation still pending.
- `invalid` / `rejected`: unsuccessful validation/submission.
- `notSubmitted`: preflight failed before submission.
- `unknown`: delivery/result is uncertain; do not automatically retry.

The tool never retries a transaction POST. A browser retry cannot trigger a
second submission in the same session. Applications can use
`server::Adapter::serve` to drain HTTP and submission tasks concurrently, or
call `shutdown(timeout)` after stopping HTTP admission. An interrupted submission
has uncertain delivery. An HTTP timeout does not close connections while the
runtime keeps running.

Restarting loses in-memory outcomes and signatures. Check the chain or Head
before retrying after uncertain delivery. Creating another signing link does
not extend a transaction's ledger validity.

The frontend necessarily reads imported key files. Use a trusted deployment;
its served JavaScript can access those keys. The page has no key storage,
analytics, third-party runtime requests or server-side signing. This prototype
has not been audited. Real wallet/hardware combinations still need compatibility
checks; automated tests use a simulated CIP-30 wallet and disposable test keys.
