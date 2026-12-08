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
- Typed `Greetings` decoding and access to the last observed Head status and ID.
- Validation of Head IDs as 28-byte values.
- Unit tests and local WebSocket integration tests.

Planned:

- Expected Head ID verification and lifecycle updates.
- Confirmed UTxO queries, including the greeting's `snapshotUtxo` field.
- Ledger protocol parameter queries.
- Signed transaction submission and confirmed snapshot tracking.
- Reconnection and recovery from interrupted observations.

Only `Greetings` is currently modeled. Other JSON event tags and malformed
JSON return `InvalidMessage`; binary messages are unsupported. Reading a
greeting does not verify the expected Head or confirm a payment. Head information
is updated while reading messages; it is not a live status check.

## Development

Enter the standalone Nix development shell:

```sh
nix develop
```

The shell provides Cargo, rustc, rustfmt, Clippy, and rust-analyzer. Alternatively,
use a Rust installation supporting edition 2024 with rustfmt and Clippy installed.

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
- `src/lib.rs`: public exports and API tests.
- `tests/connection.rs`: local WebSocket integration tests.

Public types are available from the crate root, such as
`hydra_adapter::HydraClient`.

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Initially developed in the Hydra repository's `hydra-adapter` directory and
extracted from commit `6ca3f133d` into this standalone repository.
