//! `wasm32-wasip2` Component guest for `healthhub:connector@0.2.0`.
//!
//! Select the bundled plugin via Cargo feature:
//! - default (`plugin-mock-device`): `healthhub_plugin_mock_device::MockDevicePlugin`
//! - `--no-default-features --features plugin-afu-fg2508wb`:
//!   `healthhub_plugin_afu_fg2508wb::AfuFg2508wbPlugin`
//!
//! Delegates directly to the exact same `healthhub_connector_core` contract and
//! plugin implementation used by `healthhub-native-bridge`.

use std::cell::RefCell;

use healthhub_connector_core as core;

#[cfg(all(feature = "plugin-mock-device", feature = "plugin-afu-fg2508wb"))]
compile_error!(
    "Enable exactly one plugin feature on healthhub-wasm-guest: `plugin-mock-device` or `plugin-afu-fg2508wb`."
);

#[cfg(not(any(feature = "plugin-mock-device", feature = "plugin-afu-fg2508wb")))]
compile_error!(
    "Enable one plugin feature on healthhub-wasm-guest: `plugin-mock-device` or `plugin-afu-fg2508wb`."
);

#[cfg(feature = "plugin-mock-device")]
use healthhub_plugin_mock_device::MockDevicePlugin as ActivePlugin;

#[cfg(feature = "plugin-afu-fg2508wb")]
use healthhub_plugin_afu_fg2508wb::AfuFg2508wbPlugin as ActivePlugin;

wit_bindgen::generate!({
    path: "../../wit/connector.wit",
    world: "health-connector",
});

use exports::healthhub::connector::connector::{
    ConnectorError, ConnectorEvent, Cursor, Guest, GuestSession, PluginManifest, ProbeInput,
    ProbeMatch, Session, StepOutput,
};
use healthhub::connector::types::{
    CharacteristicTarget, ConnectorAction, ConnectorErrorCode, HealthUnit, MetricType,
    ParsedRecord, QualityFlag, ReadResultPayload, TimeBasis, TransportKind,
};

struct ConnectorGuest;

struct ConnectorSessionResource {
    inner: RefCell<Box<dyn core::ConnectorSession>>,
}

impl Guest for ConnectorGuest {
    type Session = ConnectorSessionResource;

    fn manifest() -> PluginManifest {
        let m = core::ConnectorPlugin::manifest(&ActivePlugin);
        PluginManifest {
            id: m.id,
            plugin_version: m.plugin_version,
            interface_version: m.interface_version,
            record_version: m.record_version,
            supported_metrics: m.supported_metrics.into_iter().map(map_metric).collect(),
            transport: map_transport(m.transport),
            supports_history: m.supports_history,
            firmware_range: m.firmware_range,
        }
    }

    fn probe(input: ProbeInput) -> Vec<ProbeMatch> {
        let core_input = core::ProbeInput {
            advertised_name: input.advertised_name,
            service_uuids: input.service_uuids,
            firmware_version: input.firmware_version,
            manufacturer_data: input.manufacturer_data,
        };
        core::ConnectorPlugin::probe(&ActivePlugin, &core_input)
            .into_iter()
            .map(|m| ProbeMatch {
                plugin_id: m.plugin_id,
                confidence: m.confidence,
                reason: m.reason,
            })
            .collect()
    }
}

