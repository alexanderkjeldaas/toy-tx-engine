# Repository instructions

## Rust module layout

- Do not use `mod.rs`.
- For a module named `foo`, put its root at `src/foo.rs` and its submodules under
  `src/foo/`.
- When moving an existing `src/foo/mod.rs`, rename it to `src/foo.rs` in the
  parent directory.

## Validation

Before finishing a change, run:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test

cd proofs
nix shell nixpkgs#lean4 --command lake build
```
