# HealthHub Plugins

[![CI](https://github.com/yuyu1025/healthhub-plugins/actions/workflows/ci.yml/badge.svg)](https://github.com/yuyu1025/healthhub-plugins/actions/workflows/ci.yml)

Community-driven **WebAssembly Component Model (`wasm32-wasip2` + WIT)** plugin pool for [HealthHub](https://github.com/yuyu1025/health-hub).

Each plugin adapts a vendor health platform (e.g., Xiaomi, OPPO, Garmin, Oura, custom scales/wearables) into HealthHub's canonical health record schema without touching host OS secrets, raw sockets, or native SDKs directly.

## Architecture & Security Model

```text
Host App (iOS / Android)
  ├── Enforces allowed_hosts on HTTP requests
  ├── Manages OAuth tokens in Keychain / Keystore
  ├── Bridges native stores (HealthKit / Health Connect)
  └── Runs plugins inside a non-JIT WASM Component interpreter (e.g. Wasmtime + Pulley)
         ▲
         │  WIT contract: wit/plugin.wit (healthhub:plugin@0.1.0)
         ▼
Vendor Plugin (.wasm component, compiled from Rust -> wasm32-wasip2)
```

> **iOS / App Store constraint**: iOS prohibits runtime JIT (`W^X`) and App Store Guideline 2.5.2 restricts dynamically downloading executable code that alters primary functionality. Reviewed plugins in this repository are **bundled at build time** and executed via a portable interpreter (such as **Wasmtime + Pulley**).

## Repository Layout

```text
healthhub-plugins/
├── wit/plugin.wit               # Single Source of Truth: WIT contract
├── crates/plugin-sdk/           # Zero-dependency idempotency & validation helpers
├── plugins/mock-vendor/         # Reference wasm32-wasip2 component plugin
├── CONTRIBUTING.md              # How to contribute a new vendor plugin
└── .github/workflows/ci.yml     # Format, clippy, unit tests & wasm32-wasip2 build
```

## Quick Start

```bash
rustup target add wasm32-wasip2

# Run pure Rust SDK tests
cargo test -p healthhub-plugin-sdk

# Build reference plugin as a WebAssembly Component (.wasm)
cargo build -p healthhub-plugin-mock-vendor --target wasm32-wasip2 --release
```

Output component artifact:
```text
target/wasm32-wasip2/release/healthhub_plugin_mock_vendor.wasm
```

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
