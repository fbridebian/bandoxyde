//! Small shared items: constants, formats, session state, error text, confirmation dialogs.

use crate::prelude::*;

/// Technical identifier (D-Bus, MPRIS, .desktop name): does not change with the displayed name.
pub(crate) const APP_ID: &str = "io.github.bandoxyde";

/// Official name of the application, shown to the user (window, MPRIS, launcher).
pub(crate) const APP_NAME: &str = "Bandoxyde";

/// Size in bytes → readable text, in decimal units with a decimal point: “800 B”, “54.3 MB”, “3.2 GB”.
pub(crate) fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let number = if value < 100.0 { format!("{value:.1}") } else { format!("{value:.0}") };
    format!("{number} {}", UNITS.get(unit).copied().unwrap_or("TB"))
}

/// Seconds → MPRIS `Time` (microseconds).
pub(crate) fn micros(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

/// Current Bandcamp session (interface side).
#[derive(Default)]
pub(crate) struct State {
    pub(crate) identity: RefCell<Option<String>>,
    pub(crate) fan: RefCell<Option<Fan>>,
}

/// An action that is set after the widget which calls it exists (it needs the `Actions`, built after the pages): empty until `set_hook`.
/// `T` is the action, usually an `Rc<dyn Fn(…)>`; the wiring functions set it, the rows read it with `hook`.
pub(crate) type LateHook<T> = Rc<RefCell<Option<T>>>;

/// Access to a `LateHook`. `hook` hands out a clone, so that the cell is not borrowed while the action runs (which may set it again).
pub(crate) trait HookCell<T> {
    fn set_hook(&self, action: T);
    fn hook(&self) -> Option<T>;
}

impl<T: Clone> HookCell<T> for RefCell<Option<T>> {
    fn set_hook(&self, action: T) {
        *self.borrow_mut() = Some(action);
    }

    fn hook(&self) -> Option<T> {
        self.borrow().clone()
    }
}

/// Counter that tells the answer of the latest request from the answers of older ones. `next` opens a generation at each request that
/// replaces the previous ones (its number goes with the request, in its `Event`); `is_current` tells, when the answer comes back on the
/// interface thread, whether it is still wanted. A request that continues the current one (“load more”) uses `get`.
#[derive(Default)]
pub(crate) struct Generation(Cell<u32>);

impl Generation {
    pub(crate) fn next(&self) -> u32 {
        let n = self.0.get().wrapping_add(1);
        self.0.set(n);
        n
    }

    pub(crate) fn get(&self) -> u32 {
        self.0.get()
    }

    pub(crate) fn is_current(&self, generation: u32) -> bool {
        self.0.get() == generation
    }
}

/// Identity cookie of the connected account (`None` when logged out), copied to be carried into a background thread.
pub(crate) fn identity(state: &State) -> Option<String> {
    state.identity.borrow().clone()
}

/// Identity cookie and fan of the connected account (`None` when logged out), copied to be carried into a background thread:
/// what any authenticated request on the account needs.
pub(crate) fn session(state: &State) -> Option<(String, Fan)> {
    Some((identity(state)?, state.fan.borrow().clone()?))
}

/// Error text shown to the user: the message and its chain of causes (`{e:#}`). Used as is: `.map_err(err_text)`.
pub(crate) fn err_text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// True if the failure is final for this page (album deleted or removed, page without Bandcamp data):
/// retrying would be useless and it says nothing about the state of the network. Used for tags and batch downloads
/// (`collection/workers.rs`, `downloads/batch.rs`). It recognizes the error by pieces of its text (the message `err_text` gives): a
/// reworded error in `bandcamp/` has to be reflected here until the core carries a typed error (see `docs/AUDIT.md`, R16).
pub(crate) fn is_permanent_page_error(msg: &str) -> bool {
    ["HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 410", "data-tralbum"].iter().any(|k| msg.contains(k))
}

/// Identifier of the “Cancel” response of the `action_dialog` dialogs (also their close response and default response).
pub(crate) const RESP_CANCEL: &str = "cancel";

/// Identifier of the action response (“Delete”, “Download”…) of the `action_dialog` dialogs: a `connect_response`
/// handler compares it to this name.
pub(crate) const RESP_CONFIRM: &str = "confirm";

/// Two-response dialog, not yet shown: “Cancel” (`RESP_CANCEL`, close response and default response)
/// and `action` (`RESP_CONFIRM`, with the `appearance` look: `Destructive` for a deletion, `Suggested` otherwise). `body` may
/// be empty. The caller adds what it wants (`set_extra_child`, `connect_response`) then calls `present(Some(parent))` (an
/// `adw::Dialog` takes its parent when presented, not before); with no special need, `confirm_dialog` does it all.
pub(crate) fn action_dialog(heading: &str, body: &str, action: &str, appearance: adw::ResponseAppearance) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::builder().heading(heading).body(body).build();
    dialog.add_responses(&[(RESP_CANCEL, "Cancel"), (RESP_CONFIRM, action)]);
    dialog.set_response_appearance(RESP_CONFIRM, appearance);
    dialog.set_default_response(Some(RESP_CANCEL));
    dialog.set_close_response(RESP_CANCEL);
    dialog
}

