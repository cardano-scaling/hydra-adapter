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
