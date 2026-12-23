//! `tracing` / `tracing-subscriber` initialisation helper.
//!
//! Called once at startup to install a tracing subscriber. Supports
//! `text` and `json` formats. OpenTelemetry OTLP export is enabled by
//! the `otel` feature and auto-activates when
//! `OTEL_EXPORTER_OTLP_ENDPOINT` is set.

#[cfg(feature = "otel")]
use anyhow::Context;
use anyhow::{anyhow, Result};
use tracing_subscriber::{fmt, EnvFilter};

/// Install a `tracing` subscriber for the running process.
///
/// # Errors
///
/// Returns an error if the process already has a subscriber or a `log`
/// logger, for example because the app that calls `impresspress_server::run`
/// has installed its own; or if the optional OTLP exporter (enabled via the
/// `otel` feature + `OTEL_EXPORTER_OTLP_ENDPOINT`) fails to construct.
pub fn init_tracing(log_format: &str) -> Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,wafer=debug,impresspress=debug"));

    #[cfg(feature = "otel")]
    {
        if std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").is_ok() {
            init_tracing_with_otel(log_format, filter)?;
            return Ok(());
        }
    }

    let installed = if log_format == "json" {
        fmt()
            .json()
            .with_env_filter(filter)
            .with_target(true)
            .with_thread_ids(false)
            .try_init()
    } else {
        fmt()
            .with_env_filter(filter)
            .with_target(true)
            .with_thread_ids(false)
            .try_init()
    };
    installed.map_err(|e| anyhow!(e))
}

#[cfg(feature = "otel")]
fn init_tracing_with_otel(log_format: &str, filter: EnvFilter) -> Result<()> {
    use opentelemetry::trace::TracerProvider;
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Layer};

    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .build()
        .context("create OTLP span exporter")?;

    let service_name = std::env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| "impresspress".into());
    let provider = opentelemetry_sdk::trace::TracerProvider::builder()
        .with_batch_exporter(exporter, opentelemetry_sdk::runtime::Tokio)
        .with_resource(opentelemetry_sdk::Resource::new(vec![
            opentelemetry::KeyValue::new("service.name", service_name),
        ]))
        .build();

    let tracer = provider.tracer("impresspress");
    let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer);

    let fmt_layer: Box<dyn Layer<_> + Send + Sync> = if log_format == "json" {
        Box::new(fmt::layer().json().with_target(true).with_thread_ids(false))
    } else {
        Box::new(fmt::layer().with_target(true).with_thread_ids(false))
    };

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .with(otel_layer)
        .try_init()?;

    tracing::info!("OpenTelemetry tracing enabled");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::init_tracing;

    /// An app that has installed its own subscriber gets an error it can act
    /// on, for either format.
    #[test]
    fn a_second_subscriber_is_an_error() {
        // Fails when there is one already, which serves as well.
        let _ =
            tracing::subscriber::set_global_default(tracing::subscriber::NoSubscriber::default());
        for format in ["text", "json"] {
            assert!(init_tracing(format).is_err(), "{format}");
        }
    }
}
