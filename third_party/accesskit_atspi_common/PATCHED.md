# Patched accesskit_atspi_common

This is a patched copy of `accesskit_atspi_common` 0.20.0 from crates.io. It makes the Linux AT-SPI adapter expose node data that AccessKit already carries but the adapter dropped.

The changes: (1) `State::Expandable` is set for nodes with `is_expanded()` set, plus `State::Expanded` when true; because states are diffed, expand/collapse emits `StateChanged` events. (2) The `level` attribute is exposed, one-based (AccessKit's level is zero-based). (3) A node's own `size_of_set` takes precedence over the container's for `setsize`.

The fork tracks crates.io 0.20.0 and should be dropped once upstream has these changes. The changes are written to be submitted upstream.

The code is upstream's (AccessKit, MIT OR Apache-2.0; see LICENSE-MIT and LICENSE-APACHE) with this patch applied. tre builds it through `[patch.crates-io]` in the root `Cargo.toml`; the directory is excluded from the workspace.

Builds: tre's wheels are built from the git checkout (`.github/workflows/wheels.yml`, `.forgejo/workflows/dev-wheel.yml`), where this path is present. A source distribution of `crates/engine-py` alone would not contain `third_party/`, so the `[patch.crates-io]` path would not resolve: an sdist built from that crate directory is not supported. The MSRV job (Rust 1.90) builds this crate with the workspace; it declares `rust-version = "1.85"`.
