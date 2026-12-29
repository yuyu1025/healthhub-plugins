//! Reference HealthHub v0.2.0 connector plugin (`mock-device`).
//!
//! Parses deterministic binary frames for both mock blood glucose (`mmol/L`)
//! and mock body mass (`kg`) without any OS, network, filesystem, or clock calls.
//!
//! Binary frame format (big-endian):
//! - byte 0: frame kind (`0x01` = bloodGlucose mmol/L * 10, `0x02` = bodyMass kg * 10)
//! - byte 1: flags
//!   - `0x01`: `external_record_id` present (u32 BE in bytes 2..6 -> `mock-seq-{n}`)
//!   - `0x02`: device timestamp present (i64 BE in bytes 6..14)
//!   - `0x04`: `device_user_slot` present (u8 in byte 16 when len >= 17)
//! - bytes 2..6: `record_seq: u32` BE
//! - bytes 6..14: `observed_at_epoch_ms: i64` BE
//! - bytes 14..16: `value_x10: u16` BE
//! - optional byte 16: `device_user_slot: u8`

use std::collections::BTreeSet;

use healthhub_connector_core::{
    validate_measurement, ConnectorAction, ConnectorError, ConnectorErrorCode, ConnectorEvent,
    ConnectorPlugin, ConnectorSession, HealthUnit, MetricType, ParsedRecord, PluginManifest,
    ProbeInput, ProbeMatch, QualityFlag, SessionOpenInput, StepOutput, TimeBasis, TransportKind,
    INTERFACE_VERSION,
};

pub const PLUGIN_ID: &str = "mock-device";
pub const PLUGIN_VERSION: &str = "0.2.0";
pub const RECORD_VERSION: u32 = 1;
pub const FIRMWARE_RANGE: &str = "1.0.0..2.0.0";

pub const MOCK_SERVICE_UUID: &str = "0000fff0-0000-1000-8000-00805f9b34fb";
pub const MOCK_MEASUREMENT_CHAR_UUID: &str = "0000fff1-0000-1000-8000-00805f9b34fb";
pub const DEVICE_INFO_SERVICE_UUID: &str = "0000180a-0000-1000-8000-00805f9b34fb";
/// Standard Bluetooth SIG Firmware Revision String characteristic.
pub const FIRMWARE_REVISION_CHAR_UUID: &str = "00002a26-0000-1000-8000-00805f9b34fb";

pub const FRAME_KIND_BLOOD_GLUCOSE: u8 = 0x01;
pub const FRAME_KIND_BODY_MASS: u8 = 0x02;

pub const FLAG_HAS_EXTERNAL_ID: u8 = 0x01;
pub const FLAG_HAS_TIMESTAMP: u8 = 0x02;
pub const FLAG_HAS_USER_SLOT: u8 = 0x04;

pub const MIN_FRAME_LEN: usize = 16;

#[derive(Debug, Default, Clone, Copy)]
pub struct MockDevicePlugin;

impl ConnectorPlugin for MockDevicePlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.to_string(),
            plugin_version: PLUGIN_VERSION.to_string(),
            interface_version: INTERFACE_VERSION.to_string(),
            record_version: RECORD_VERSION,
            supported_metrics: vec![MetricType::BloodGlucose, MetricType::BodyMass],
            transport: TransportKind::Mock,
            supports_history: false,
            firmware_range: FIRMWARE_RANGE.to_string(),
        }
    }

    fn probe(&self, input: &ProbeInput) -> Vec<ProbeMatch> {
        let name_matches = input
            .advertised_name
            .as_deref()
            .map(|n| n.starts_with("HealthHub-Mock"))
            .unwrap_or(false);
        let svc_matches = input
            .service_uuids
            .iter()
            .any(|u| u.eq_ignore_ascii_case(MOCK_SERVICE_UUID));

        if name_matches || svc_matches {
            vec![ProbeMatch {
                plugin_id: PLUGIN_ID.to_string(),
                confidence: if name_matches && svc_matches {
                    1.0
                } else {
                    0.8
                },
                reason: "matched mock-device advertisement".to_string(),
            }]
        } else {
            Vec::new()
        }
    }

    fn open_session(
        &self,
        input: SessionOpenInput,
    ) -> Result<Box<dyn ConnectorSession>, ConnectorError> {
        if input.device_key.trim().is_empty() {
            return Err(ConnectorError::new(
                ConnectorErrorCode::InvalidInput,
                "device_key must not be empty",
            ));
        }

        Ok(Box::new(MockDeviceSession {
            device_key: input.device_key,
            firmware_version: None,
            seen_external_ids: BTreeSet::new(),
            closed: false,
            close_reason: None,
        }))
    }
}

