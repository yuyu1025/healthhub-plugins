//! Pure Rust helpers shared by HealthHub plugins.
//!
//! Zero external dependencies so every plugin compiles quickly to `wasm32-wasip2`
//! and matches Swift `HealthCore.Idempotency` byte-for-byte.

/// Generates a deterministic idempotency key matching HealthHub `HealthCore`.
///
/// - When `external_id` is present (and non-empty after trimming):
///   `"{vendor_raw}:{metric_raw}:{external_id}"`
/// - Otherwise, uses a 64-bit FNV-1a fingerprint:
///   `"{vendor_raw}:{metric_raw}:fp:{hash:016x}"`
pub fn make_idempotency_key(
    vendor_raw: &str,
    metric_raw: &str,
    external_id: Option<&str>,
    canonical_value: &str,
    start_epoch_ms: i64,
    end_epoch_ms: i64,
) -> String {
    if let Some(ext) = external_id.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("{vendor_raw}:{metric_raw}:{ext}");
    }

    let start_sec = round_ms_to_sec(start_epoch_ms);
    let end_sec = round_ms_to_sec(end_epoch_ms);
    let payload = format!("{vendor_raw}|{metric_raw}|{start_sec}|{end_sec}|{canonical_value}");
    let hash = fnv1a64(payload.as_bytes());
    format!("{vendor_raw}:{metric_raw}:fp:{hash:016x}")
}

/// Formats a quantity sample value identically to Swift `HealthCore.SampleValue.canonicalDescription`.
pub fn canonical_quantity(value: f64, unit_raw: &str) -> String {
    format!("q:{value:.6}:{unit_raw}")
}

/// Formats a sleep stage sample value identically to Swift `HealthCore`.
pub fn canonical_sleep_stage(stage_raw: &str) -> String {
    format!("s:{stage_raw}")
}

/// Formats a workout sample value identically to Swift `HealthCore`.
pub fn canonical_workout(
    activity_type_raw: &str,
    duration_seconds: f64,
    active_energy_kcal: Option<f64>,
    distance_meters: Option<f64>,
) -> String {
    let energy = active_energy_kcal
        .map(|v| format!("{v:.6}"))
        .unwrap_or_else(|| "nil".to_string());
    let distance = distance_meters
        .map(|v| format!("{v:.6}"))
        .unwrap_or_else(|| "nil".to_string());
    format!("w:{activity_type_raw}:{duration_seconds:.6}:{energy}:{distance}")
}

/// Validates basic record invariants before returning records to the host or writing to a vendor.
pub fn validate_time_range(start_epoch_ms: i64, end_epoch_ms: i64) -> Result<(), &'static str> {
    if end_epoch_ms < start_epoch_ms {
        return Err("end_epoch_ms must be >= start_epoch_ms");
    }
    Ok(())
}

/// Validates a non-negative finite floating-point measurement.
pub fn validate_non_negative(value: f64) -> Result<(), &'static str> {
    if !value.is_finite() {
        return Err("value must be finite");
    }
    if value < 0.0 {
        return Err("value must be non-negative");
    }
    Ok(())
}

fn round_ms_to_sec(ms: i64) -> i64 {
    (ms as f64 / 1000.0).round() as i64
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_with_external_id_is_deterministic() {
        let key = make_idempotency_key(
            "appleHealthKit",
            "steps",
            Some("  UUID-ABC-123  "),
            &canonical_quantity(1200.0, "count"),
            1_700_000_000_000,
            1_700_000_000_000,
        );
        assert_eq!(key, "appleHealthKit:steps:UUID-ABC-123");
    }

    #[test]
    fn fingerprint_matches_expected_stability_and_sensitivity() {
        let a = make_idempotency_key(
            "xiaomi",
            "bodyMass",
            None,
            &canonical_quantity(68.5, "kilogram"),
            1_700_000_000_000,
            1_700_000_300_000,
        );
        let b = make_idempotency_key(
            "xiaomi",
            "bodyMass",
            None,
            &canonical_quantity(68.6, "kilogram"),
            1_700_000_000_000,
            1_700_000_300_000,
        );
        assert!(a.starts_with("xiaomi:bodyMass:fp:"));
        assert_eq!(a.len(), "xiaomi:bodyMass:fp:".len() + 16);
        assert_ne!(a, b);
    }

    #[test]
    fn workout_canonical_format_handles_optionals() {
        assert_eq!(
            canonical_workout("running", 1800.0, Some(260.0), None),
            "w:running:1800.000000:260.000000:nil"
        );
    }

    #[test]
    fn validators_reject_bad_inputs() {
        assert!(validate_time_range(200, 100).is_err());
        assert!(validate_non_negative(-0.1).is_err());
        assert!(validate_non_negative(f64::NAN).is_err());
        assert!(validate_non_negative(0.0).is_ok());
    }
}
