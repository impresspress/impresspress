//! HTTP listener registration + graceful-shutdown helpers for native
//! WAFER apps.
//!
//! The shape is deliberately two-phase: `register_http_listener` attaches
//! the `wafer-run/http-listener` block before start; `serve_until_shutdown`
//! awaits a ctrl-c / SIGTERM signal and shuts the runtime down. Splitting
//! them lets the consumer boot the runtime (seal, `Init`, the `Start`
//! lifecycle that opens the port, `bind_all`) between the two.

use std::{
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::{Context, Result};
// Force linker inclusion of wafer-block-http-listener so its
// register_static_block! entry lands in STATIC_BLOCK_REGISTRATIONS.
wafer_block::use_static_blocks!(wafer_block_http_listener);
use ipnet::IpNet;
use wafer_run::{Message, Wafer};

use crate::env::{ListenerEnv, TRUSTED_PROXIES_VAR};

/// Register the `wafer-run/http-listener` block on `wafer` and configure
/// it to bind `listen_addr`, dispatch through `flow_id`, and apply the
/// settings `listener` holds. Must be called before `wafer.start()`.
///
/// `flow_id` is the flow the listener hands requests to (e.g. `"site-main"`
/// for impresspress, but downstream consumers of this library pick their
/// own flow name).
pub fn register_http_listener(
    wafer: &mut Wafer,
    listen_addr: &str,
    flow_id: &str,
    listener: &ListenerEnv,
) {
    // wafer-run/http-listener self-registers via register_static_block! in
    // wafer-block-http-listener. The `use_static_blocks!` above ensures the
    // linker includes its .o file. We only need to set the block config here.
    wafer.add_block_config(
        "wafer-run/http-listener",
        listener_config(listen_addr, flow_id, listener),
    );
    name_an_untrusted_proxy(wafer, listener);
}

/// Log once, at the first request that shows it, that requests come through a
/// proxy the listener does not trust: it takes the proxy's address for that of
/// every visitor, so they share each limit per visitor.
///
/// Anybody can send the header, so the line does not say that it is a proxy.
fn name_an_untrusted_proxy(wafer: &mut Wafer, listener: &ListenerEnv) {
    let trusted = trusted_proxies(listener.trusted_proxies.as_deref().unwrap_or_default());
    let said = AtomicBool::new(false);
    wafer.hooks.on_flow_start(move |_flow_id, msg| {
        if said.load(Ordering::Relaxed) {
            return;
        }
        let Some(address) = untrusted_sender(msg, &trusted) else {
            return;
        };
        if !said.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "a request with X-Forwarded-For came from {address}, which \
                 {TRUSTED_PROXIES_VAR} does not name. If that is your proxy, name it there: \
                 until then all visitors behind it count as one"
            );
        }
    });
}

/// The entries of the setting. The listener refuses to start with one that is
/// neither an address nor a range, so none is lost here.
fn trusted_proxies(setting: &str) -> Vec<IpNet> {
    let entry = |entry: &str| match entry.parse::<IpAddr>() {
        Ok(address) => Some(IpNet::from(address.to_canonical())),
        Err(_) => entry.parse().ok(),
    };
    setting
        .split(',')
        .map(str::trim)
        .filter_map(entry)
        .collect()
}

/// The address `msg` came from, if it carries `X-Forwarded-For` and the
/// listener did not trust that address to send it.
///
/// The message has the visitor's address: the sender's own, or, where the
/// listener trusts somebody, the one it took from a trusted sender's header.
/// So with a setting that names other proxies, an untrusted sender whose own
/// address is in the header cannot be told from a visitor behind a trusted one,
/// and is not named.
fn untrusted_sender(msg: &Message, trusted: &[IpNet]) -> Option<IpAddr> {
    let forwarded_for = msg.header("x-forwarded-for");
    if forwarded_for.is_empty() {
        return None;
    }
    let visitor: IpAddr = msg.remote_addr().parse().ok()?;
    let is_visitor = |entry: &str| {
        let entry = entry.trim().parse::<IpAddr>();
        entry.is_ok_and(|address| address.to_canonical() == visitor)
    };
    let is_from_the_header = !trusted.is_empty() && forwarded_for.split(',').any(is_visitor);
    let is_trusted = trusted.iter().any(|range| range.contains(&visitor));
    (!is_from_the_header && !is_trusted).then_some(visitor)
}

/// The listener's block config: `flow`, `listen`, and only the settings the
/// operator set, so every unset one keeps the listener's own default.
fn listener_config(listen_addr: &str, flow_id: &str, listener: &ListenerEnv) -> serde_json::Value {
    let mut config = serde_json::json!({ "flow": flow_id, "listen": listen_addr });
    for (key, value) in listener.set() {
        config[key] = serde_json::Value::String(value.to_string());
    }
    config
}

/// Await a graceful-shutdown signal (ctrl-c or SIGTERM on Unix), then call
/// `wafer.shutdown().await`. Returns after the shutdown completes.
///
/// `ready` runs once the signals are caught: a server that says there that it
/// is open is not cut off by a signal sent on reading it.
///
/// # Errors
///
/// Returns an error if a signal handler fails to install — that surfaces
/// as a recoverable boot failure rather than a panic, so the caller can
/// shut down cleanly instead of leaving an unkillable process behind.
pub async fn serve_until_shutdown(wafer: &Arc<Wafer>, ready: impl FnOnce()) -> Result<()> {
    shutdown_signal(ready).await?;
    wafer.shutdown().await;
    Ok(())
}

async fn shutdown_signal(ready: impl FnOnce()) -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).context("install SIGTERM handler")?;
        let mut sigint = signal(SignalKind::interrupt()).context("install Ctrl+C handler")?;
        ready();
        tokio::select! {
            _ = sigint.recv() => {
                tracing::info!("received Ctrl+C — shutting down");
            }
            _ = sigterm.recv() => {
                tracing::info!("received SIGTERM — shutting down");
            }
        }
    }

    #[cfg(not(unix))]
    {
        let mut ctrl_c = tokio::signal::windows::ctrl_c().context("install Ctrl+C handler")?;
        ready();
        ctrl_c.recv().await;
        tracing::info!("received Ctrl+C — shutting down");
    }

    Ok(())
}
