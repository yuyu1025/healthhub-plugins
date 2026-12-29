//! Ant AFU × Welland A1 (`FG2508WB`) weight-only connector plugin.
//!
//! Protocol specification reference:
//! - Independently implemented in pure Rust (`MIT OR Apache-2.0`) based on the
//!   public protocol documentation from `geek5nan/smart-scale-ha` (MIT License).
//! - Weight-only (`bodyMass`, `kilogram`): ZERO BLE Write actions, ZERO body-fat
//!   impedance calculation, ZERO closed-source `.so` binaries, and ZERO GPL or
//!   unlicensed code.
//!
//! Security & privacy notes:
//! - `0xD5` live weight frames carry no device clock and no sequence number, so
//!   every emitted record strictly sets `external_record_id = None`,
//!   `time_basis = HostReceived`, and includes `QualityFlag::MissingTimestamp`
//!   (forcing manual attribution/confirmation and blocking auto-sync on host).
//! - `0xD8` stored history frames replayed on connect are strictly ignored so
//!   old weigh-ins are never misattributed as new measurements.
//! - Warning strings never include raw measurement values or device identifiers.

use healthhub_connector_core::{
    validate_measurement, ConnectorAction, ConnectorError, ConnectorErrorCode, ConnectorEvent,
    ConnectorPlugin, ConnectorSession, HealthUnit, MetricType, ParsedRecord, PluginManifest,
    ProbeInput, ProbeMatch, QualityFlag, SessionOpenInput, StepOutput, TimeBasis, TransportKind,
    INTERFACE_VERSION,
};

pub const PLUGIN_ID: &str = "afu-fg2508wb";
pub const PLUGIN_VERSION: &str = "0.2.0";
pub const RECORD_VERSION: u32 = 1;
pub const FIRMWARE_RANGE: &str = "FG2508WB";

pub const SERVICE_UUID: &str = "0000ffb0-0000-1000-8000-00805f9b34fb";
pub const NOTIFY_CHAR_UUID: &str = "0000ffb2-0000-1000-8000-00805f9b34fb";

pub const EXACT_ADVERTISED_NAME: &str = "AFU-WL-TZ-A1";
pub const ADVERTISED_NAME_PREFIX: &str = "AFU-WL";

/// Apple iBeacon prefix (`0x02 0x15`) + 16-byte FG2508WB proximity UUID
/// (`c5b80ae6-fb16-4573-8608-dfc5f4f07422`).
///
/// NOTE: On iOS, CoreBluetooth strips Apple `0x004C` iBeacon manufacturer data
/// from scan advertisements, so this match path is primarily for non-iOS hosts
/// and deterministic replay tests.
pub const IBEACON_PREFIX: [u8; 2] = [0x02, 0x15];
pub const IBEACON_UUID: [u8; 16] = [
    0xc5, 0xb8, 0x0a, 0xe6, 0xfb, 0x16, 0x45, 0x73, 0x86, 0x08, 0xdf, 0xc5, 0xf4, 0xf0, 0x74, 0x22,
];

pub const FRAME_LEN: usize = 20;
pub const FRAME_MAGIC: u8 = 0xAC;
pub const FRAME_KIND_LIVE_WEIGHT: u8 = 0xD5;
pub const FRAME_KIND_IMPEDANCE: u8 = 0xD6;
pub const FRAME_KIND_STORED_HISTORY: u8 = 0xD8;

/// Rated measurement range printed on the FG2508WB nameplate (kg).
pub const MIN_WEIGHT_KG: f64 = 5.0;
pub const MAX_WEIGHT_KG: f64 = 180.0;

#[derive(Debug, Default, Clone, Copy)]
pub struct AfuFg2508wbPlugin;

fn contains_ibeacon_marker(data: &[u8]) -> bool {
    let mut needle = [0u8; 18];
    needle[..2].copy_from_slice(&IBEACON_PREFIX);
    needle[2..].copy_from_slice(&IBEACON_UUID);
    data.windows(needle.len()).any(|w| w == needle)
}

