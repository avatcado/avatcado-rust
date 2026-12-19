# Compatibility

| Version | Minimum Rust | Edition | Runtime | Features |
| --- | --- | --- | --- | --- |
| 0.1.0 candidate | 1.90.0 | 2024 | Tokio 1 with time | `http` by default, or no default features |

The SDK targets server processes. CI tests both feature sets on Ubuntu with the minimum compiler and Rust 1.100.0. The installed consumer uses Rust 1.100.0. Run the same checks from a macOS checkout with Xcode Command Line Tools. The default TLS provider also needs a C compiler. Keeping the application lockfile in version control helps preserve a working build on the minimum compiler.

We follow semantic versioning. Before 1.0, incompatible changes require a new minor release and migration notes. Patch releases preserve source compatibility. After 1.0, breaking changes require a new major release. Raising the minimum Rust version requires an announced minor release and an updated build matrix. Deprecations include a replacement and remain available for at least one full minor release before removal in an eligible breaking release.

Callers should include wildcard arms for `#[non_exhaustive]` types. New optional fields and event variants can arrive in compatible releases. Unknown source statuses and authenticated event payloads remain accessible. Keep private customer data out of logs even when a value comes from an unrecognized event.

The [reviewed public API](api/avatcado.api) records signatures, method receivers and selected trait implementations. It supplements the compiled documentation, installed examples and consumer tests. Before release, also check the public API against the latest published version and review changes to defaults and feature behavior. The first release candidate has no earlier published baseline.
