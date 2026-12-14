# Connect and verify an address

This connects one Cardano payment address to an agent session. It proves control
of the payment key by signing a message. It does not sign a transaction, move
funds, read balances, or publish an offer.

Start the adapter using the [server instructions](../README.md#run-the-server)
and connect your agent using the [short prompt](../README.md#try-it-with-your-local-ai).
Set `--network` to match your Head. Verification itself does not query Hydra.

## Through your agent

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

## Supported addresses and limits

Verification proves control of a Shelley payment key, not a stake credential.
Script-payment and reward-only addresses are not supported. Preview and Preprod
both use testnet addresses; the address alone cannot distinguish them.

Browser wallet proofs follow [CIP-30](https://cips.cardano.org/cip/CIP-0030) and
[CIP-8](https://cips.cardano.org/cip/CIP-0008). No recovery phrase or private key
is sent to the server. Imported key files require trusting the page code served
by the adapter; a browser wallet keeps private keys inside the wallet extension.

Sessions are held in memory, capped at 1,024, and lost on restart. There is no
per-user rate limiting. The optional [transaction signer](signing.md) is a
separate workflow; verifying an address does not authorize access to it.
