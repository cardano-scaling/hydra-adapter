# UTxO fixture provenance

The ADA, multiasset, inline datum, datum hash, and native reference script
outputs come from Hydra commit `d72a30e6445006ad50510fc2a1a9358dc9cb163e`:

- `hydra-node/golden/ReasonablySized (DraftCommitTxRequest (Tx ConwayEra)).json`
- `hydra-node/golden/StateChanged/HeadContested.json`

The `ff…ff#0` entry is a constructed test output: the ADA output above with
the actual Plutus V3 envelope from `hydra-plutus/scripts/mHead.plutus` at the
same revision attached as its reference script. It is not an observed UTxO.
These fixtures test data decoding, not script execution or spendability.

Source: https://github.com/cardano-scaling/hydra/tree/d72a30e6445006ad50510fc2a1a9358dc9cb163e

## HTTP information service fixtures

`http/heads.json` contains small projections of the HeadState golden samples in
`hydra-node/golden/ReasonablySized (HeadState (Tx ConwayEra)).json` at the same
revision above. Unused fields are omitted. Golden Head IDs are replaced with a
synthetic valid 28-byte `ab` hash. The Finalized sample is constructed from the
`FinalizedState` definition; that variant is absent from those golden samples.
These are schema fixtures, not claims of observed Heads.

`http/protocol-parameters.json` is copied unchanged from
`hydra-cluster/config/protocol-parameters.json` at revision
`d72a30e6445006ad50510fc2a1a9358dc9cb163e`. It includes the full cost models.
The existing UTxO fixture is reused by the HTTP tests. No test depends on a live
Hydra node. Read-only development observations of `/head` and
`/protocol-parameters` on December 8 confirmed the upstream response shapes;
those live responses are not included here.

## Submission fixture

`http/transaction.json` contains the first confirmed transaction from
`hydra-node/golden/ServerOutput/SnapshotConfirmed.json` at revision
`d72a30e6445006ad50510fc2a1a9358dc9cb163e`, including its expected transaction ID.
Tests use it to verify CBOR decoding, hashing the original body, and forwarding
the unchanged envelope to local HTTP mocks. It is a codec fixture, not a claim
of a valid spend against a live Head. No submission test contacts a live node.
