# Hydra adapter

[![CI](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cardano-scaling/hydra-adapter/actions/workflows/ci.yml)

A Rust library for connecting applications to the Hydra node API. Its goal is
to expose Head state, query UTxOs and ledger parameters, submit signed
transactions, and track confirmation inside a Hydra Head.

The first use case is software agents buying API access through atomic swaps:
a buyer exchanges ADA for an access token, and a gateway grants access after
the payment is confirmed. See the
[project proposal: Agents buying API access through Hydra](https://gist.github.com/v0d1ch/c43a1151fd88559badbb071eb2f37990)
for the wider architecture and planned workflow.

The adapter handles communication with Hydra. Trading decisions, transaction
construction, wallet signing, private keys, and API access control belong to
other components.

## Current status

Implemented:

- HTTP/HTTPS node URL validation and conversion to a WebSocket connection.
- A ten-second connection timeout and handling of WebSocket control messages.
- Typed `Greetings`, `SnapshotConfirmed`, `HeadIsOpen`, `HeadIsClosed`,
  `ReadyToFanout`, and `HeadIsFinalized` events.
- Access to the last observed Head status, ID, and cached UTxO. Opening a Head
  clears the cache; closing the current Head sets its status to Closed and clears
  the cache. `ReadyToFanout` sets the matching Head to FanoutPossible and clears
  the cache. Matching `HeadIsFinalized` returns the status to Idle and clears
  the Head ID and cache; finalized outputs remain available in the event.
  Snapshots update the cache only for the current, open Head.
- Pallas-backed fixed-size Head IDs and transaction IDs with hex formatting.
- Typed UTxOs from `Greetings.snapshotUtxo`, including native assets, datum hashes,
  inline datum CBOR, and native/Plutus V1-V3 reference scripts.
- Unit tests and local WebSocket integration tests.

Planned:

- Expected Head ID verification and remaining lifecycle updates.
- Explicit UTxO queries.
- Ledger protocol parameter queries.
- Signed transaction submission and transaction confirmation tracking.
- Reconnection and recovery from interrupted observations.

Unmodeled JSON event tags and malformed JSON return `InvalidMessage`; binary
messages are unsupported. Reading a
greeting does not verify the expected Head or confirm a payment. Head information
is updated while reading messages; it is not a live status check.

## Cardano types and Hydra JSON

The adapter reuses Pallas 1.5.2 for fixed-size hashes, address parsing, ledger
values and outputs, and datum/script CBOR decoding. It depends on the focused
`pallas-crypto`, `pallas-addresses`, `pallas-primitives`, and `pallas-codec` crates.

Hydra's JSON is different from Pallas's derived JSON. `TxIn` handles Hydra's
`transaction_hash#index` keys and converts to/from Pallas `TransactionInput`,
checking the ledger's 16-bit output-index range. `TxOut.output` is a Pallas
Conway `PostAlonzoTransactionOutput`; `TxOut.datum` preserves any supplemental
JSON datum supplied separately by Hydra. Inline datums use `inlineDatumRaw`
as the authoritative representation and retain those original bytes. An inline
datum without its raw CBOR is rejected rather than silently omitted.

Reference-script envelopes are checked and decoded with Pallas. This checks
their encoding, not script execution or transaction validity. Unknown script
versions are rejected. No manual address, hash, datum CBOR, or native-script
CBOR parser is maintained in this crate.

`Greetings.snapshot_utxo` is `Option<Utxo>`: `None` means no snapshot was supplied,
while `Some(empty_map)` means the supplied snapshot has no outputs. The snapshot
is returned in the message and cached by the connection. `connection.utxo()`
borrows that cache. A matching `SnapshotConfirmed` replaces it while the Head
is open; an omitted UTxO clears it. Events for other Heads do not change it.

The cache changes only when callers read messages. Historical replay, ordering,
and disconnection invalidation are not yet handled, so it is not a guarantee of
current spendable outputs. A greeting can also report a snapshot for a closed
Head; callers must check Head status before using cached outputs.

Compatibility tests use outputs from the Hydra node revision used by the
prototype. See [fixture provenance](tests/fixtures/README.md). They cover assets,
datums, reference scripts, invalid encodings, and Pallas CBOR round trips.

## Development

Enter the standalone Nix development shell:

```sh
nix develop
```

The shell provides Cargo, rustc, rustfmt, Clippy, and rust-analyzer. Alternatively,
use a Rust toolchain with rustfmt and Clippy installed. The pinned Pallas
crates require Rust 1.88 or newer; the Nix shell supplies a compatible compiler.

Run the same checks used in GitHub Actions:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Tests use local WebSocket servers and do not contact a live Hydra node. CI runs
on pushes to `main` and pull requests; the badge above shows the status of `main`.

## Connecting to a node

Create a `HydraClient` with a `HydraConfig` containing the node's HTTP or HTTPS
URL. `connect().await` returns a `HydraConnection`.

`connection.next_message().await` returns a decoded `ServerMessage`, `None`
when the connection closes cleanly, or a `HydraError`. Callers can choose a
message deadline with `tokio::time::timeout`. After reading a greeting,
`connection.head_info()` exposes its Head status and optional `HeadId`.

To try the example, edit the node URL in `examples/connect.rs`, then run:

```sh
cargo run --example connect
```

The example prints supported messages until the connection closes or an error
occurs. Stop it with Ctrl+C. It currently exits when an unmodeled event arrives.

## Layout

- `src/client.rs`: configuration validation and connection setup.
- `src/connection.rs`: WebSocket reading and observed Head information.
- `src/types.rs`: identifiers, configuration, errors, and protocol types.
- `src/utxo.rs`: Hydra JSON conversion into Pallas ledger outputs.
- `src/lib.rs`: public exports and API tests.
- `tests/connection.rs`: local WebSocket integration tests.
- `tests/utxo.rs`: UTxO parsing and library compatibility tests.

Public types are available from the crate root, such as
`hydra_adapter::HydraClient`.

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Initially developed in the Hydra repository's `hydra-adapter` directory and
extracted from commit `6ca3f133d` into this standalone repository.