pub struct MockDeviceSession {
    device_key: String,
    firmware_version: Option<String>,
    seen_external_ids: BTreeSet<String>,
    closed: bool,
    close_reason: Option<i32>,
}

impl MockDeviceSession {
    fn is_supported_firmware(&self) -> bool {
        let Some(fw) = self.firmware_version.as_deref() else {
            return false;
        };
        let core = fw.trim().split(['-', '+']).next().unwrap_or("");
        let mut parts = core.split('.');
        let Ok(major) = parts.next().unwrap_or("").parse::<u64>() else {
            return false;
        };
        let Ok(_minor) = parts.next().unwrap_or("").parse::<u64>() else {
            return false;
        };
        if let Some(patch) = parts.next() {
            if patch.parse::<u64>().is_err() {
                return false;
            }
        }
        if parts.next().is_some() {
            return false;
        }
        major == 1
    }

    fn handle_frame(&mut self, bytes: &[u8], tz_offset_sec: i32) -> StepOutput {
        if bytes.len() < MIN_FRAME_LEN {
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["truncated_frame".to_string()],
            };
        }

        let kind = bytes[0];
        let flags = bytes[1];
        let (metric, unit, max_normal) = match kind {
            FRAME_KIND_BLOOD_GLUCOSE => {
                (MetricType::BloodGlucose, HealthUnit::MillimolesPerLiter, 40.0)
            }
            FRAME_KIND_BODY_MASS => (MetricType::BodyMass, HealthUnit::Kilogram, 400.0),
            _ => {
                return StepOutput {
                    records: Vec::new(),
                    actions: Vec::new(),
                    warnings: vec!["unknown_frame_kind".to_string()],
                };
            }
        };

        let seq = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
        let external_record_id = if flags & FLAG_HAS_EXTERNAL_ID != 0 {
            let id = format!("mock-seq-{seq}");
            if self.seen_external_ids.contains(&id) {
                return StepOutput {
                    records: Vec::new(),
                    actions: Vec::new(),
                    warnings: vec!["duplicate_record".to_string()],
                };
            }
            self.seen_external_ids.insert(id.clone());
            Some(id)
        } else {
            None
        };

        let mut quality_flags: Vec<QualityFlag> = Vec::new();
        if !self.is_supported_firmware() {
            quality_flags.push(QualityFlag::UnknownFirmware);
        }

        let (observed_at_epoch_ms, time_basis) = if flags & FLAG_HAS_TIMESTAMP != 0 {
            let ts = i64::from_be_bytes([
                bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13],
            ]);
            (Some(ts), TimeBasis::DeviceClock)
        } else {
            quality_flags.push(QualityFlag::MissingTimestamp);
            (None, TimeBasis::HostReceived)
        };

        let raw_value = u16::from_be_bytes([bytes[14], bytes[15]]);
        let value = f64::from(raw_value) / 10.0;
        if validate_measurement(value).is_err() || value == 0.0 || value > max_normal {
            quality_flags.push(QualityFlag::OutOfRange);
        }

        let device_user_slot = if flags & FLAG_HAS_USER_SLOT != 0 && bytes.len() >= MIN_FRAME_LEN + 1
        {
            Some(u32::from(bytes[16]))
        } else {
            None
        };

        let mut warnings = Vec::new();
        if external_record_id.is_none() {
            warnings.push("missing_external_record_id".to_string());
        }

        StepOutput {
            records: vec![ParsedRecord {
                external_record_id,
                device_key: self.device_key.clone(),
                metric,
                value,
                unit,
                observed_at_epoch_ms,
                time_basis,
                tz_offset_seconds: tz_offset_sec,
                device_user_slot,
                quality_flags,
            }],
            actions: Vec::new(),
            warnings,
        }
    }
}

