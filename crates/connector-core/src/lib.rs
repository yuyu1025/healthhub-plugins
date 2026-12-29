//! Pure Rust connector contract (`healthhub:connector@0.2.0`).
//!
//! Zero OS, network, filesystem, or clock dependencies.
//! Both `healthhub-native-bridge` (iOS staticlib C ABI) and `healthhub-wasm-guest`
//! (`wasm32-wasip2` component) delegate to the exact same trait implementations.

use serde::{Deserialize, Serialize};

pub const INTERFACE_VERSION: &str = "0.2.0";

/// Checks interface compatibility between host and plugin semantic versions.
///
/// - Pre-1.0.0 (`major == 0`): requires exact `major.minor` match (`0.2.0` != `0.1.0`,
///   `0.2.0` == `0.2.1`).
/// - Post-1.0.0 (`major >= 1`): requires exact `major` match (`1.0.0` == `1.2.0`,
///   `1.0.0` != `2.0.0`).
/// - Malformed strings return `false`.
pub fn is_interface_version_compatible(host_version: &str, plugin_version: &str) -> bool {
    let (Some((h_maj, h_min)), Some((p_maj, p_min))) = (
        parse_major_minor(host_version),
        parse_major_minor(plugin_version),
    ) else {
        return false;
    };

    if h_maj == 0 || p_maj == 0 {
        h_maj == p_maj && h_min == p_min
    } else {
        h_maj == p_maj
    }
}

