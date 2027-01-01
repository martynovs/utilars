//! Structured `tracing` subscriber setup with optional OpenTelemetry OTLP export.

use anyhow::Result;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_otlp::WithExportConfig as _;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::EnvFilter;

use crate::config::LogFormat;

/// Holds the optional OpenTelemetry tracer provider so spans are flushed on drop.
pub struct TelemetryGuard {
    provider: Option<SdkTracerProvider>,
}

impl TelemetryGuard {
    /// Returns `true` when an OTLP tracer provider was initialized.
    pub const fn has_provider(&self) -> bool {
        self.provider.is_some()
    }
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.provider.take() {
            drop(provider.shutdown());
        }
    }
}

/// Initialize structured tracing (`pretty` or `json`) and optional OTLP span export.
///
/// Uses `try_init()` so calling this multiple times (e.g. in tests) does not panic.
pub fn init(format: LogFormat, otlp_endpoint: Option<&str>) -> Result<TelemetryGuard> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("utila_mock=info,tower_http=info"));

    let (provider, otel_layer) = if let Some(endpoint) = otlp_endpoint.filter(|s| !s.is_empty()) {
        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .with_endpoint(endpoint)
            .build()?;
        let provider = SdkTracerProvider::builder()
            .with_batch_exporter(exporter)
            .build();
        let tracer = provider.tracer("utila-mock");
        let layer = tracing_opentelemetry::layer().with_tracer(tracer);
        (Some(provider), Some(layer))
    } else {
        (None, None)
    };

    match format {
        LogFormat::Pretty => {
            drop(
                tracing_subscriber::registry()
                    .with(filter)
                    .with(otel_layer)
                    .with(tracing_subscriber::fmt::layer())
                    .try_init(),
            );
        }
        LogFormat::Json => {
            drop(
                tracing_subscriber::registry()
                    .with(filter)
                    .with(otel_layer)
                    .with(tracing_subscriber::fmt::layer().json())
                    .try_init(),
            );
        }
    }

    Ok(TelemetryGuard { provider })
}
