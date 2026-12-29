//! Parity test harness for HealthHub v0.2.0 connectors.
//!
//! Runs hand-authored independent JSON fixtures from `plugins/fixtures/*/*.json`
//! through the `healthhub-native-bridge` C ABI and verifies exact field-for-field parity.
//! Checks whether the `wasmtime` CLI is available; when absent, verifies the compiled
//! `wasm32-wasip2` Component binary magic header for both `mock-device` and
//! `afu-fg2508wb` without pulling the giant `wasmtime` crate.

use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::ptr;
use std::slice;

use healthhub_connector_core::{
    is_interface_version_compatible, PluginManifest, INTERFACE_VERSION,
};
use healthhub_native_bridge::{
    hh_bytes_free, hh_bytes_t, hh_list_manifests, hh_session, hh_session_close, hh_session_open,
    hh_session_step, HH_ERR_CONNECTOR, HH_OK,
};
use serde::Deserialize;
use serde_json::Value;

const WASM_COMPONENT_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00];
const REQUIRED_PLUGINS: [&str; 2] = ["mock-device", "afu-fg2508wb"];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    name: String,
    plugin_id: String,
    open_input: Value,
    steps: Vec<FixtureStep>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureStep {
    input: Value,
    expected_ok: Option<Value>,
    expected_err: Option<Value>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("parity") | None => match run_parity() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("PARITY FAILED: {err}");
                ExitCode::FAILURE
            }
        },
        Some(other) => {
            eprintln!("Unknown subcommand '{other}'. Usage: healthhub-test-harness parity");
            ExitCode::FAILURE
        }
    }
}

fn plugins_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("test-harness resides at plugins/crates/test-harness")
        .to_path_buf()
}

fn take_bytes(buf: hh_bytes_t) -> String {
    if buf.ptr.is_null() || buf.len == 0 {
        return String::new();
    }
    unsafe {
        let s = std::str::from_utf8(slice::from_raw_parts(buf.ptr, buf.len))
            .expect("native-bridge must emit valid UTF-8")
            .to_string();
        hh_bytes_free(buf);
        s
    }
}

fn verify_manifests() -> Result<(), String> {
    let mut out = hh_bytes_t::EMPTY;
    let rc = unsafe { hh_list_manifests(&mut out) };
    if rc != HH_OK {
        return Err(format!("hh_list_manifests returned {rc}: {}", take_bytes(out)));
    }
    let json = take_bytes(out);
    let manifests: Vec<PluginManifest> =
        serde_json::from_str(&json).map_err(|e| format!("invalid manifest JSON: {e}"))?;

    for required in REQUIRED_PLUGINS {
        let manifest = manifests
            .iter()
            .find(|m| m.id == required)
            .ok_or_else(|| format!("{required} missing from hh_list_manifests"))?;
        if !is_interface_version_compatible(INTERFACE_VERSION, &manifest.interface_version) {
            return Err(format!(
                "incompatible interfaceVersion {} for {required} (expected {})",
                manifest.interface_version, INTERFACE_VERSION
            ));
        }
        println!(
            "OK: manifest {} (plugin={}, interface={}, transport={:?})",
            manifest.id, manifest.plugin_version, manifest.interface_version, manifest.transport
        );
    }
    Ok(())
}

fn run_fixture(path: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let fixture: Fixture =
        serde_json::from_str(&raw).map_err(|e| format!("{}: invalid JSON: {e}", path.display()))?;

    let plugin_id = CString::new(fixture.plugin_id.as_str())
        .map_err(|e| format!("{}: invalid plugin_id: {e}", fixture.name))?;
    let open_bytes = serde_json::to_vec(&fixture.open_input)
        .map_err(|e| format!("{}: encode openInput: {e}", fixture.name))?;

    let mut session: *mut hh_session = ptr::null_mut();
    let mut err_buf = hh_bytes_t::EMPTY;
    let rc = unsafe {
        hh_session_open(
            plugin_id.as_ptr(),
            open_bytes.as_ptr(),
            open_bytes.len(),
            &mut session,
            &mut err_buf,
        )
    };
    if rc != HH_OK || session.is_null() {
        return Err(format!(
            "{}: hh_session_open returned {rc}: {}",
            fixture.name,
            take_bytes(err_buf)
        ));
    }

    let result = (|| -> Result<(), String> {
        for (idx, step) in fixture.steps.iter().enumerate() {
            let ev_bytes = serde_json::to_vec(&step.input)
                .map_err(|e| format!("{}: step {idx}: encode input: {e}", fixture.name))?;
            let mut out = hh_bytes_t::EMPTY;
            let step_rc =
                unsafe { hh_session_step(session, ev_bytes.as_ptr(), ev_bytes.len(), &mut out) };
            let out_str = take_bytes(out);
            let actual: Value = serde_json::from_str(&out_str).map_err(|e| {
                format!(
                    "{}: step {idx}: invalid output JSON '{out_str}': {e}",
                    fixture.name
                )
            })?;

            match (&step.expected_ok, &step.expected_err) {
                (Some(expected), None) => {
                    if step_rc != HH_OK {
                        return Err(format!(
                            "{}: step {idx}: expected HH_OK, got {step_rc}: {actual}",
                            fixture.name
                        ));
                    }
                    assert_no_attribution(&actual, &fixture.name, idx)?;
                    if &actual != expected {
                        return Err(format!(
                            "{}: step {idx}: mismatch\n  expected: {expected}\n  actual:   {actual}",
                            fixture.name
                        ));
                    }
                }
                (None, Some(expected_err)) => {
                    if step_rc != HH_ERR_CONNECTOR {
                        return Err(format!(
                            "{}: step {idx}: expected HH_ERR_CONNECTOR ({HH_ERR_CONNECTOR}), got {step_rc}: {actual}",
                            fixture.name
                        ));
                    }
                    if &actual != expected_err {
                        return Err(format!(
                            "{}: step {idx}: error mismatch\n  expected: {expected_err}\n  actual:   {actual}",
                            fixture.name
                        ));
                    }
                }
                _ => {
                    return Err(format!(
                        "{}: step {idx}: fixture must specify exactly one of expectedOk or expectedErr",
                        fixture.name
                    ));
                }
            }
        }
        Ok(())
    })();

    unsafe {
        hh_session_close(session, 0);
    }

    if result.is_ok() {
        println!(
            "OK: native fixture [{}/{}] ({} steps)",
            fixture.plugin_id,
            fixture.name,
            fixture.steps.len()
        );
    }
    result
}

