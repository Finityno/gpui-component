use std::time::{Duration, Instant};

use gpui::{Context, OpacityCycle, Pixels, Task, px};

static INTERVAL: Duration = Duration::from_millis(500);
static PAUSE_DELAY: Duration = Duration::from_millis(300);

// Keep caret width consistent across platforms.
#[cfg(not(target_os = "macos"))]
pub(super) const CURSOR_WIDTH: Pixels = px(1.5);
#[cfg(target_os = "macos")]
pub(super) const CURSOR_WIDTH: Pixels = px(1.5);

/// Decides how the caret of an input is painted: steadily, or blinking.
///
/// The window runs the blink itself (see [`OpacityCycle::blink`]), so this
/// notifies when the caret starts or stops blinking and not on each blink.
pub(crate) struct BlinkCursor {
    caret: Caret,
    /// Whether the window is in the background or hidden: the caret is drawn
    /// and held still until resumed.
    suspended: bool,
}

enum Caret {
    /// The input never had focus.
    Hidden,
    Steady,
    /// Held visible after an edit, until the task starts the blink.
    Paused { _resume: Task<()> },
    /// Visible for [`INTERVAL`] from `since`, hidden for the next, and so on.
    Blinking { since: Instant },
}

impl BlinkCursor {
    pub fn new() -> Self {
        Self {
            caret: Caret::Hidden,
            suspended: false,
        }
    }

