//! C ABI bridge exposing statically registered HealthHub v0.2.0 connectors.
//!
//! # Safety & Isolation Notice
//! Every `extern "C"` entrypoint wraps execution in `std::panic::catch_unwind`
//! (with `panic = "unwind"` explicitly configured in `plugins/Cargo.toml`) so
//! Rust panics are translated into `HH_ERR_PANIC` rather than causing UB across
//! the C ABI boundary.
//!
//! **IMPORTANT:** `catch_unwind` is **NOT** process-level sandbox isolation.
//! Memory unsafety, undefined behavior, or aborting calls inside native code
//! can still crash the host process. True isolation is reserved for the
//! `wasm32-wasip2` replay harness or a separate process boundary.

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;

use healthhub_connector_core::{
    is_interface_version_compatible, ConnectorError, ConnectorErrorCode, ConnectorPlugin,
    ConnectorSession, PluginManifest, ProbeInput, ProbeMatch, SessionOpenInput, StepInput,
    INTERFACE_VERSION,
};
use healthhub_plugin_afu_fg2508wb::AfuFg2508wbPlugin;
use healthhub_plugin_mock_device::MockDevicePlugin;

pub const HH_OK: i32 = 0;
pub const HH_ERR_NULL_PTR: i32 = -1;
pub const HH_ERR_INVALID_UTF8: i32 = -2;
pub const HH_ERR_INVALID_JSON: i32 = -3;
pub const HH_ERR_UNKNOWN_PLUGIN: i32 = -4;
pub const HH_ERR_CONNECTOR: i32 = -5;
pub const HH_ERR_PANIC: i32 = -6;

/// Opaque session handle exposed to C/Swift callers.
#[repr(C)]
pub struct hh_session {
    inner: Box<dyn ConnectorSession>,
}

/// Owned UTF-8 JSON byte buffer allocated by Rust and freed via `hh_bytes_free`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct hh_bytes_t {
    pub ptr: *mut u8,
    pub len: usize,
}

impl hh_bytes_t {
    pub const EMPTY: Self = Self {
        ptr: ptr::null_mut(),
        len: 0,
    };
}

/// Compile-time plugin registry matching `plugins/registry.toml`.
fn registered_plugins() -> Vec<Box<dyn ConnectorPlugin>> {
    vec![Box::new(MockDevicePlugin), Box::new(AfuFg2508wbPlugin)]
}

fn find_plugin(plugin_id: &str) -> Option<Box<dyn ConnectorPlugin>> {
    registered_plugins()
        .into_iter()
        .find(|p| p.manifest().id == plugin_id)
}

fn into_hh_bytes(bytes: Vec<u8>) -> hh_bytes_t {
    if bytes.is_empty() {
        return hh_bytes_t::EMPTY;
    }
    let mut boxed: Box<[u8]> = bytes.into_boxed_slice();
    let len = boxed.len();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    hh_bytes_t { ptr, len }
}

fn write_json_out<T: serde::Serialize>(out: *mut hh_bytes_t, value: &T) -> i32 {
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            // SAFETY: callers validate `out` is non-null before calling.
            unsafe {
                *out = into_hh_bytes(bytes);
            }
            HH_OK
        }
        Err(err) => {
            let fallback = ConnectorError::new(
                ConnectorErrorCode::InternalError,
                format!("json serialization failed: {err}"),
            );
            if let Ok(bytes) = serde_json::to_vec(&fallback) {
                unsafe {
                    *out = into_hh_bytes(bytes);
                }
            }
            HH_ERR_INVALID_JSON
        }
    }
}

fn write_err_out(out_err: *mut hh_bytes_t, code: ConnectorErrorCode, message: impl Into<String>) {
    if out_err.is_null() {
        return;
    }
    let payload = ConnectorError::new(code, message);
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        // SAFETY: `out_err` checked non-null above.
        unsafe {
            *out_err = into_hh_bytes(bytes);
        }
    }
}

unsafe fn read_input_slice<'a>(in_ptr: *const u8, in_len: usize) -> Result<&'a [u8], i32> {
    if in_len == 0 {
        return Ok(&[]);
    }
    if in_ptr.is_null() {
        return Err(HH_ERR_NULL_PTR);
    }
    Ok(unsafe { slice::from_raw_parts(in_ptr, in_len) })
}

