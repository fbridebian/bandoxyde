//! Diagnostic traces on stderr.
//!
//! Convention: every message starts with its domain in square brackets (`[audio]`, `[gapless]`, `[http]`, `[data]`, `[lock]`…).
//! `BANDOXYDE_DEBUG` (any value) enables verbose traces: they are kept behind `debug_enabled`. A message that
//! reports a real problem (unreadable data, poisoned lock, unavailable service) is always printed.
//!
//! The core writes to stderr only through `report`: the format (`[domain] message`) and the destination are changed here only.

use std::fmt::Arguments;
use std::sync::OnceLock;

/// True if `BANDOXYDE_DEBUG` is set. The variable is read only once, on the first call.
pub fn debug_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("BANDOXYDE_DEBUG").is_some())
}

/// Writes a diagnostic line to stderr: `[domain] message`. The core's only emission point; for a verbose trace,
/// the caller keeps the call behind `debug_enabled`. The message is passed as `format_args!(…)`.
pub fn report(domain: &str, message: Arguments) {
    eprintln!("[{domain}] {message}");
}