    /// Start the blinking, the caret shown at once. One that blinks already
    /// keeps its time, and a paused one resumes by itself.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        match self.caret {
            Caret::Paused { .. } | Caret::Blinking { .. } => {}
            Caret::Hidden | Caret::Steady if self.suspended => self.hold_visible(cx),
            Caret::Hidden | Caret::Steady => self.blink_from_now(cx),
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        // Drawn while still: a window losing activation blurs its focused
        // input, whose caret stays drawn in the background window.
        self.caret = Caret::Steady;
        cx.notify();
    }

    /// Stop blinking and keep the cursor drawn until the next `start`.
    pub fn hold_visible(&mut self, cx: &mut Context<Self>) {
        // A paused caret is drawn steadily already.
        let changes = matches!(self.caret, Caret::Hidden | Caret::Blinking { .. });
        self.caret = Caret::Steady;
        if changes {
            cx.notify();
        }
    }

    /// Holds the cursor drawn and still while the window is in the
    /// background or hidden, through any `start` or pause meanwhile; or lets
    /// the next `start` blink again.
    pub fn set_suspended(&mut self, suspended: bool, cx: &mut Context<Self>) {
        self.suspended = suspended;
        if suspended {
            self.hold_visible(cx);
        }
    }

    fn blink_from_now(&mut self, cx: &mut Context<Self>) {
        self.caret = Caret::Blinking { since: Instant::now() };
        cx.notify();
    }

    pub fn visible(&self) -> bool {
        !matches!(self.caret, Caret::Hidden)
    }

    /// How to fade the caret, or `None` to draw it steadily.
    pub fn blink(&self) -> Option<OpacityCycle> {
        match self.caret {
            Caret::Blinking { since } => Some(OpacityCycle::blink(INTERVAL, since)),
            Caret::Hidden | Caret::Steady | Caret::Paused { .. } => None,
        }
    }

    /// Pause the blinking, and delay to resume the blinking.
    ///
    /// After the delay the cursor stays visible for one full blink interval,
    /// so it doesn't flash off immediately after a text edit.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if self.suspended {
            self.hold_visible(cx);
            return;
        }
        let resume = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE_DELAY).await;
            // Fails when the input is gone, and its caret with it.
            this.update(cx, |this, cx| this.blink_from_now(cx)).ok();
        });
        self.caret = Caret::Paused { _resume: resume };
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{BlinkCursor, INTERVAL, PAUSE_DELAY};
    use gpui::{AppContext as _, Entity, TestAppContext};
    use std::{cell::Cell, rc::Rc};

    fn counted_cursor(cx: &mut TestAppContext) -> (Entity<BlinkCursor>, Rc<Cell<usize>>) {
        let cursor = cx.new(|_| BlinkCursor::new());
        let notifications = Rc::new(Cell::new(0));
        cx.update({
            let notifications = notifications.clone();
            |cx| {
                cx.observe(&cursor, move |_, _| {
                    notifications.set(notifications.get() + 1)
                })
                .detach()
            }
        });
        (cursor, notifications)
    }

    fn painted(cursor: &Entity<BlinkCursor>, cx: &TestAppContext) -> (bool, bool) {
        cursor.read_with(cx, |cursor, _| (cursor.visible(), cursor.blink().is_some()))
    }

    const HIDDEN: (bool, bool) = (false, false);
    const STEADY: (bool, bool) = (true, false);
    const BLINKING: (bool, bool) = (true, true);

    /// The window blinks the caret, so an idle input wakes nothing.
    #[gpui::test]
    fn a_blinking_cursor_notifies_only_when_it_starts(cx: &mut TestAppContext) {
        let (cursor, notifications) = counted_cursor(cx);
        assert_eq!(painted(&cursor, cx), HIDDEN);
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        cx.run_until_parked();
        assert_eq!((painted(&cursor, cx), notifications.get()), (BLINKING, 1));

        // Window activation and visibility can both report the same return.
        let blink = cursor.read_with(cx, |cursor, _| cursor.blink());
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        cx.executor().advance_clock(INTERVAL * 20);
        cx.run_until_parked();
        assert_eq!(notifications.get(), 1, "blinking notifies nobody");
        assert_eq!(cursor.read_with(cx, |cursor, _| cursor.blink()), blink, "nor does it start over");

        // A focus after a blur shows the cursor at once.
        cursor.update(cx, |cursor, cx| cursor.stop(cx));
        assert_eq!(painted(&cursor, cx), STEADY);
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        assert_eq!(painted(&cursor, cx), BLINKING);
    }

    #[gpui::test]
    fn a_held_cursor_is_steady_until_it_starts_again(cx: &mut TestAppContext) {
        let (cursor, _) = counted_cursor(cx);
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        cursor.update(cx, |cursor, cx| cursor.hold_visible(cx));
        cx.executor().advance_clock(INTERVAL * 20);
        cx.run_until_parked();
        assert_eq!(painted(&cursor, cx), STEADY);
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        assert_eq!(painted(&cursor, cx), BLINKING);
    }

    /// Typing keeps the caret drawn: each edit starts the pause again, and
    /// the blink begins, visible, when the last one is over.
    #[gpui::test]
    fn an_edit_holds_the_cursor_before_it_blinks_again(cx: &mut TestAppContext) {
        let (cursor, notifications) = counted_cursor(cx);
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        for _ in 0..3 {
            cursor.update(cx, |cursor, cx| cursor.pause(cx));
            cx.executor().advance_clock(PAUSE_DELAY / 2);
            cx.run_until_parked();
            assert_eq!(painted(&cursor, cx), STEADY);
        }
        // Focus reported during the pause does not cut it short.
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        assert_eq!(painted(&cursor, cx), STEADY);
        let paused_at = notifications.get();
        cx.executor().advance_clock(PAUSE_DELAY / 2);
        cx.run_until_parked();
        assert_eq!(painted(&cursor, cx), BLINKING);
        assert_eq!(notifications.get(), paused_at + 1, "it is painted once more, to blink");
    }

    #[gpui::test]
    fn holding_or_stopping_during_a_pause_cancels_it(cx: &mut TestAppContext) {
        for hold in [true, false] {
            let (cursor, _) = counted_cursor(cx);
            cursor.update(cx, |cursor, cx| {
                cursor.pause(cx);
                if hold { cursor.hold_visible(cx) } else { cursor.stop(cx) }
            });
            cx.executor().advance_clock(INTERVAL * 20);
            cx.run_until_parked();
            assert_eq!(painted(&cursor, cx), STEADY);
            cursor.update(cx, |cursor, cx| cursor.start(cx));
            assert_eq!(painted(&cursor, cx), BLINKING);
        }
    }

    /// In a background window the caret stays drawn and still, whatever is
    /// focused or edited there.
    #[gpui::test]
    fn a_suspended_cursor_never_blinks(cx: &mut TestAppContext) {
        let (cursor, _) = counted_cursor(cx);
        cursor.update(cx, |cursor, cx| cursor.set_suspended(true, cx));
        cursor.update(cx, |cursor, cx| cursor.start(cx));
        assert_eq!(painted(&cursor, cx), STEADY);
        cursor.update(cx, |cursor, cx| cursor.pause(cx));
        cx.executor().advance_clock(PAUSE_DELAY * 2);
        cx.run_until_parked();
        assert_eq!(painted(&cursor, cx), STEADY);
        cursor.update(cx, |cursor, cx| {
            cursor.set_suspended(false, cx);
            cursor.start(cx);
        });
        assert_eq!(painted(&cursor, cx), BLINKING);
    }
}
