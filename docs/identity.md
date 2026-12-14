# Connect and verify an address

This connects one Cardano payment address to an agent session. It proves control
of the payment key by signing a message. It does not sign a transaction, move
funds, read balances, or publish an offer.

## Run locally

Use the working checkout while testing uncommitted changes:

```sh
cd ~/code/hydra-adapter
nix develop
npm --prefix web ci --ignore-scripts
npm --prefix web run build
cargo run --locked --bin server -- \
  --node-url http://127.0.0.1:4001 \
  --a2a-url http://127.0.0.1:8080 \
  --network preview
```

Replace `--node-url` with your Hydra node URL. Address verification itself does
not contact the node. `--network` accepts `preview`, `preprod` or `mainnet` and
must match the Head you intend to use. Preview and Preprod both use testnet
addresses, so the address alone cannot distinguish them.

The browser must reach the configured `--a2a-url`. Localhost/loopback HTTP is
supported for development; a remote service needs HTTPS through a reverse proxy.
The Rust server itself does not terminate TLS.

## Through your agent

Start your preferred AI agent and send:

```text
Read https://github.com/cardano-scaling/hydra-adapter and use its Hydra agent skill with https://YOUR_ADAPTER_HOST.
```

Replace the URL with your adapter's HTTPS URL, or `http://127.0.0.1:8080` for a
local service. The agent reads the skill and its references from GitHub. It does
not need a checkout or an installed skill. GitHub must contain the published
version of these instructions.

Choose **2**, then open the returned link in your own browser. Either:

- Select **Browser wallet**, connect it, choose its payment address, review the
  challenge, approve it and select **Verify with wallet**. The wallet must support CIP-30
  `signData` for that address.
- Select **Cardano CLI key file**, enter the payment address controlled by your
  key, review and approve the challenge, select the local `.skey` file and select
  **Verify with key file**.
  Ordinary and extended Cardano CLI payment signing-key envelopes are supported.
  The file is read locally by the browser; only a public key and signature are
  sent to the adapter. Do not paste the key into the agent conversation.

The page becomes inactive when verified, cancelled or expired. Return to your
agent and choose **3**. The response should report `identity.status: "verified"`
with the same address. Choice 2 then disappears. Verification lasts for the
remaining lifetime of this eight-hour session; service restarts clear it.
Choose **4** to query that address’s funds in the connected Head. L1 is shown
as not configured. Other planned actions are visible with TODO labels.

The browser link lasts five minutes. If it expires or you cancel, select 2 again
in the same agent session to obtain a new link. Only open a link your own agent
requested for your current conversation. Both the browser link and the agent
session token are private credentials; do not share them.

## Without an agent

In another terminal, request a verification link and keep the reply in a shell
variable. These examples use `jq`:

```sh
reply=$(curl --fail-with-body --silent --show-error \
  http://127.0.0.1:8080/message:send \
  -H 'Content-Type: application/a2a+json' \
  -H 'A2A-Version: 1.0' \
  --data-binary '{"message":{"messageId":"connect-address-1","role":"ROLE_USER","parts":[{"data":{"operation":"menu","input":"2"}}]}}')

printf '%s\n' "$reply" | jq -r '.message.parts[0].data.verificationUrl'
```

Open the link and finish verification. In the same terminal, check the session:

```sh
printf '%s\n' "$reply" | jq -c '{message:{
  messageId:"check-address-1",
  contextId:.message.contextId,
  role:"ROLE_USER",
  parts:[{data:{operation:"menu",input:"3",
    sessionToken:.message.parts[0].data.sessionToken}}]
}}' | curl --fail-with-body --silent --show-error \
  http://127.0.0.1:8080/message:send \
  -H 'Content-Type: application/a2a+json' \
  -H 'A2A-Version: 1.0' \
  --data-binary @- | jq '.message.parts[0].data.identity'
```

Use fresh message IDs for additional requests. Finish with `unset reply` when
you no longer need the session. Starting another session creates a separate
participant, even if it later verifies the same address.

## Implementation boundary

The adapter verifies CIP-30 wallet COSE signatures using `coset` and Pallas. The
browser's existing Cardano Serialization Library signs messages for CLI key
files in a short-lived worker. Challenges bind the service origin, participant,
address and random nonce. Success consumes the challenge atomically, and expired
proofs cannot verify a session. The payment key is verified, not the address's
stake credential. Script-payment and reward-only addresses are not supported.

Browser wallet proofs follow [CIP-30](https://cips.cardano.org/cip/CIP-0030) and
[CIP-8](https://cips.cardano.org/cip/CIP-0008). No wallet recovery phrase or
private key is sent to the server. The key-file mode still requires trusting the
page code served by the adapter; a browser wallet keeps private keys inside the
wallet extension instead.

The verified session can query its L2 funds through menu choice 4. L1 queries,
deposit orchestration and participant-authorized trading are not implemented.
The optional operator-prepared
[transaction signer](signing.md) is a separate workflow; it is not authorized by
this session yet. Session state is in memory, capped at 1,024 sessions, without
restart recovery or per-user rate limiting.

## Tests

After building the web assets, run the Rust and JavaScript tests:

```sh
cargo test --locked
npm --prefix web test
cargo build --locked --bin server
cd web
npx playwright install chromium
npm run test:browser
```

Browser tests use synthetic keys and a simulated CIP-30 wallet. They exercise
real browser WASM/worker signing, proof verification, cancellation and closure
of completed links. They check that key files are not sent in HTTP requests and
that onboarding never contacts Hydra. Testing your actual wallet's `signData`
support remains a manual check.
