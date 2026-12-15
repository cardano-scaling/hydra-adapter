# Browser signing

The adapter serves a small signing page only for a pending, operator-prepared
transaction. Users either select a Cardano CLI payment signing-key file or
connect a CIP-30 browser wallet. Key files stay in the browser; wallet keys stay
inside the wallet. Only the signed transaction is posted to the adapter.

The operator supplies the exact transaction and expected payment key hashes at
startup. Agents cannot create signing requests or submit arbitrary CBOR.

## Prepare and run

Create `signing-request.json` from an unsigned (or partially signed) Conway
transaction. Never include a secret key or recovery phrase in this file:

```json
{
  "cborHex": "<complete transaction CBOR hex>",
  "network": "preview",
  "target": {
    "layer": "l2",
    "headId": "<28-byte Head ID in hex>"
  },
  "expectedSigners": ["<28-byte payment key hash in hex>"]
}
```

For an L1 deposit use `"target": {"layer":"l1"}`. The destination is fixed by
the operator, not chosen by the browser or agent. `network` is `preview`,
`preprod` or `mainnet`. `expectedSigners` lists only signatures still needed;
existing node/fuel signatures must remain in the supplied CBOR. Include both
payment key hashes for a transaction that needs both buyer and seller.
These must cover all necessary signing keys; the operator is responsible for
the prepared transaction and input ownership. This tool is not a ledger validator.

A payment key hash can be obtained from its public verification-key file:

```sh
cardano-cli address key-hash --payment-verification-key-file payment.vkey
```

Run from the repository:

```sh
nix run . -- \
  --node-url http://127.0.0.1:4001 \
  --a2a-url http://127.0.0.1:8080 \
  --signing-request signing-request.json \
  --signing-ttl-secs 900
```

The packaged tool does not require Node or a CDN. HTTP is allowed
for localhost/loopback only. For another computer, use an HTTPS reverse proxy
and set `--a2a-url` to its root URL. The default listener remains loopback.
This operator-prepared signing workflow does not use the address-verification
sessions for authorization yet. Restrict its access to trusted users, including
the A2A endpoint that distributes the signing links.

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
Hydra to the L1 or L2 destination in the manifest. Agents and browsers must not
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
second submission in the same session. On Ctrl-C or SIGTERM the executable
stops admission and concurrently waits up to 5 seconds for HTTP handlers and
45 seconds for its tracked submission. If the submission wait expires, delivery
remains uncertain; interruption does not mean that the transaction was rejected.
Runtime exit closes remaining HTTP connections. Applications embedding the Rust
service can use `server::Adapter::serve` for coordinated draining, or call
`shutdown(timeout)` for signing after stopping their own HTTP admission. An HTTP
timeout report does not forcibly close connections in a runtime they keep running.

State is in memory: a restart loses
outcomes and signatures. Do not reload the same manifest after uncertain delivery
without checking the chain/Head first. Deposit validity deadlines also apply;
creating another signing link does not extend a transaction's ledger validity.

The frontend necessarily reads imported key files. Use a trusted deployment;
its served JavaScript can access those keys. The page has no key storage,
analytics, third-party runtime requests or server-side signing. This prototype
has not been audited. Real wallet/hardware combinations still need compatibility
checks; automated tests use a simulated CIP-30 wallet and disposable test keys.