impl ConnectorPlugin for AfuFg2508wbPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.to_string(),
            plugin_version: PLUGIN_VERSION.to_string(),
            interface_version: INTERFACE_VERSION.to_string(),
            record_version: RECORD_VERSION,
            supported_metrics: vec![MetricType::BodyMass],
            transport: TransportKind::Ble,
            supports_history: false,
            firmware_range: FIRMWARE_RANGE.to_string(),
        }
    }

    fn probe(&self, input: &ProbeInput) -> Vec<ProbeMatch> {
        let has_service = input
            .service_uuids
            .iter()
            .any(|u| u.eq_ignore_ascii_case(SERVICE_UUID));
        let adv_name = input.advertised_name.as_deref().map(str::trim);
        let has_exact_name = adv_name == Some(EXACT_ADVERTISED_NAME);
        let has_name_prefix = adv_name
            .map(|n| n.starts_with(ADVERTISED_NAME_PREFIX))
            .unwrap_or(false);
        let has_ibeacon = contains_ibeacon_marker(&input.manufacturer_data);

        if has_service && has_name_prefix {
            vec![ProbeMatch {
                plugin_id: PLUGIN_ID.to_string(),
                confidence: 0.95,
                reason: "matched 0xFFB0 service and AFU-WL advertisement name".to_string(),
            }]
        } else if has_ibeacon {
            // Non-iOS / replay path only (iOS CoreBluetooth strips 0x004C iBeacon mfg data).
            vec![ProbeMatch {
                plugin_id: PLUGIN_ID.to_string(),
                confidence: 0.9,
                reason: "matched FG2508WB iBeacon UUID (non-iOS/replay path)".to_string(),
            }]
        } else if has_exact_name {
            // Name-only match is never auto-bound; host must require user confirmation.
            vec![ProbeMatch {
                plugin_id: PLUGIN_ID.to_string(),
                confidence: 0.6,
                reason: "matched AFU-WL-TZ-A1 name only; requires user confirmation".to_string(),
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

        Ok(Box::new(AfuFg2508wbSession {
            device_key: input.device_key,
            last_locked_grams: None,
            last_battery_percent: None,
            closed: false,
            close_reason: None,
        }))
    }
}

pub struct AfuFg2508wbSession {
    device_key: String,
    last_locked_grams: Option<u32>,
    last_battery_percent: Option<u8>,
    closed: bool,
    close_reason: Option<i32>,
}

impl AfuFg2508wbSession {
    pub fn last_battery_percent(&self) -> Option<u8> {
        self.last_battery_percent
    }

    fn extract_battery(bytes: &[u8]) -> Option<u8> {
        match bytes[6] {
            1 => Some(bytes[8] & 0x7F),
            2 => Some(bytes[11] & 0x7F),
            _ => None,
        }
    }

    fn verify_checksum(bytes: &[u8]) -> bool {
        let sum: u32 = bytes[2..19].iter().map(|b| u32::from(*b)).sum();
        (sum & 0x1F) == u32::from(bytes[19] & 0x1F)
    }

    fn handle_notification(
        &mut self,
        bytes: &[u8],
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> StepOutput {
        if bytes.len() != FRAME_LEN {
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["invalid_frame_length".to_string()],
            };
        }
        if bytes[0] != FRAME_MAGIC || (bytes[1] & 0x80) != 0 {
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["invalid_frame_header".to_string()],
            };
        }
        if !Self::verify_checksum(bytes) {
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["invalid_frame_checksum".to_string()],
            };
        }

        match bytes[18] {
            FRAME_KIND_LIVE_WEIGHT => self.handle_live_weight(bytes, now_epoch_ms, tz_offset_sec),
            FRAME_KIND_STORED_HISTORY => StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["ignored_stored_history_frame".to_string()],
            },
            FRAME_KIND_IMPEDANCE => StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["ignored_impedance_frame".to_string()],
            },
            _ => StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["unknown_frame_kind".to_string()],
            },
        }
    }

    fn handle_live_weight(
        &mut self,
        bytes: &[u8],
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> StepOutput {
        if let Some(battery) = Self::extract_battery(bytes) {
            self.last_battery_percent = Some(battery);
        }

        let word = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
        let grams = word & 0x3FFFF;
        let locked = (word & (1u32 << 31)) != 0;

        if !locked || grams == 0 {
            self.last_locked_grams = None;
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: Vec::new(),
            };
        }

        if self.last_locked_grams == Some(grams) {
            return StepOutput {
                records: Vec::new(),
                actions: Vec::new(),
                warnings: vec!["duplicate_locked_weight".to_string()],
            };
        }

        self.last_locked_grams = Some(grams);
        let value_kg = f64::from(grams) / 1000.0;

        // Fail-closed: 0xD5 carries neither device clock nor sequence number.
        let mut quality_flags = vec![QualityFlag::MissingTimestamp];
        let mut warnings = vec!["missing_external_record_id".to_string()];

        if validate_measurement(value_kg).is_err()
            || value_kg < MIN_WEIGHT_KG
            || value_kg > MAX_WEIGHT_KG
        {
            quality_flags.push(QualityFlag::OutOfRange);
            warnings.push("out_of_range".to_string());
        }

        StepOutput {
            records: vec![ParsedRecord {
                external_record_id: None,
                device_key: self.device_key.clone(),
                metric: MetricType::BodyMass,
                value: value_kg,
                unit: HealthUnit::Kilogram,
                observed_at_epoch_ms: Some(now_epoch_ms),
                time_basis: TimeBasis::HostReceived,
                tz_offset_seconds: tz_offset_sec,
                device_user_slot: None,
                quality_flags,
            }],
            actions: Vec::new(),
            warnings,
        }
    }
}