#[no_mangle]
pub unsafe extern "C" fn hh_list_manifests(out: *mut hh_bytes_t) -> i32 {
    if out.is_null() {
        return HH_ERR_NULL_PTR;
    }
    unsafe {
        *out = hh_bytes_t::EMPTY;
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        let manifests: Vec<PluginManifest> = registered_plugins()
            .into_iter()
            .map(|p| p.manifest())
            .filter(|m| is_interface_version_compatible(INTERFACE_VERSION, &m.interface_version))
            .collect();
        write_json_out(out, &manifests)
    }));

    result.unwrap_or_else(|_| {
        write_err_out(out, ConnectorErrorCode::InternalError, "panic in hh_list_manifests");
        HH_ERR_PANIC
    })
}

#[no_mangle]
pub unsafe extern "C" fn hh_probe(
    in_ptr: *const u8,
    in_len: usize,
    out: *mut hh_bytes_t,
) -> i32 {
    if out.is_null() {
        return HH_ERR_NULL_PTR;
    }
    unsafe {
        *out = hh_bytes_t::EMPTY;
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        let slice = match unsafe { read_input_slice(in_ptr, in_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let input: ProbeInput = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(err) => {
                write_err_out(out, ConnectorErrorCode::InvalidInput, err.to_string());
                return HH_ERR_INVALID_JSON;
            }
        };

        let mut matches: Vec<ProbeMatch> = Vec::new();
        for plugin in registered_plugins() {
            let manifest = plugin.manifest();
            if is_interface_version_compatible(INTERFACE_VERSION, &manifest.interface_version) {
                matches.extend(plugin.probe(&input));
            }
        }
        write_json_out(out, &matches)
    }));

    result.unwrap_or_else(|_| {
        write_err_out(out, ConnectorErrorCode::InternalError, "panic in hh_probe");
        HH_ERR_PANIC
    })
}

#[no_mangle]
pub unsafe extern "C" fn hh_session_open(
    plugin_id: *const c_char,
    in_ptr: *const u8,
    in_len: usize,
    out_session: *mut *mut hh_session,
    out_err: *mut hh_bytes_t,
) -> i32 {
    if !out_err.is_null() {
        unsafe {
            *out_err = hh_bytes_t::EMPTY;
        }
    }
    if plugin_id.is_null() || out_session.is_null() {
        write_err_out(out_err, ConnectorErrorCode::InvalidInput, "null pointer argument");
        return HH_ERR_NULL_PTR;
    }
    unsafe {
        *out_session = ptr::null_mut();
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        let id = match unsafe { CStr::from_ptr(plugin_id) }.to_str() {
            Ok(s) => s,
            Err(_) => {
                write_err_out(out_err, ConnectorErrorCode::InvalidInput, "plugin_id is not valid UTF-8");
                return HH_ERR_INVALID_UTF8;
            }
        };
        let slice = match unsafe { read_input_slice(in_ptr, in_len) } {
            Ok(s) => s,
            Err(code) => {
                write_err_out(out_err, ConnectorErrorCode::InvalidInput, "null input buffer");
                return code;
            }
        };
        let input: SessionOpenInput = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(err) => {
                write_err_out(out_err, ConnectorErrorCode::InvalidInput, err.to_string());
                return HH_ERR_INVALID_JSON;
            }
        };
        let Some(plugin) = find_plugin(id) else {
            write_err_out(
                out_err,
                ConnectorErrorCode::UnsupportedDevice,
                format!("unknown plugin: {id}"),
            );
            return HH_ERR_UNKNOWN_PLUGIN;
        };
        let manifest = plugin.manifest();
        if !is_interface_version_compatible(INTERFACE_VERSION, &manifest.interface_version) {
            write_err_out(
                out_err,
                ConnectorErrorCode::UnsupportedDevice,
                format!(
                    "incompatible interface_version: {} (host expects {})",
                    manifest.interface_version, INTERFACE_VERSION
                ),
            );
            return HH_ERR_CONNECTOR;
        }

        match plugin.open_session(input) {
            Ok(session) => {
                let boxed = Box::new(hh_session { inner: session });
                unsafe {
                    *out_session = Box::into_raw(boxed);
                }
                HH_OK
            }
            Err(err) => {
                write_err_out(out_err, err.code, err.message);
                HH_ERR_CONNECTOR
            }
        }
    }));

    result.unwrap_or_else(|_| {
        write_err_out(out_err, ConnectorErrorCode::InternalError, "panic in hh_session_open");
        HH_ERR_PANIC
    })
}

