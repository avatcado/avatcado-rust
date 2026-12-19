# Offline build and installed consumer

The SDK and test runner have reviewed Cargo lockfiles. The root lock pins external versions and registry checksums. The runner lock adds a local path dependency on the extracted SDK. Both dependency sets are checked during verification. The scripts use only Python 3.11 or newer and the standard library.

Use a clean Rust 1.100.0 environment with rustfmt, Clippy, a native C compiler and the target standard library. Run builds without API keys, publishing credentials or other secrets. Use separate disposable workspaces for unrelated candidates. Treat build scripts, proc macros, examples and test executables as untrusted code.

## Prepare a dependency cache

From the reviewed source checkout, fetch dependencies into a dedicated cache on a connected build machine. This step only needs public crates.io access. The following example prepares a native Linux x86-64 build. Use the matching target for another platform.

```sh
export CARGO_HOME="$PWD/.build/cargo"
cargo fetch --locked --target x86_64-unknown-linux-gnu
```

Transfer the cache's `registry` directory into a clean `CARGO_HOME` for the disconnected machine. Keep configuration and credentials out of the copy. Use the same installed toolchain and a disposable writable cache for each build. For a full local rehearsal, run `cargo fetch --locked` on the connected machine to include dependencies for every target.

## Verify the package

```sh
export CARGO_NET_OFFLINE=true
python3 -B scripts/test_gates.py
python3 -B scripts/verify.py --offline --out .build/dist
```

The verification command needs loopback networking only. It packages the crate, validates file contents, compiles the installed documentation, runs the installed checkout and starts a local HTTP service for 53 calls, five signed callbacks and transport checks. It writes one verified `.crate` to the requested directory and prints its SHA-256 digest.

## Compile a separate gateway runner

Supply an independently verified archive, its expected digest and the matching source checkout. The staging script takes a new output directory. It checks the digest and package contents, extracts an allowlist of regular files and copies the runner sources. It neither downloads dependencies nor invokes Cargo.

```sh
export CARGO_NET_OFFLINE=true
work=$(mktemp -d)
python3 -B scripts/offline.py --archive "$ARCHIVE" --sha256 "$DIGEST" --out "$work/installed"
cargo build --frozen --manifest-path "$work/installed/runner/Cargo.toml" --bin gateway-check
```

The binary is `$work/installed/runner/target/debug/gateway-check` unless `CARGO_TARGET_DIR` is configured. The runner reads a reviewed `contract.json` from its current directory. For isolated verification, provide only `AVATCADO_BASE_URL=http://127.0.0.1:PORT` for a restricted local test broker. The synthetic key is fixed. Missing configuration, a non-loopback origin, an invalid port or a redirect fails the run. The runner checks all calls and retrieves callbacks from the broker's `/__sdk/callbacks` path. It prints `Rust gateway checks passed` only after successful verification.

The local HTTP test in `scripts/verify.py` is sufficient for ordinary development. A separate trusted controller must authenticate any remote service and verify the complete set of observed calls. Only the local broker address and synthetic data belong in the isolated candidate process.