impl ConnectorSession for AfuFg2508wbSession {
    fn step(
        &mut self,
        event: ConnectorEvent,
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> Result<StepOutput, ConnectorError> {
        if self.closed {
            return Err(ConnectorError::new(
                ConnectorErrorCode::SessionClosed,
                "afu-fg2508wb session is already closed",
            ));
        }

        match event {
            ConnectorEvent::Connected => Ok(StepOutput {
                records: Vec::new(),
                // Weight-only mode: strictly subscribe only, zero BLE Write actions.
                actions: vec![ConnectorAction::Subscribe {
                    service: SERVICE_UUID.to_string(),
                    characteristic: NOTIFY_CHAR_UUID.to_string(),
                }],
                warnings: Vec::new(),
            }),
            ConnectorEvent::DataFrame { bytes } => {
                Ok(self.handle_notification(&bytes, now_epoch_ms, tz_offset_sec))
            }
            ConnectorEvent::ReadResult {
                characteristic,
                bytes,
            } => {
                if characteristic.eq_ignore_ascii_case(NOTIFY_CHAR_UUID) {
                    Ok(self.handle_notification(&bytes, now_epoch_ms, tz_offset_sec))
                } else {
                    Ok(StepOutput {
                        records: Vec::new(),
                        actions: Vec::new(),
                        warnings: vec!["unexpected_characteristic".to_string()],
                    })
                }
            }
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

/// Computes the 5-bit checksum byte expected in `bytes[19]`.
pub fn compute_checksum(payload: &[u8; 17]) -> u8 {
    let sum: u32 = payload.iter().map(|b| u32::from(*b)).sum();
    (sum & 0x1F) as u8
}

/// Builds a valid 20-byte FG2508WB notification frame for unit tests.
pub fn encode_frame(kind: u8, word: u32, mode: u8, battery_opt: Option<u8>) -> Vec<u8> {
    let mut frame = [0u8; FRAME_LEN];
    frame[0] = FRAME_MAGIC;
    frame[1] = 0x00;
    frame[2..6].copy_from_slice(&word.to_be_bytes());
    frame[6] = mode;
    if let Some(battery) = battery_opt {
        match mode {
            1 => frame[8] = battery & 0x7F,
            2 => frame[11] = battery & 0x7F,
            _ => {}
        }
    }
    frame[18] = kind;
    let payload: [u8; 17] = frame[2..19].try_into().unwrap();
    frame[19] = compute_checksum(&payload);
    frame.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_session() -> Box<dyn ConnectorSession> {
        AfuFg2508wbPlugin
            .open_session(SessionOpenInput {
                device_key: "afu-test-1".to_string(),
                cursor: None,
                now_epoch_ms: 1_735_488_000_000,
                tz_offset_sec: 28_800,
            })
            .unwrap()
    }

    #[test]
    fn probe_confidence_levels_and_non_matching() {
        let plugin = AfuFg2508wbPlugin;

        // Service + AFU-WL name -> 0.95
        let m1 = plugin.probe(&ProbeInput {
            advertised_name: Some("AFU-WL-TZ-A1".to_string()),
            service_uuids: vec![SERVICE_UUID.to_uppercase()],
            firmware_version: None,
            manufacturer_data: vec![],
        });
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].confidence, 0.95);

        // Name-only exact -> 0.6 (requires user confirmation)
        let m2 = plugin.probe(&ProbeInput {
            advertised_name: Some("AFU-WL-TZ-A1".to_string()),
            service_uuids: vec![],
            firmware_version: None,
            manufacturer_data: vec![],
        });
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].confidence, 0.6);

        // Fuzzy name alone -> no match
        let m3 = plugin.probe(&ProbeInput {
            advertised_name: Some("AFU-UNKNOWN".to_string()),
            service_uuids: vec![],
            firmware_version: None,
            manufacturer_data: vec![],
        });
        assert!(m3.is_empty());

        // Apple iBeacon UUID (non-iOS/replay path) -> 0.9
        let mut mfg = vec![0x4c, 0x00, 0x02, 0x15];
        mfg.extend_from_slice(&IBEACON_UUID);
        let m4 = plugin.probe(&ProbeInput {
            advertised_name: None,
            service_uuids: vec![],
            firmware_version: None,
            manufacturer_data: mfg,
        });
        assert_eq!(m4.len(), 1);
        assert_eq!(m4[0].confidence, 0.9);
    }