#[no_mangle]
pub unsafe extern "C" fn hh_session_step(
    session: *mut hh_session,
    ev_ptr: *const u8,
    ev_len: usize,
    out: *mut hh_bytes_t,
) -> i32 {
    if out.is_null() {
        return HH_ERR_NULL_PTR;
    }
    unsafe {
        *out = hh_bytes_t::EMPTY;
    }
    if session.is_null() {
        write_err_out(out, ConnectorErrorCode::InvalidInput, "session pointer is null");
        return HH_ERR_NULL_PTR;
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        let slice = match unsafe { read_input_slice(ev_ptr, ev_len) } {
            Ok(s) => s,
            Err(code) => {
                write_err_out(out, ConnectorErrorCode::InvalidInput, "event buffer pointer is null");
                return code;
            }
        };
        let input: StepInput = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(err) => {
                write_err_out(out, ConnectorErrorCode::InvalidInput, err.to_string());
                return HH_ERR_INVALID_JSON;
            }
        };

        let sess = unsafe { &mut *session };
        match sess.inner.step(input.event, input.now_epoch_ms, input.tz_offset_sec) {
            Ok(step_output) => write_json_out(out, &step_output),
            Err(err) => {
                write_err_out(out, err.code, err.message);
                HH_ERR_CONNECTOR
            }
        }
    }));

    result.unwrap_or_else(|_| {
        write_err_out(out, ConnectorErrorCode::InternalError, "panic in hh_session_step");
        HH_ERR_PANIC
    })
}

#[no_mangle]
pub unsafe extern "C" fn hh_session_close(session: *mut hh_session, reason: i32) {
    if session.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut boxed = unsafe { Box::from_raw(session) };
        boxed.inner.close(reason);
    }));
}