impl GuestSession for ConnectorSessionResource {
    fn open(
        device_key: String,
        cursor: Option<Cursor>,
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> Result<Session, ConnectorError> {
        let core_cursor = cursor.map(|c| core::Cursor {
            token: c.token,
            updated_at_epoch_ms: c.updated_at_epoch_ms,
        });
        let session = core::ConnectorPlugin::open_session(
            &ActivePlugin,
            core::SessionOpenInput {
                device_key,
                cursor: core_cursor,
                now_epoch_ms,
                tz_offset_sec,
            },
        )
        .map_err(map_error)?;
        Ok(Session::new(ConnectorSessionResource {
            inner: RefCell::new(session),
        }))
    }

    fn step(
        &self,
        event: ConnectorEvent,
        now_epoch_ms: i64,
        tz_offset_sec: i32,
    ) -> Result<StepOutput, ConnectorError> {
        let core_event = map_event(event);
        let output = self
            .inner
            .borrow_mut()
            .step(core_event, now_epoch_ms, tz_offset_sec)
            .map_err(map_error)?;
        Ok(StepOutput {
            records: output.records.into_iter().map(map_record).collect(),
            actions: output.actions.into_iter().map(map_action).collect(),
            warnings: output.warnings,
        })
    }

    fn close(&self, reason: i32) {
        self.inner.borrow_mut().close(reason);
    }
}

fn map_event(ev: ConnectorEvent) -> core::ConnectorEvent {
    match ev {
        ConnectorEvent::Connected => core::ConnectorEvent::Connected,
        ConnectorEvent::DataFrame(bytes) => core::ConnectorEvent::DataFrame { bytes },
        ConnectorEvent::ReadResult(ReadResultPayload {
            characteristic,
            bytes,
        }) => core::ConnectorEvent::ReadResult {
            characteristic,
            bytes,
        },
        ConnectorEvent::Timeout => core::ConnectorEvent::Timeout,
        ConnectorEvent::Disconnected => core::ConnectorEvent::Disconnected,
    }
}

fn map_action(action: core::ConnectorAction) -> ConnectorAction {
    match action {
        core::ConnectorAction::Subscribe {
            service,
            characteristic,
        } => ConnectorAction::Subscribe(CharacteristicTarget {
            service,
            characteristic,
        }),
        core::ConnectorAction::Read {
            service,
            characteristic,
        } => ConnectorAction::Read(CharacteristicTarget {
            service,
            characteristic,
        }),
        core::ConnectorAction::ScheduleTimeout { millis } => {
            ConnectorAction::ScheduleTimeout(millis)
        }
    }
}

fn map_record(r: core::ParsedRecord) -> ParsedRecord {
    ParsedRecord {
        external_record_id: r.external_record_id,
        device_key: r.device_key,
        metric: map_metric(r.metric),
        value: r.value,
        unit: map_unit(r.unit),
        observed_at_epoch_ms: r.observed_at_epoch_ms,
        time_basis: map_time_basis(r.time_basis),
        tz_offset_seconds: r.tz_offset_seconds,
        device_user_slot: r.device_user_slot,
        quality_flags: r.quality_flags.into_iter().map(map_quality_flag).collect(),
    }
}

fn map_metric(m: core::MetricType) -> MetricType {
    match m {
        core::MetricType::Steps => MetricType::Steps,
        core::MetricType::ActiveEnergyBurned => MetricType::ActiveEnergyBurned,
        core::MetricType::DistanceWalkingRunning => MetricType::DistanceWalkingRunning,
        core::MetricType::HeartRate => MetricType::HeartRate,
        core::MetricType::RestingHeartRate => MetricType::RestingHeartRate,
        core::MetricType::HeartRateVariabilitySdnn => MetricType::HeartRateVariabilitySdnn,
        core::MetricType::BloodOxygen => MetricType::BloodOxygen,
        core::MetricType::BodyMass => MetricType::BodyMass,
        core::MetricType::BodyFatPercentage => MetricType::BodyFatPercentage,
        core::MetricType::SleepAnalysis => MetricType::SleepAnalysis,
        core::MetricType::Workout => MetricType::Workout,
        core::MetricType::BloodGlucose => MetricType::BloodGlucose,
    }
}

fn map_unit(u: core::HealthUnit) -> HealthUnit {
    match u {
        core::HealthUnit::Count => HealthUnit::Count,
        core::HealthUnit::Kilocalorie => HealthUnit::Kilocalorie,
        core::HealthUnit::Meter => HealthUnit::Meter,
        core::HealthUnit::BeatsPerMinute => HealthUnit::BeatsPerMinute,
        core::HealthUnit::Millisecond => HealthUnit::Millisecond,
        core::HealthUnit::Percent => HealthUnit::Percent,
        core::HealthUnit::Kilogram => HealthUnit::Kilogram,
        core::HealthUnit::MillimolesPerLiter => HealthUnit::MillimolesPerLiter,
        core::HealthUnit::MilligramsPerDeciliter => HealthUnit::MilligramsPerDeciliter,
    }
}

fn map_time_basis(tb: core::TimeBasis) -> TimeBasis {
    match tb {
        core::TimeBasis::DeviceClock => TimeBasis::DeviceClock,
        core::TimeBasis::HostReceived => TimeBasis::HostReceived,
    }
}

fn map_quality_flag(f: core::QualityFlag) -> QualityFlag {
    match f {
        core::QualityFlag::Unverified => QualityFlag::Unverified,
        core::QualityFlag::UnknownFirmware => QualityFlag::UnknownFirmware,
        core::QualityFlag::MissingTimestamp => QualityFlag::MissingTimestamp,
        core::QualityFlag::MissingUnit => QualityFlag::MissingUnit,
        core::QualityFlag::OutOfRange => QualityFlag::OutOfRange,
    }
}

fn map_transport(t: core::TransportKind) -> TransportKind {
    match t {
        core::TransportKind::Ble => TransportKind::Ble,
        core::TransportKind::FileImport => TransportKind::FileImport,
        core::TransportKind::Mock => TransportKind::Mock,
    }
}

fn map_error(err: core::ConnectorError) -> ConnectorError {
    let code = match err.code {
        core::ConnectorErrorCode::InvalidInput => ConnectorErrorCode::InvalidInput,
        core::ConnectorErrorCode::InvalidFrame => ConnectorErrorCode::InvalidFrame,
        core::ConnectorErrorCode::UnsupportedDevice => ConnectorErrorCode::UnsupportedDevice,
        core::ConnectorErrorCode::SessionClosed => ConnectorErrorCode::SessionClosed,
        core::ConnectorErrorCode::InternalError => ConnectorErrorCode::InternalError,
    };
    ConnectorError {
        code,
        message: err.message,
    }
}

export!(ConnectorGuest);
