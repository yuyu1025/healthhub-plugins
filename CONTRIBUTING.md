# Contributing a Vendor Plugin

Thank you for contributing to **HealthHub Plugins**!

## Prerequisites

- Rust stable with `wasm32-wasip2` target:
  ```bash
  rustup target add wasm32-wasip2
  ```

## Adding a New Plugin

1. Create a new crate under `plugins/<vendor-slug>/` (use `plugins/mock-vendor/` as your template) and add it to `members` in the root `Cargo.toml`.
2. Add a `plugin.toml` manifest declaring:
   - `id`, `name`, `vendor_id`, `version`, `entry` (`.wasm` filename)
   - `metrics.read` and `metrics.write`
   - `permissions.allowed_hosts` — list **only** the exact HTTPS API domains your plugin calls via `host.http-send`.
3. Implement `exports::healthhub::plugin::adapter::Guest` from `wit/plugin.wit` (`world: "health-plugin"`).
4. Always construct record `id` values using `healthhub-plugin-sdk::make_idempotency_key(...)` so HealthHub prevents duplicate imports and ping-pong sync loops.
5. Do **not** hardcode API secrets, OAuth client secrets, or personal health data anywhere in code, tests, or fixtures.

## Verification Checklist (Required Before PR)

```bash
cargo fmt --all -- --check
cargo clippy -p healthhub-plugin-sdk --all-targets -- -D warnings
cargo clippy -p <your-plugin-crate> --target wasm32-wasip2 -- -D warnings
cargo test -p healthhub-plugin-sdk
cargo build -p <your-plugin-crate> --target wasm32-wasip2 --release
```

## Contract Compatibility Rules

- `wit/plugin.wit` is the single source of truth shared with HealthHub's `HealthCore`.
- **Never** rename or remove existing enum variants or record fields in `0.x` minor updates; only append new metrics/units.
- Any breaking WIT change requires a dedicated proposal issue and synchronized version bump.

## PR Review Criteria

- Minimal `allowed_hosts` list (no wildcards like `*`).
- Explicit error mapping using `plugin-error-code` instead of panicking/unwrapping untrusted API payloads.
- Unit tests covering response parsing, unit conversions, and idempotency keys using anonymized fixtures.
