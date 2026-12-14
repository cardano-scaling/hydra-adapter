# Browser signing

The adapter serves a small signing page only for a pending, operator-prepared
transaction. Users either select a Cardano CLI payment signing-key file or
connect a CIP-30 browser wallet. Key files stay in the browser; wallet keys stay
inside the wallet. Only the signed transaction is posted to the adapter.

This is an initial signing workflow, not the unfinished trade builder. The
operator supplies the exact transaction and expected payment key hashes at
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

Nix builds the page before compiling Rust and includes the assets in the
binary. Running the packaged tool does not require Node or a CDN. HTTP is allowed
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

Browser wallets return CIP-30 witness sets, which the page merges into the
prepared transaction. The adapter independently verifies the expected signature,
original signatures, exact body, validity flag, auxiliary data and script
witnesses. It merges concurrent signatures without losing an earlier signer.

Once every required signature has arrived, the adapter submits once through
Hydra: `/cardano-transaction` for L1 or `/transaction` for L2 (Hydra's HTTP
entry point for `NewTx`). The L2 path also uses the existing WebSocket observer.
The browser does not submit directly to Hydra.

## Session lifetime and outcomes

A link can sign only its prepared transaction and becomes unusable after that
signer completes, the request is cancelled, or the deadline passes. The page
clears its file input and terminates the key-signing worker after each attempt.
After successful return it disables itself; the agent polls `signing-status`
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
second submission in the same session. State is in memory: a restart loses
outcomes and signatures. Do not reload the same manifest after uncertain delivery
without checking the chain/Head first. Deposit validity deadlines also apply;
creating another signing link does not extend a transaction's ledger validity.

The frontend necessarily reads imported key files. Use a trusted deployment;
its served JavaScript can access those keys. The page has no key storage,
analytics, third-party runtime requests or server-side signing. This prototype
has not been audited. Real wallet/hardware combinations still need compatibility
checks; automated tests use a simulated CIP-30 wallet and disposable test keys.

## Development

The page uses plain HTML, CSS and JavaScript, with pinned EMURGO CSL 14.1.2
(the version used by VTechCom's WASM wrapper). There is no frontend framework.

```sh
cd web
npm ci --ignore-scripts
npm run build
npm test
npx playwright install chromium
npm run test:browser
```

After building the page, build the Rust server (`cargo build --locked --bin server`
from the repository root) before running browser tests. The tests start their own adapter and mock Hydra node, never a live Head.
`web/dist`, `node_modules`, caches and browser test reports are ignored.
Nix and CI build the page from source and the lockfile before compiling Rust.
For direct Cargo development, run `npm --prefix web ci --ignore-scripts` and
`npm --prefix web run build` first; rebuild after changing frontend sources.
Internal trade/store methods remain in normal builds while their agent workflow
is being connected.