fn parse_major_minor(version: &str) -> Option<(u64, u64)> {
    let trimmed = version.trim();
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    // Reject extra garbage segments if present (e.g. "0.2.abc")
    if let Some(patch) = parts.next() {
        patch.parse::<u64>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Vendor {
    AppleHealthKit,
    GoogleHealthConnect,
    Xiaomi,
    Oppo,
    Manual,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricType {
    Steps,
    ActiveEnergyBurned,
    DistanceWalkingRunning,
    HeartRate,
    RestingHeartRate,
    #[serde(rename = "heartRateVariabilitySDNN")]
    HeartRateVariabilitySdnn,
    BloodOxygen,
    BodyMass,
    BodyFatPercentage,
    SleepAnalysis,
    Workout,
    BloodGlucose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HealthUnit {
    Count,
    Kilocalorie,
    Meter,
    BeatsPerMinute,
    Millisecond,
    Percent,
    Kilogram,
    MillimolesPerLiter,
    MilligramsPerDeciliter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SleepStage {
    InBed,
    Awake,
    Core,
    Deep,
    Rem,
    Unspecified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkoutActivityType {
    Walking,
    Running,
    Cycling,
    Swimming,
    StrengthTraining,
    Hiking,
    Yoga,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeBasis {
    DeviceClock,
    HostReceived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualityFlag {
    Unverified,
    UnknownFirmware,
    MissingTimestamp,
    MissingUnit,
    OutOfRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransportKind {
    Ble,
    FileImport,
    Mock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    pub id: String,
    pub plugin_version: String,
    pub interface_version: String,
    pub record_version: u32,
    pub supported_metrics: Vec<MetricType>,
    pub transport: TransportKind,
    pub supports_history: bool,
    pub firmware_range: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeInput {
    #[serde(default)]
    pub advertised_name: Option<String>,
    #[serde(default)]
    pub service_uuids: Vec<String>,
    #[serde(default)]
    pub firmware_version: Option<String>,
    #[serde(default)]
    pub manufacturer_data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProbeMatch {
    pub plugin_id: String,
    pub confidence: f32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub token: Vec<u8>,
    pub updated_at_epoch_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOpenInput {
    pub device_key: String,
    #[serde(default)]
    pub cursor: Option<Cursor>,
    pub now_epoch_ms: i64,
    pub tz_offset_sec: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ConnectorEvent {
    Connected,
    DataFrame {
        bytes: Vec<u8>,
    },
    ReadResult {
        characteristic: String,
        bytes: Vec<u8>,
    },
    Timeout,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepInput {
    pub event: ConnectorEvent,
    pub now_epoch_ms: i64,
    pub tz_offset_sec: i32,
}

/// Minimal plugin-to-host actions (no BLE Write action in v0.2.0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ConnectorAction {
    Subscribe {
        service: String,
        characteristic: String,
    },
    Read {
        service: String,
        characteristic: String,
    },
    ScheduleTimeout {
        millis: u32,
    },
}

/// Canonical parsed record emitted by a plugin.
///
/// Intentionally has NO `attribution` field; ownership is host-only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParsedRecord {
    pub external_record_id: Option<String>,
    pub device_key: String,
    pub metric: MetricType,
    pub value: f64,
    pub unit: HealthUnit,
    pub observed_at_epoch_ms: Option<i64>,
    pub time_basis: TimeBasis,
    pub tz_offset_seconds: i32,
    pub device_user_slot: Option<u32>,
    pub quality_flags: Vec<QualityFlag>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepOutput {
    pub records: Vec<ParsedRecord>,
    pub actions: Vec<ConnectorAction>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectorErrorCode {
    InvalidInput,
    InvalidFrame,
    UnsupportedDevice,
    SessionClosed,
    InternalError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorError {
    pub code: ConnectorErrorCode,
    pub message: String,
}

impl ConnectorError {
    pub fn new(code: ConnectorErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub trait ConnectorSession: Send {
    fn step(
        &mut self,
        event: ConnectorEvent,
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> Result<StepOutput, ConnectorError>;

    fn close(&mut self, reason: i32);
}

pub trait ConnectorPlugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;
    fn probe(&self, input: &ProbeInput) -> Vec<ProbeMatch>;
    fn open_session(
        &self,
        input: SessionOpenInput,
    ) -> Result<Box<dyn ConnectorSession>, ConnectorError>;
}

/// Validates a finite, non-negative measurement reusing `healthhub-plugin-sdk`.
pub fn validate_measurement(value: f64) -> Result<(), &'static str> {
    healthhub_plugin_sdk::validate_non_negative(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_version_compatibility_rules() {
        // Pre-1.0.0: exact major.minor match
        assert!(is_interface_version_compatible("0.2.0", "0.2.0"));
        assert!(is_interface_version_compatible("0.2.0", "0.2.5"));
        assert!(is_interface_version_compatible("0.2.1", "0.2.0"));
        assert!(!is_interface_version_compatible("0.2.0", "0.1.0"));
        assert!(!is_interface_version_compatible("0.2.0", "0.3.0"));
        assert!(!is_interface_version_compatible("0.2.0", "1.2.0"));

        // Post-1.0.0: major match
        assert!(is_interface_version_compatible("1.0.0", "1.0.0"));
        assert!(is_interface_version_compatible("1.0.0", "1.4.2"));
        assert!(!is_interface_version_compatible("1.0.0", "2.0.0"));

        // Malformed versions
        assert!(!is_interface_version_compatible("", "0.2.0"));
        assert!(!is_interface_version_compatible("0", "0.2.0"));
        assert!(!is_interface_version_compatible("0.x.0", "0.2.0"));
        assert!(!is_interface_version_compatible("0.2.0.1", "0.2.0"));
    }

    #[test]
    fn parsed_record_rejects_attribution_field() {
        let with_attribution = r#"{
            "externalRecordId": "abc",
            "deviceKey": "dev-1",
            "metric": "bloodGlucose",
            "value": 5.6,
            "unit": "millimolesPerLiter",
            "observedAtEpochMs": 1735488000000,
            "timeBasis": "deviceClock",
            "tzOffsetSeconds": 28800,
            "deviceUserSlot": null,
            "qualityFlags": [],
            "attribution": "confirmedSelf"
        }"#;
        let err = serde_json::from_str::<ParsedRecord>(with_attribution).unwrap_err();
        assert!(err.to_string().contains("unknown field `attribution`"));
    }

    #[test]
    fn hrv_sdnn_serializes_matching_swift_raw_value() {
        let json = serde_json::to_string(&MetricType::HeartRateVariabilitySdnn).unwrap();
        assert_eq!(json, "\"heartRateVariabilitySDNN\"");
    }

    #[test]
    fn connector_action_has_no_write_and_round_trips() {
        let actions = vec![
            ConnectorAction::Subscribe {
                service: "svc".to_string(),
                characteristic: "chr".to_string(),
            },
            ConnectorAction::Read {
                service: "svc".to_string(),
                characteristic: "chr2".to_string(),
            },
            ConnectorAction::ScheduleTimeout { millis: 5000 },
        ];
        let json = serde_json::to_string(&actions).unwrap();
        let back: Vec<ConnectorAction> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, actions);
    }
}