#[no_mangle]
pub unsafe extern "C" fn hh_bytes_free(buf: hh_bytes_t) {
    if buf.ptr.is_null() || buf.len == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let slice_ptr = ptr::slice_from_raw_parts_mut(buf.ptr, buf.len);
        drop(Box::from_raw(slice_ptr));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use healthhub_connector_core::{
        ConnectorAction, ConnectorEvent, HealthUnit, MetricType, StepOutput,
    };
    use healthhub_plugin_mock_device::{
        encode_mock_frame, FIRMWARE_REVISION_CHAR_UUID, FRAME_KIND_BLOOD_GLUCOSE,
        MOCK_SERVICE_UUID,
    };
    use std::ffi::CString;

    unsafe fn take_utf8(buf: hh_bytes_t) -> String {
        let slice = slice::from_raw_parts(buf.ptr, buf.len);
        let s = std::str::from_utf8(slice).unwrap().to_string();
        hh_bytes_free(buf);
        s
    }

    #[test]
    fn c_abi_full_lifecycle_and_error_guards() {
        unsafe {
            // Null pointer guards
            assert_eq!(hh_list_manifests(ptr::null_mut()), HH_ERR_NULL_PTR);
            assert_eq!(hh_probe(ptr::null(), 0, ptr::null_mut()), HH_ERR_NULL_PTR);
            hh_session_close(ptr::null_mut(), 0);
            hh_bytes_free(hh_bytes_t::EMPTY);

            // List manifests
            let mut out = hh_bytes_t::EMPTY;
            assert_eq!(hh_list_manifests(&mut out), HH_OK);
            let manifests_json = take_utf8(out);
            let manifests: Vec<PluginManifest> = serde_json::from_str(&manifests_json).unwrap();
            assert_eq!(manifests.len(), 2);
            assert!(manifests.iter().any(|m| m.id == "mock-device"));
            assert!(manifests.iter().any(|m| m.id == "afu-fg2508wb"));
            assert!(manifests
                .iter()
                .all(|m| m.interface_version == INTERFACE_VERSION));

            // Probe
            let probe_req = serde_json::to_vec(&ProbeInput {
                advertised_name: Some("HealthHub-Mock-1".to_string()),
                service_uuids: vec![MOCK_SERVICE_UUID.to_string()],
                firmware_version: Some("1.2.0".to_string()),
                manufacturer_data: vec![],
            })
            .unwrap();
            let mut probe_out = hh_bytes_t::EMPTY;
            assert_eq!(hh_probe(probe_req.as_ptr(), probe_req.len(), &mut probe_out), HH_OK);
            let matches: Vec<ProbeMatch> = serde_json::from_str(&take_utf8(probe_out)).unwrap();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].plugin_id, "mock-device");
            assert_eq!(matches[0].confidence, 1.0);

            // Unknown plugin
            let bad_id = CString::new("does-not-exist").unwrap();
            let open_req = serde_json::to_vec(&SessionOpenInput {
                device_key: "dev-abi-1".to_string(),
                cursor: None,
                now_epoch_ms: 1_735_488_000_000,
                tz_offset_sec: 28_800,
            })
            .unwrap();
            let mut session: *mut hh_session = ptr::null_mut();
            let mut err_buf = hh_bytes_t::EMPTY;
            assert_eq!(
                hh_session_open(
                    bad_id.as_ptr(),
                    open_req.as_ptr(),
                    open_req.len(),
                    &mut session,
                    &mut err_buf,
                ),
                HH_ERR_UNKNOWN_PLUGIN
            );
            assert!(session.is_null());
            let err_json = take_utf8(err_buf);
            assert!(err_json.contains("unknown plugin"));

            // Open real session
            let id = CString::new("mock-device").unwrap();
            let mut err_buf = hh_bytes_t::EMPTY;
            assert_eq!(
                hh_session_open(
                    id.as_ptr(),
                    open_req.as_ptr(),
                    open_req.len(),
                    &mut session,
                    &mut err_buf,
                ),
                HH_OK
            );
            assert!(!session.is_null());
            assert!(err_buf.ptr.is_null());

            // Step 1: connected -> actions
            let ev1 = serde_json::to_vec(&StepInput {
                event: ConnectorEvent::Connected,
                now_epoch_ms: 1_735_488_000_000,
                tz_offset_sec: 28_800,
            })
            .unwrap();
            let mut step_out = hh_bytes_t::EMPTY;
            assert_eq!(hh_session_step(session, ev1.as_ptr(), ev1.len(), &mut step_out), HH_OK);
            let out1: StepOutput = serde_json::from_str(&take_utf8(step_out)).unwrap();
            assert_eq!(out1.actions.len(), 3);
            assert!(matches!(out1.actions[0], ConnectorAction::Read { .. }));

            // Step 2: firmware revision read result
            let ev2 = serde_json::to_vec(&StepInput {
                event: ConnectorEvent::ReadResult {
                    characteristic: FIRMWARE_REVISION_CHAR_UUID.to_string(),
                    bytes: b"1.2.0".to_vec(),
                },
                now_epoch_ms: 1_735_488_000_050,
                tz_offset_sec: 28_800,
            })
            .unwrap();
            let mut step_out = hh_bytes_t::EMPTY;
            assert_eq!(hh_session_step(session, ev2.as_ptr(), ev2.len(), &mut step_out), HH_OK);
            let out2: StepOutput = serde_json::from_str(&take_utf8(step_out)).unwrap();
            assert!(out2.warnings.is_empty());

            // Step 3: glucose data frame
            let frame = encode_mock_frame(
                FRAME_KIND_BLOOD_GLUCOSE,
                Some(42),
                Some(1_735_488_000_100),
                56,
                Some(0),
            );
            let ev3 = serde_json::to_vec(&StepInput {
                event: ConnectorEvent::DataFrame { bytes: frame },
                now_epoch_ms: 1_735_488_000_200,
                tz_offset_sec: 28_800,
            })
            .unwrap();
            let mut step_out = hh_bytes_t::EMPTY;
            assert_eq!(hh_session_step(session, ev3.as_ptr(), ev3.len(), &mut step_out), HH_OK);
            let out3: StepOutput = serde_json::from_str(&take_utf8(step_out)).unwrap();
            assert_eq!(out3.records.len(), 1);
            assert_eq!(out3.records[0].metric, MetricType::BloodGlucose);
            assert_eq!(out3.records[0].value, 5.6);
            assert_eq!(out3.records[0].unit, HealthUnit::MillimolesPerLiter);
            assert!(out3.records[0].quality_flags.is_empty());

            // Close session
            hh_session_close(session, 0);
        }
    }

    #[test]
    fn c_abi_rejects_bad_json_and_null_session() {
        unsafe {
            let bad = b"{not-json";
            let mut out = hh_bytes_t::EMPTY;
            assert_eq!(hh_probe(bad.as_ptr(), bad.len(), &mut out), HH_ERR_INVALID_JSON);
            let err = take_utf8(out);
            assert!(err.contains("invalidInput"));

            let mut out = hh_bytes_t::EMPTY;
            assert_eq!(
                hh_session_step(ptr::null_mut(), bad.as_ptr(), bad.len(), &mut out),
                HH_ERR_NULL_PTR
            );
            let _ = take_utf8(out);
        }
    }
}