impl ConnectorSession for MockDeviceSession {
    fn step(
        &mut self,
        event: ConnectorEvent,
        _now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> Result<StepOutput, ConnectorError> {
        if self.closed {
            return Err(ConnectorError::new(
                ConnectorErrorCode::SessionClosed,
                "mock-device session is already closed",
            ));
        }

        match event {
            ConnectorEvent::Connected => Ok(StepOutput {
                records: Vec::new(),
                actions: vec![
                    ConnectorAction::Read {
                        service: DEVICE_INFO_SERVICE_UUID.to_string(),
                        characteristic: FIRMWARE_REVISION_CHAR_UUID.to_string(),
                    },
                    ConnectorAction::Subscribe {
                        service: MOCK_SERVICE_UUID.to_string(),
                        characteristic: MOCK_MEASUREMENT_CHAR_UUID.to_string(),
                    },
                    ConnectorAction::ScheduleTimeout { millis: 10_000 },
                ],
                warnings: Vec::new(),
            }),
            ConnectorEvent::ReadResult {
                characteristic,
                bytes,
            } => {
                if characteristic.eq_ignore_ascii_case(FIRMWARE_REVISION_CHAR_UUID) {
                    let fw = std::str::from_utf8(&bytes)
                        .ok()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    self.firmware_version = fw;
                    let mut warnings = Vec::new();
                    if !self.is_supported_firmware() {
                        warnings.push("unknown_firmware".to_string());
                    }
                    Ok(StepOutput {
                        records: Vec::new(),
                        actions: Vec::new(),
                        warnings,
                    })
                } else {
                    Ok(self.handle_frame(&bytes, tz_offset_sec))
                }
            }
            ConnectorEvent::DataFrame { bytes } => Ok(self.handle_frame(&bytes, tz_offset_sec)),
            ConnectorEvent::Timeout => Ok(StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["session_timeout".to_string()],
            }),
            ConnectorEvent::Disconnected => {
                self.closed = true;
                Ok(StepOutput {
                    records: Vec::new(),
                    actions: Vec::new(),
                    warnings: vec!["session_disconnected".to_string()],
                })
            }
        }
    }

    fn close(&mut self, reason: i32) {
        self.closed = true;
        self.close_reason = Some(reason);
    }
}

