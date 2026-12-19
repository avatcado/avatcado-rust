# Contributing to Avatcado for Rust

Install Rust 1.100.0 with rustfmt and Clippy, a C compiler and Python 3.11 or newer. Keep Rust 1.90.0 available for minimum-version checks. Use synthetic values and start behavior changes with a failing test. No Avatcado credentials are needed.

## Run the checks

```sh
cargo fmt --all
rustfmt --edition 2024 --config skip_children=true scripts/gateway.rs scripts/transport.rs
cargo fetch --locked
cargo +1.90.0 test --locked --all-features
cargo +1.90.0 test --locked --no-default-features
python3 -B scripts/test_gates.py
python3 -B scripts/verify.py --offline --out .build/dist
```

Use a fresh output directory for each candidate. The last command requires a clean checkout. For local work in progress, add `--allow-dirty` and keep that archive private. Cargo runs the published examples as doctests. A separate consumer installs the packaged crate into a temporary project and executes the checkout example with both feature modes. An isolated HTTP service exercises every operation, verified callback, redirect policy and in-flight cancellation. Missing checks, lockfile drift or an invalid archive block candidate generation.

Run `cargo run --locked --example checkout` for a quick offline demonstration. It prints four decisions for successful, negative, malformed and unavailable results. The [offline guide](docs/offline.md) explains how to compile the installed consumer separately.

## Review a change

* Keep public value models strongly typed. Preserve feature combinations, optional fields, cancellation, sensitive data redaction and safe retry behavior.
* The versioned contract contains synthetic values only. Update it from the reviewed export and keep all scenarios, callbacks and checks active.
* Check changes in `api/avatcado.api`. Run `python3 -B scripts/api.py --update` on Rust 1.100.0 only after reviewing the compatibility implications. Verify changes separately against the most recent released version.
* Keep the root and consumer dependencies synchronized. Update the changelog and executable examples.
* Keep credentials, private customer data and request identifiers out of diagnostics and issues. See [private reporting](SECURITY.md) for security issues.

## Dependency updates

The consumer has a separate lockfile and imports the packaged SDK by exact version. Use the same external crate versions and checksums as the root. When changing the SDK version, update `scripts/runner/Cargo.toml` too. To refresh the consumer lock after updating the root lock, run these commands from the repository root.

```sh
work=$(mktemp -d)
mkdir "$work/avatcado" "$work/runner"
cp Cargo.toml "$work/avatcado/"
cp -R src examples "$work/avatcado/"
cp scripts/runner/Cargo.toml "$work/runner/"
cp Cargo.lock "$work/runner/"
host=$(rustc -vV | sed -n 's/^host: //p')
cargo metadata --format-version 1 --filter-platform "$host" --manifest-path "$work/runner/Cargo.toml" >/dev/null
cp "$work/runner/Cargo.lock" scripts/runner/Cargo.lock
```

Review both lockfile diffs and rerun verification before submitting. Weekly Dependabot checks cover Cargo and GitHub Actions.

## Release review

The read-only workflow assembles a content-addressed `.crate` candidate. A trusted release process must check the exact digest and repository revision against protected staging and verify the prior public API before publishing to crates.io. Missing or failed checks block release. After release, install the exact registry version in a fresh consumer and repeat staging verification. Pause further releases on failure. Use a new version for corrections. A compromised or broken release may need to be yanked. Never move a released tag or reuse a published version.