fn assert_no_attribution(value: &Value, fixture_name: &str, step_idx: usize) -> Result<(), String> {
    if let Some(records) = value.get("records").and_then(Value::as_array) {
        for rec in records {
            if rec.get("attribution").is_some() {
                return Err(format!(
                    "{fixture_name}: step {step_idx}: forbidden 'attribution' field in plugin output"
                ));
            }
        }
    }
    Ok(())
}

fn verify_wasm_component(
    root: &Path,
    label: &str,
    extra_args: &[&str],
    target_dir: &Path,
) -> Result<(), String> {
    let wasm_path = target_dir.join("wasm32-wasip2/release/healthhub_wasm_guest.wasm");

    println!("INFO: building healthhub-wasm-guest ({label}, wasm32-wasip2 --release)...");
    let mut cmd = Command::new("cargo");
    cmd.args([
        "build",
        "--manifest-path",
        root.join("Cargo.toml").to_str().unwrap(),
        "-p",
        "healthhub-wasm-guest",
        "--target",
        "wasm32-wasip2",
        "--release",
    ]);
    cmd.args(extra_args);
    cmd.arg("--target-dir").arg(target_dir);
    let status = cmd
        .status()
        .map_err(|e| format!("failed to invoke cargo for {label} wasm32-wasip2 build: {e}"))?;
    if !status.success() {
        return Err(format!("wasm32-wasip2 release build failed for {label}"));
    }

    let bytes = fs::read(&wasm_path)
        .map_err(|e| format!("failed to read {}: {e}", wasm_path.display()))?;
    if bytes.len() < WASM_COMPONENT_MAGIC.len() || bytes[..8] != WASM_COMPONENT_MAGIC {
        let got: Vec<u8> = bytes.iter().take(8).copied().collect();
        return Err(format!(
            "invalid WASM component magic header for {label} at {}: expected {:02x?}, got {:02x?}",
            wasm_path.display(),
            WASM_COMPONENT_MAGIC,
            got
        ));
    }

    println!(
        "OK: wasm32-wasip2 component [{label}] magic verified ({}, {} bytes, header={:02x?})",
        wasm_path.display(),
        bytes.len(),
        WASM_COMPONENT_MAGIC
    );
    Ok(())
}

fn verify_wasm_targets(root: &Path) -> Result<(), String> {
    let wasmtime_available = Command::new("wasmtime")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let mock_target_dir = root.join("target/wasm-mock-device");
    verify_wasm_component(
        root,
        "mock-device",
        &["--no-default-features", "--features", "plugin-mock-device"],
        &mock_target_dir,
    )?;

    let afu_target_dir = root.join("target/wasm-afu-fg2508wb");
    verify_wasm_component(
        root,
        "afu-fg2508wb",
        &["--no-default-features", "--features", "plugin-afu-fg2508wb"],
        &afu_target_dir,
    )?;

    if wasmtime_available {
        println!(
            "INFO: wasmtime CLI detected; live component execution replay harness is not yet automated (component headers verified)."
        );
    } else {
        println!(
            "NOTE: `wasmtime` CLI is NOT installed on this machine; native-bridge C ABI parity PASSED and both wasm32-wasip2 component magic headers were verified, but full Wasmtime execution replay requires installing `wasmtime` CLI (the `wasmtime` crate is intentionally not pulled)."
        );
    }

    Ok(())
}

fn collect_fixtures(fixture_root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for subdir in REQUIRED_PLUGINS {
        let dir = fixture_root.join(subdir);
        let mut sub_paths: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("read {}: {e}", dir.display()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        sub_paths.sort();
        if sub_paths.is_empty() {
            return Err(format!("no fixtures found in {}", dir.display()));
        }
        paths.extend(sub_paths);
    }
    Ok(paths)
}

fn run_parity() -> Result<(), String> {
    let root = plugins_root();
    verify_manifests()?;

    let paths = collect_fixtures(&root.join("fixtures"))?;
    for path in &paths {
        run_fixture(path)?;
    }
    println!(
        "OK: all {} native-bridge fixtures across {} plugins matched expected JSON field-for-field",
        paths.len(),
        REQUIRED_PLUGINS.len()
    );

    verify_wasm_targets(&root)?;
    Ok(())
}