/// Helper to construct mock frames cleanly in tests.
pub fn encode_mock_frame(
    kind: u8,
    seq: Option<u32>,
    observed_at_epoch_ms: Option<i64>,
    value_x10: u16,
    user_slot: Option<u8>,
) -> Vec<u8> {
    let mut flags = 0u8;
    if seq.is_some() {
        flags |= FLAG_HAS_EXTERNAL_ID;
    }
    if observed_at_epoch_ms.is_some() {
        flags |= FLAG_HAS_TIMESTAMP;
    }
    if user_slot.is_some() {
        flags |= FLAG_HAS_USER_SLOT;
    }

    let mut out = Vec::with_capacity(if user_slot.is_some() { 17 } else { 16 });
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&seq.unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&observed_at_epoch_ms.unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&value_x10.to_be_bytes());
    if let Some(slot) = user_slot {
        out.push(slot);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_with_fw(fw: Option<&str>) -> Box<dyn ConnectorSession> {
        let plugin = MockDevicePlugin;
        let mut session = plugin
            .open_session(SessionOpenInput {
                device_key: "mock-dev-1".to_string(),
                cursor: None,
                now_epoch_ms: 1_735_488_000_000,
                tz_offset_sec: 28_800,
            })
            .unwrap();
        if let Some(fw) = fw {
            session
                .step(
                    ConnectorEvent::ReadResult {
                        characteristic: FIRMWARE_REVISION_CHAR_UUID.to_string(),
                        bytes: fw.as_bytes().to_vec(),
                    },
                    1_735_488_000_010,
                    28_800,
                )
                .unwrap();
        }
        session
    }

    #[test]
    fn normal_glucose_and_body_mass_frames() {
        let mut session = open_with_fw(Some("1.2.0"));
        let g_frame = encode_mock_frame(
            FRAME_KIND_BLOOD_GLUCOSE,
            Some(1),
            Some(1_735_488_000_000),
            56,
            Some(0),
        );
        let out = session
            .step(
                ConnectorEvent::DataFrame { bytes: g_frame },
                1_735_488_000_500,
                28_800,
            )
            .unwrap();
        assert_eq!(out.records.len(), 1);
        assert_eq!(out.records[0].metric, MetricType::BloodGlucose);
        assert_eq!(out.records[0].value, 5.6);
        assert_eq!(out.records[0].unit, HealthUnit::MillimolesPerLiter);
        assert_eq!(
            out.records[0].external_record_id.as_deref(),
            Some("mock-seq-1")
        );
        assert!(out.records[0].quality_flags.is_empty());

        let w_frame = encode_mock_frame(
            FRAME_KIND_BODY_MASS,
            Some(2),
            Some(1_735_488_001_000),
            685,
            Some(1),
        );
        let out_w = session
            .step(
                ConnectorEvent::DataFrame { bytes: w_frame },
                1_735_488_001_500,
                28_800,
            )
            .unwrap();
        assert_eq!(out_w.records.len(), 1);
        assert_eq!(out_w.records[0].metric, MetricType::BodyMass);
        assert_eq!(out_w.records[0].value, 68.5);
        assert_eq!(out_w.records[0].unit, HealthUnit::Kilogram);
        assert_eq!(out_w.records[0].device_user_slot, Some(1));
    }

    #[test]
    fn duplicate_truncated_unknown_fw_missing_ts_no_ext_id_disconnect() {
        let mut session = open_with_fw(Some("0.9.0"));
        let trunc = session
            .step(
                ConnectorEvent::DataFrame {
                    bytes: vec![1, 2, 3],
                },
                1_735_488_000_000,
                0,
            )
            .unwrap();
        assert!(trunc.records.is_empty());
        assert_eq!(trunc.warnings, vec!["truncated_frame"]);

        let f = encode_mock_frame(FRAME_KIND_BLOOD_GLUCOSE, Some(7), None, 62, None);
        let first = session
            .step(
                ConnectorEvent::DataFrame { bytes: f.clone() },
                1_735_488_000_000,
                0,
            )
            .unwrap();
        assert_eq!(first.records[0].observed_at_epoch_ms, None);
        assert_eq!(first.records[0].time_basis, TimeBasis::HostReceived);
        assert_eq!(
            first.records[0].quality_flags,
            vec![QualityFlag::UnknownFirmware, QualityFlag::MissingTimestamp]
        );

        let dup = session
            .step(
                ConnectorEvent::DataFrame { bytes: f },
                1_735_488_000_000,
                0,
            )
            .unwrap();
        assert!(dup.records.is_empty());
        assert_eq!(dup.warnings, vec!["duplicate_record"]);

        let no_id = encode_mock_frame(
            FRAME_KIND_BODY_MASS,
            None,
            Some(1_735_488_002_000),
            700,
            None,
        );
        let no_id_out = session
            .step(
                ConnectorEvent::DataFrame { bytes: no_id },
                1_735_488_002_000,
                0,
            )
            .unwrap();
        assert_eq!(no_id_out.records[0].external_record_id, None);
        assert_eq!(no_id_out.warnings, vec!["missing_external_record_id"]);

        let disc = session
            .step(ConnectorEvent::Disconnected, 1_735_488_003_000, 0)
            .unwrap();
        assert_eq!(disc.warnings, vec!["session_disconnected"]);
        assert!(session
            .step(ConnectorEvent::Timeout, 1_735_488_004_000, 0)
            .is_err());
    }
}
