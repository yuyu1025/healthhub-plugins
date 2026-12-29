wit_bindgen::generate!({
    path: "../../wit/plugin.wit",
    world: "health-plugin",
});

use exports::healthhub::plugin::adapter::Guest;
use healthhub::plugin::host;
use healthhub::plugin::types::{
    HealthRecord, HealthUnit, MetricType, PluginError, PluginErrorCode, PluginMetadata,
    QuantitySample, SampleValue, SyncBatch, SyncCursor, Vendor,
};
use healthhub_plugin_sdk::{
    canonical_quantity, make_idempotency_key, validate_non_negative, validate_time_range,
};

struct MockVendorPlugin;

impl Guest for MockVendorPlugin {
    fn get_metadata() -> PluginMetadata {
        PluginMetadata {
            id: "mock-vendor".to_string(),
            name: "Mock Vendor (Reference)".to_string(),
            vendor_id: "custom".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            supported_read_metrics: vec![MetricType::Steps, MetricType::BodyMass],
            supported_write_metrics: vec![MetricType::Steps, MetricType::BodyMass],
            allowed_hosts: vec![],
        }
    }

    fn fetch_changes(
        metric: MetricType,
        cursor: Option<SyncCursor>,
        limit: u32,
    ) -> Result<SyncBatch, PluginError> {
        if limit == 0 {
            return Err(PluginError {
                code: PluginErrorCode::InvalidInput,
                message: "limit must be greater than 0".to_string(),
            });
        }

        // If cursor is already set, simulate "no more incremental changes".
        if cursor.is_some() {
            let now = host::now_epoch_ms();
            return Ok(SyncBatch {
                records: vec![],
                deleted_external_ids: vec![],
                next_cursor: Some(SyncCursor {
                    token: b"v1:synced".to_vec(),
                    updated_at_epoch_ms: now,
                }),
            });
        }

        let now = host::now_epoch_ms();
        let record = match metric {
            MetricType::Steps => {
                let start = now.saturating_sub(3_600_000);
                let value = 2400.0;
                HealthRecord {
                    id: make_idempotency_key(
                        "custom",
                        "steps",
                        Some("mock-step-1"),
                        &canonical_quantity(value, "count"),
                        start,
                        now,
                    ),
                    origin_vendor: Vendor::Custom,
                    external_id: Some("mock-step-1".to_string()),
                    sync_version: 1,
                    metric: MetricType::Steps,
                    value: SampleValue::Quantity(QuantitySample {
                        value,
                        unit: HealthUnit::Count,
                    }),
                    start_epoch_ms: start,
                    end_epoch_ms: now,
                    time_zone_offset_seconds: 28_800,
                    device_name: Some("HealthHub Mock Device".to_string()),
                }
            }
            MetricType::BodyMass => {
                let value = 68.5;
                HealthRecord {
                    id: make_idempotency_key(
                        "custom",
                        "bodyMass",
                        Some("mock-weight-1"),
                        &canonical_quantity(value, "kilogram"),
                        now,
                        now,
                    ),
                    origin_vendor: Vendor::Custom,
                    external_id: Some("mock-weight-1".to_string()),
                    sync_version: 1,
                    metric: MetricType::BodyMass,
                    value: SampleValue::Quantity(QuantitySample {
                        value,
                        unit: HealthUnit::Kilogram,
                    }),
                    start_epoch_ms: now,
                    end_epoch_ms: now,
                    time_zone_offset_seconds: 28_800,
                    device_name: Some("HealthHub Mock Scale".to_string()),
                }
            }
            other => {
                return Err(PluginError {
                    code: PluginErrorCode::UnsupportedMetric,
                    message: format!("mock-vendor does not support {other:?}"),
                });
            }
        };

        host::log("info", &format!("mock-vendor emitted record {}", record.id));

        Ok(SyncBatch {
            records: vec![record],
            deleted_external_ids: vec![],
            next_cursor: Some(SyncCursor {
                token: b"v1:synced".to_vec(),
                updated_at_epoch_ms: now,
            }),
        })
    }

    fn write_records(records: Vec<HealthRecord>) -> Result<u32, PluginError> {
        let mut accepted: u32 = 0;
        for record in &records {
            validate_time_range(record.start_epoch_ms, record.end_epoch_ms).map_err(|msg| {
                PluginError {
                    code: PluginErrorCode::InvalidInput,
                    message: msg.to_string(),
                }
            })?;

            match (&record.metric, &record.value) {
                (MetricType::Steps, SampleValue::Quantity(q)) if q.unit == HealthUnit::Count => {
                    validate_non_negative(q.value).map_err(|msg| PluginError {
                        code: PluginErrorCode::InvalidInput,
                        message: msg.to_string(),
                    })?;
                    accepted += 1;
                }
                (MetricType::BodyMass, SampleValue::Quantity(q))
                    if q.unit == HealthUnit::Kilogram =>
                {
                    validate_non_negative(q.value).map_err(|msg| PluginError {
                        code: PluginErrorCode::InvalidInput,
                        message: msg.to_string(),
                    })?;
                    accepted += 1;
                }
                (metric, _) => {
                    return Err(PluginError {
                        code: PluginErrorCode::UnsupportedMetric,
                        message: format!("unsupported metric or unit for {metric:?}"),
                    });
                }
            }
        }

        host::log("info", &format!("mock-vendor accepted {accepted} records"));
        Ok(accepted)
    }
}

export!(MockVendorPlugin);