    #[test]
    fn connected_emits_only_subscribe_no_write() {
        let mut s = open_session();
        let out = s
            .step(ConnectorEvent::Connected, 1_735_488_000_000, 28_800)
            .unwrap();
        assert_eq!(
            out.actions,
            vec![ConnectorAction::Subscribe {
                service: SERVICE_UUID.to_string(),
                characteristic: NOTIFY_CHAR_UUID.to_string(),
            }]
        );
    }

    #[test]
    fn live_weight_dedup_unload_and_battery() {
        let mut s = open_session();
        let stored = encode_frame(FRAME_KIND_STORED_HISTORY, (1 << 31) | 65_000, 1, Some(80));
        let out0 = s
            .step(ConnectorEvent::DataFrame { bytes: stored }, 1_000, 28_800)
            .unwrap();
        assert!(out0.records.is_empty());
        assert_eq!(out0.warnings, vec!["ignored_stored_history_frame"]);

        // Unstable -> no record
        let unstable = encode_frame(FRAME_KIND_LIVE_WEIGHT, 68_500, 1, Some(85));
        let out1 = s
            .step(ConnectorEvent::DataFrame { bytes: unstable }, 1_100, 28_800)
            .unwrap();
        assert!(out1.records.is_empty());
        assert!(out1.warnings.is_empty());

        // Locked -> emits 1 record with external_record_id = None, HostReceived, MissingTimestamp
        let locked = encode_frame(FRAME_KIND_LIVE_WEIGHT, (1 << 31) | 68_500, 1, Some(85));
        let out2 = s
            .step(
                ConnectorEvent::DataFrame {
                    bytes: locked.clone(),
                },
                1_200,
                28_800,
            )
            .unwrap();
        assert_eq!(out2.records.len(), 1);
        assert_eq!(out2.records[0].external_record_id, None);
        assert_eq!(out2.records[0].value, 68.5);
        assert_eq!(out2.records[0].time_basis, TimeBasis::HostReceived);
        assert_eq!(out2.records[0].observed_at_epoch_ms, Some(1_200));
        assert_eq!(
            out2.records[0].quality_flags,
            vec![QualityFlag::MissingTimestamp]
        );

        // Repeat locked -> deduplicated within session
        let out3 = s
            .step(ConnectorEvent::DataFrame { bytes: locked.clone() }, 1_300, 28_800)
            .unwrap();
        assert!(out3.records.is_empty());
        assert_eq!(out3.warnings, vec!["duplicate_locked_weight"]);

        // Unload -> resets lock
        let unload = encode_frame(FRAME_KIND_LIVE_WEIGHT, 0, 2, Some(84));
        let out4 = s
            .step(ConnectorEvent::DataFrame { bytes: unload }, 1_400, 28_800)
            .unwrap();
        assert!(out4.records.is_empty());

        // Locked again -> emits new record
        let out5 = s
            .step(ConnectorEvent::DataFrame { bytes: locked }, 1_500, 28_800)
            .unwrap();
        assert_eq!(out5.records.len(), 1);
    }

    #[test]
    fn checksum_header_length_impedance_and_range() {
        let mut s = open_session();
        let mut bad_cs = encode_frame(FRAME_KIND_LIVE_WEIGHT, (1 << 31) | 68_500, 0, None);
        bad_cs[19] ^= 0x01;
        assert_eq!(
            s.step(ConnectorEvent::DataFrame { bytes: bad_cs }, 1_000, 0)
                .unwrap()
                .warnings,
            vec!["invalid_frame_checksum"]
        );

        let imp = encode_frame(FRAME_KIND_IMPEDANCE, 500, 0, None);
        assert_eq!(
            s.step(ConnectorEvent::DataFrame { bytes: imp }, 1_000, 0)
                .unwrap()
                .warnings,
            vec!["ignored_impedance_frame"]
        );

        let low = encode_frame(FRAME_KIND_LIVE_WEIGHT, (1 << 31) | 3_500, 0, None);
        let out_low = s
            .step(ConnectorEvent::DataFrame { bytes: low }, 1_000, 0)
            .unwrap();
        assert_eq!(
            out_low.records[0].quality_flags,
            vec![QualityFlag::MissingTimestamp, QualityFlag::OutOfRange]
        );
    }
}
