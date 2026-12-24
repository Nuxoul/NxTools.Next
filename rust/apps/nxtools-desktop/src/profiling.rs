//! Optional runtime profiling integration (Tracy Profiler + GPUI built-in HangMonitor).
//!
//! All hooks compile to no-ops unless enabled explicitly with `--features profiling`
//! (or individually `--features profiling-tracy` / `--features gpui-profiler`).

#[cfg(feature = "gpui-profiler")]
use std::io::Write as _;
#[cfg(feature = "gpui-profiler")]
use std::time::{Duration, Instant};

#[cfg(feature = "profiling-tracy")]
pub(crate) fn init_tracy() {
    let _ = tracy_client::Client::start();
}

#[cfg(not(feature = "profiling-tracy"))]
pub(crate) fn init_tracy() {}

#[cfg(feature = "profiling-tracy")]
pub(crate) fn frame_mark() {
    tracy_client::frame_mark();
}

#[cfg(not(feature = "profiling-tracy"))]
pub(crate) fn frame_mark() {}

#[cfg(feature = "gpui-profiler")]
pub(crate) fn start_gpui_hang_monitor(cx: &mut gpui_kit::App) {
    use gpui_kit::profiler::hang::{HangMonitorConfig, SerializedHangIncident};

    let startup = Instant::now();
    let log_path = std::env::var_os("NXTOOLS_GPUI_PROFILER_LOG").map(std::path::PathBuf::from);
    let threshold_ms = std::env::var("NXTOOLS_GPUI_HANG_THRESHOLD_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|&value| value > 0)
        .unwrap_or(16);
    let config = HangMonitorConfig {
        threshold: Duration::from_millis(threshold_ms),
        frame_budget: Duration::from_millis(16),
        interval: Duration::from_secs(1),
    };

    if let Err(error) = cx.start_hang_monitor(config, move |poll| {
        for incident in &poll.incidents {
            let serialized =
                SerializedHangIncident::convert(startup, incident, 12, poll.first_present_at);
            tracing::warn!(
                event = "gpui.profiler.hang_incident",
                phase = serialized.phase,
                trigger = serialized.trigger.as_str(),
                stall_ms = serialized.stall_ms,
                active_ms = serialized.active_ms,
                dirty_to_present_ms = ?serialized.dirty_to_present_ms,
                sealed_by = serialized.sealed_by,
                busy_fraction = serialized.busy_fraction,
                event_count = serialized.event_count,
                contributors = ?serialized.contributors,
                "GPUI foreground hang or late frame detected"
            );
            #[cfg(feature = "profiling-tracy")]
            {
                tracy_client::plot!("gpui.hang.stall_ms", serialized.stall_ms);
                if let Some(client) = tracy_client::Client::running() {
                    client.message(
                        &format!(
                            "GPUI {}: stall={:.2}ms active={:.2}ms sealed={}",
                            serialized.trigger.as_str(),
                            serialized.stall_ms,
                            serialized.active_ms,
                            serialized.sealed_by
                        ),
                        0,
                    );
                }
            }
            if let Some(path) = log_path.as_deref()
                && let Ok(line) = serde_json::to_string(&serialized)
                && let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
            {
                let _ = writeln!(file, "{line}");
            }
        }
    }) {
        tracing::warn!(
            event = "gpui.profiler.hang_monitor_start_failed",
            error = %error,
            "failed to start GPUI hang monitor"
        );
    } else {
        tracing::info!(
            event = "gpui.profiler.hang_monitor_started",
            threshold_ms,
            frame_budget_ms = 16,
            "GPUI built-in hang monitor enabled"
        );
    }
}

#[cfg(not(feature = "gpui-profiler"))]
pub(crate) fn start_gpui_hang_monitor(_cx: &mut gpui_kit::App) {}