/// Asks for confirmation (`action_dialog`) and calls `on_confirm` if the person chooses the action; “Cancel” or closing the
/// dialog does nothing. `on_confirm` runs on the interface thread: a long job or a disk access goes into a thread
/// of `background.rs`.
pub(crate) fn confirm_dialog(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
    appearance: adw::ResponseAppearance,
    on_confirm: impl Fn() + 'static,
) {
    let dialog = action_dialog(heading, body, action, appearance);
    dialog.connect_response(None, move |_, resp| {
        if resp == RESP_CONFIRM {
            on_confirm();
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_recognizes_the_answers_of_older_requests() {
        let g = Generation::default();
        let first = g.next();
        assert!(g.is_current(first));
        let second = g.next();
        assert!(!g.is_current(first), "the answer to the first request is stale");
        assert!(g.is_current(second));
        assert_eq!(g.get(), second, "a “load more” continues the current generation");
        // The counter wraps around instead of failing.
        let g = Generation(Cell::new(u32::MAX));
        assert_eq!(g.next(), 0);
        assert!(g.is_current(0) && !g.is_current(u32::MAX));
    }

    #[test]
    fn late_hook_is_empty_until_set_and_is_not_borrowed_while_it_runs() {
        let hook: LateHook<Rc<dyn Fn(u32) -> u32>> = Rc::new(RefCell::new(None));
        assert!(hook.hook().is_none());
        hook.set_hook(Rc::new(|n: u32| n + 1));
        let current = hook.hook().unwrap();
        hook.set_hook(Rc::new(|n: u32| n + 2)); // allowed while `current` is in use: the cell is not borrowed
        assert_eq!(current(1), 2);
        assert_eq!(hook.hook().unwrap()(1), 3);
    }

    #[test]
    fn readable_sizes_with_decimal_point() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(999), "999 B");
        assert_eq!(fmt_size(1_000), "1.0 kB");
        assert_eq!(fmt_size(812_345), "812 kB");
        assert_eq!(fmt_size(54_300_000), "54.3 MB");
        assert_eq!(fmt_size(412_000_000), "412 MB");
        assert_eq!(fmt_size(3_200_000_000), "3.2 GB");
        assert_eq!(fmt_size(999_990), "1.0 MB"); // rounding: no “1000 kB”
        assert_eq!(fmt_size(u64::MAX), "18446744 TB");
    }

    #[test]
    fn removed_or_forbidden_pages_are_permanent_errors_and_outages_are_not() {
        for msg in ["HTTP 404 Not Found", "https://a.bandcamp.com/album/x: HTTP 410", "no data-tralbum found in the page", "HTTP 403"] {
            assert!(is_permanent_page_error(msg), "{msg}");
        }
        for msg in ["HTTP 429 Too Many Requests", "HTTP 503", "connection refused", "timed out reading response", ""] {
            assert!(!is_permanent_page_error(msg), "{msg}");
        }
    }
}
