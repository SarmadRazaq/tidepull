//! "Shut down the PC when finished". Never remembered: it has to be chosen each time.
use super::{set_icon, tray, IDCANCEL, IDOK};
use crate::app::{app, Key};
use crate::icons::{icon, Art};
use crate::model;
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::*;
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows_sys::Win32::UI::WindowsAndMessaging::WM_NEXTDLGCTL;

/// Time to change one's mind.
const SECONDS: u32 = 60;
const TICK: usize = 1;

/// What has been chosen and seen so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plan {
    on: bool,
    /// A download has come to its end by itself, not because the user stopped it.
    ended: bool,
}
impl Plan {
    fn changed(&mut self, old: Option<&Status>, new: &Status) {
        use Status::*;
        let end = matches!(new, Complete | Failed(_) | WaitingUser);
        if end && old.is_some_and(|o| o != new && !matches!(o, Complete | Failed(_))) {
            self.ended = true;
        }
    }
    /// Is it time? `busy` = something still runs or is going to.
    fn due(&mut self, busy: bool) -> bool {
        // What ended before the last one does not count.
        let ended = std::mem::take(&mut self.ended);
        self.on && ended && !busy
    }
}
thread_local! {
    static PLAN: Cell<Plan> = const { Cell::new(Plan { on: false, ended: false }) };
    /// The program is closing for this reason.
    static LEAVING: Cell<bool> = const { Cell::new(false) };
    static AWAKE: Cell<bool> = const { Cell::new(false) };
}

pub fn on() -> bool {
    PLAN.get().on
}
pub fn leaving() -> bool {
    LEAVING.get()
}
pub fn set(on: bool) {
    PLAN.set(Plan { on, ended: false });
    if !on {
        stay_awake(false);
    }
}
/// A PC that goes to sleep would never finish.
fn stay_awake(on: bool) {
    if AWAKE.replace(on) != on {
        shell::stay_awake(on);
    }
}
fn busy() -> bool {
    let running: Vec<QueueId> = app()
        .queues()
        .into_iter()
        .filter(|q| q.running)
        .map(|q| q.id)
        .collect();
    app().with_list(|d, _| d.values().any(|i| model::is_working(i, &running)))
}
/// Called for every reported state of a download.
pub fn changed(old: Option<&Status>, new: &Status) {
    let mut p = PLAN.get();
    p.changed(old, new);
    PLAN.set(p);
}
/// Called regularly.
pub fn tick() {
    let mut p = PLAN.get();
    let busy = busy();
    let due = p.due(busy);
    PLAN.set(p);
    stay_awake(p.on && busy);
    if due && app().window(Key::PowerOff).is_none() {
        app().show_window(Key::PowerOff, Show::Guarded, || {
            Rc::new(Countdown {
                left: Cell::new(SECONDS),
                icon: RefCell::default(),
            })
        });
    }
}

pub fn template() -> Template {
    Template::new("Shutting down the PC", 280, 98)
        .icon(10, (14, 11, 21, 20))
        .value(11, (42, 11, 224, 11))
        .para(12, (42, 27, 224, 36))
        .button(IDOK, "&Shut down now", (138, 72, 70, 16))
        .default(IDCANCEL, "Cancel", (212, 72, 54, 16))
        .standalone()
}
struct Countdown {
    left: Cell<u32>,
    icon: RefCell<Option<Icon>>,
}
impl Countdown {
    fn show(&self, w: Wnd) {
        let n = self.left.get();
        let s = if n == 1 { "" } else { "s" };
        w.set(11, &format!("The PC shuts down in {n} second{s}."));
    }
}
impl Dialog for Countdown {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        theme::tone(w, 11, theme::Tone::Title);
        self.show(w);
        w.set(
            12,
            "Tidepull has finished downloading, and you asked it to shut down the PC then. \
             Save your work in other programs, or choose Cancel to keep the PC on.",
        );
        let i = icon(Art::Alert, scale(32, w.dpi()));
        set_icon(w, 10, &i);
        self.icon.replace(Some(i));
        w.post(WM_NEXTDLGCTL, w.item(IDCANCEL).0 as usize, 1);
        w.set_timer(TICK, 1000);
    }
    fn timer(&self, w: Wnd, id: usize) {
        if id != TICK {
            return;
        }
        if busy() {
            // Something new was started. The PC still shuts down after that.
            return dialog::end(w, 0);
        }
        self.left.set(self.left.get().saturating_sub(1));
        self.show(w);
        if self.left.get() == 0 {
            leave(w);
        }
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == IDOK {
            leave(w);
        }
    }
    fn cancel(&self, w: Wnd) {
        set(false);
        super::main_window::refresh();
        dialog::end(w, 0);
    }
}
/// Closes the program as usual, so that everything is saved; the PC follows.
fn leave(w: Wnd) {
    dialog::end(w, 1);
    set(false);
    if !shell::may_shut_down() {
        return super::small::news(
            "The PC was not shut down",
            "Windows does not allow programs to shut down this PC.",
        );
    }
    LEAVING.set(true);
    tray::quit();
    // The user was asked something on the way and chose to stay.
    if !app().quitting.get() {
        LEAVING.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Status::*;

    #[test]
    fn only_when_the_last_one_ended_by_itself() {
        let mut p = Plan::default();
        p.changed(Some(&Downloading), &Complete);
        assert!(!p.due(false), "not chosen");
        p.on = true;
        assert!(!p.due(false), "what ended earlier does not count");
        p.changed(Some(&Downloading), &Complete);
        assert!(!p.due(true), "another one still runs");
        p.changed(Some(&Downloading), &Stopped);
        assert!(!p.due(false), "the user stopped that one");
        for end in [Complete, WaitingUser, Failed(EngineError::Timeout)] {
            p.changed(Some(&Connecting), &end);
            assert!(p.due(false), "{end:?}");
            assert!(!p.due(false), "only once");
        }
        // Reported again for another reason, such as a new note.
        p.changed(Some(&Complete), &Complete);
        p.changed(
            Some(&Failed(EngineError::Timeout)),
            &Failed(EngineError::Dns),
        );
        p.changed(None, &Complete);
        assert!(!p.due(false));
    }
}
