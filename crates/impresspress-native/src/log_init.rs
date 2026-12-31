//! `tracing` / `tracing-subscriber` initialisation helper.
//!
//! Called once at startup to install a tracing subscriber. Supports
//! `text` and `json` formats. OpenTelemetry OTLP export is enabled by
//! the `otel` feature and auto-activates when
//! `OTEL_EXPORTER_OTLP_ENDPOINT` is set.

use std::io::{self, IsTerminal, Write};

#[cfg(feature = "otel")]
use anyhow::Context;
use anyhow::Result;
use tracing::Subscriber;
use tracing_subscriber::{
    fmt, layer::SubscriberExt, registry::LookupSpan, util::SubscriberInitExt, EnvFilter, Layer,
};

use crate::env_value;

/// [`init_tracing_with_default`], with `info` and above unless `RUST_LOG` says
/// otherwise.
///
/// # Errors
///
/// As there.
pub fn init_tracing(log_format: &str) -> Result<()> {
    init_tracing_with_default(log_format, "info")
}

/// Install a `tracing` subscriber for the running process. `RUST_LOG` says
/// what is logged; unset, or when it cannot be parsed, `default_filter` does,
/// which is written the same way. The lines go to standard output, in colour
/// only where that is a terminal and `NO_COLOR` is not set.
///
/// # Errors
///
/// Returns an error if the process already has a subscriber or a `log`
/// logger, for example because the app that calls `impresspress_server::run`
/// has installed its own; if a variable read here is not text
/// ([`env_value`]); or if the optional OTLP exporter (enabled via the `otel`
/// feature + `OTEL_EXPORTER_OTLP_ENDPOINT`) fails to construct.
pub fn init_tracing_with_default(log_format: &str, default_filter: &str) -> Result<()> {
    let filter = env_value(EnvFilter::DEFAULT_ENV)?
        .and_then(|directives| EnvFilter::try_new(directives).ok())
        .unwrap_or_else(|| EnvFilter::new(default_filter));

    #[cfg(feature = "otel")]
    {
        if env_value("OTEL_EXPORTER_OTLP_ENDPOINT")?.is_some() {
            init_tracing_with_otel(log_format, filter)?;
            return Ok(());
        }
    }

    tracing_subscriber::registry()
        .with(filter)
        .with(stdout_layer(log_format))
        .try_init()?;
    Ok(())
}

/// Standard output, for the log. A line that cannot be written there is lost,
/// and standard error says so. When nobody reads that either, the server goes
/// on; the layer itself would say it with `eprintln!`, which panics then.
struct LogOutput;

impl Write for LogOutput {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if let Err(e) = io::stdout().write_all(line) {
            let _ = writeln!(io::stderr(), "Unable to write an event to the log: {e}");
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

/// The layer that writes the log to [`LogOutput`].
fn stdout_layer<S>(log_format: &str) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    let mut layer = fmt::layer()
        .with_target(true)
        .with_thread_ids(false)
        .with_writer(|| LogOutput)
        .log_internal_errors(true);
    // Only ever switched off here: the layer itself starts without colours
    // when `NO_COLOR` is set, and `with_ansi(true)` would override that.
    if !std::io::stdout().is_terminal() {
        layer.set_ansi(false);
    }
    if log_format == "json" {
        Box::new(layer.json())
    } else {
        Box::new(layer)
    }
}

#[cfg(feature = "otel")]
fn init_tracing_with_otel(log_format: &str, filter: EnvFilter) -> Result<()> {
    use opentelemetry::trace::TracerProvider;

    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .build()
        .context("create OTLP span exporter")?;

    let service_name = env_value("OTEL_SERVICE_NAME")?.unwrap_or_else(|| "impresspress".into());
    let provider = opentelemetry_sdk::trace::TracerProvider::builder()
        .with_batch_exporter(exporter, opentelemetry_sdk::runtime::Tokio)
        .with_resource(opentelemetry_sdk::Resource::new(vec![
            opentelemetry::KeyValue::new("service.name", service_name),
        ]))
        .build();

    let tracer = provider.tracer("impresspress");
    let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer);

    tracing_subscriber::registry()
        .with(filter)
        .with(stdout_layer(log_format))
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
