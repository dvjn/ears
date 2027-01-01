# tinyasr, vendored

Source of [tinyasr](https://github.com/dkaraush/tinyasr) at commit
`388ffb2eb7d3ba39d9c6b39272f2d6a47b1dc454`, under the Apache License 2.0
(see `LICENSE`). Only `src/`, `Cargo.toml` and `LICENSE` are here: the upstream
repository also holds every model, about 2 GB, and its crates.io release is an
older version under another licence.

Changes from upstream:

- `src/model.rs`: the decoder's start context is padded with a zero row, as in
  training, so short phrases are recognized
  ([#165](https://github.com/dkaraush/tinyasr/issues/165),
  [pull request 169](https://github.com/dkaraush/tinyasr/pull/169)).
- `Cargo.toml`: an empty `[workspace]` and a `[lints]` table at the end.
- `rustfmt.toml`, so `cargo fmt --all` leaves the code as upstream wrote it.

To update, replace `src/`, `Cargo.toml` and `LICENSE` with a newer commit's,
apply the changes above that upstream hasn't merged, and check that
`tinyasr::version()` still reads the model pinned in `core/src/local.rs`.
