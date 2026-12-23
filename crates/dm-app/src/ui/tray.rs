//! Hidden top-level window: engine wake-ups, timer, tray icon, clipboard and other launches.
use super::handed;
use super::main_window::{self, cmd};
use crate::app::{app, try_app, App};
use crate::win32::dialog::Show;
use crate::win32::instance::Incoming;
use crate::win32::*;
use crate::{format, model, urls};
use dm_api::Status;
use std::cell::Cell;
use std::thread::JoinHandle;
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Shell::NIN_SELECT;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_ENGINE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
/// Posted when the engine has finished shutting down, with the number of items lost.
const WM_STOPPED: u32 = WM_APP + 3;
/// The browser has handed something over.
pub const WM_BROWSER: u32 = WM_APP + 4;
/// Enter or Space on the icon (NIN_SELECT | NINF_KEY).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TICK: usize = 1;

thread_local! {
    static TASKBAR: Cell<u32> = const { Cell::new(0) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    /// Saves everything and stops the engine.
    static CLOSER: Cell<Option<JoinHandle<()>>> = const { Cell::new(None) };
}

pub fn create_hidden(name: &str) -> Wnd {
    register_class(instance::HIDDEN_CLASS, Some(proc), std::ptr::null_mut(), 0);
    let msg = wide("TaskbarCreated");
    TASKBAR.set(unsafe { RegisterWindowMessageW(msg.as_ptr()) });
    create_window(
        instance::HIDDEN_CLASS,
        name,
        WS_POPUP,
        0,
        (0, 0, 0, 0),
        Wnd::NULL,
        0,
    )
}
pub fn begin(a: &App) {
    a.hidden.set_timer(TICK, 500);
    set_icon(true);
    apply_options();
    a.pump_events();
}
fn set_icon(add: bool) {
    let a = app();
    let (n, rate) = a.total_rate();
    let tip = if n == 0 {
        "Tidepull".to_owned()
    } else {
        format!("Tidepull - {n} active, {}", format::rate(rate))
    };
    shell::tray_set(a.hidden, WM_TRAY, main_window::small_icon(), &tip, add);
    SHOWN.set(true);
}
/// Turns clipboard watching on or off to match the options.
pub fn apply_options() {
    let a = app();
    let want = a.ui().watch_clipboard && !a.no_clipboard;
    if WATCHING.replace(want) != want {
        clipboard::listen(a.hidden, want);
    }
}

/// Asks if needed, then closes everything. What the browser has handed over is saved first. The engine saves its state on another thread.
pub fn quit() {
    let a = app();
    if a.quitting.get() {
        return;
    }
    let (active, lost) = a.with_list(|d, _| {
        // One that waits for an answer is not running, and asks again when it is resumed.
        let on = d
            .values()
            .filter(|i| model::is_active(&i.status) && i.status != Status::WaitingUser);
        (on.count(), model::lost_by_stopping(d.values()))
    });
    if active > 0 {
        let q = model::exit_question(active, &lost);
        if !message_box(a.main.get(), "Exit Tidepull", &q, BoxKind::YesNoWarn) {
            return;
        }
    }
    if a.quitting.replace(true) {
        return;
    }
    main_window::save_layout();
    let saving = handed::save_all(&a);
    dialog::close_all();
    a.main.get().show(false);
    remove();
    let (e, h) = (a.engine.clone(), a.hidden.0 as isize);
    CLOSER.set(Some(std::thread::spawn(move || {
        let lost = saving.finish(Duration::from_secs(20));
        e.shutdown();
        Wnd(h as HWND).post(WM_STOPPED, lost, 0);
    })));
}
/// Windows ends the program as soon as this returns.
fn sign_out() {
    let a = app();
    if a.quitting.replace(true) {
        if let Some(t) = CLOSER.take() {
            let _ = t.join();
        }
    } else {
        main_window::save_layout();
        handed::save_all(&a).finish(Duration::from_secs(3));
        a.engine.shutdown();
        a.hidden.post(WM_STOPPED, 0, 0);
    }
    a.finish_saving();
}
fn stopped(lost: usize) {
    let off = super::power::leaving();
    // With nobody there to answer, a message would keep the PC on.
    if lost > 0 && !off {
        let t = format!(
            "{lost} from your browser could not be saved to the list. \
             Download them again from the browser."
        );
        message_box(Wnd::NULL, "Tidepull", &t, BoxKind::Error);
    }
    if off && !shell::shut_down() {
        let t = "Windows did not shut down the PC.";
        message_box(Wnd::NULL, "Tidepull", t, BoxKind::Error);
    }
    unsafe { PostQuitMessage(0) };
}
pub fn remove() {
    if SHOWN.replace(false) {
        shell::tray_remove(app().hidden);
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        return DefWindowProcW(h, msg, wp, lp);
    };
    match msg {
        WM_ENGINE => a.pump_events(),
        WM_TIMER if wp == TICK && !a.quitting.get() => {
            a.tick();
            super::file_info::ask_waiting();
            super::browser::show_waiting();
            super::power::tick();
            if SHOWN.get() {
                set_icon(false);
            }
        }
        WM_TRAY if !a.quitting.get() => match loword(lp as usize) {
            NIN_SELECT | NIN_KEYSELECT => main_window::show(),
            WM_CONTEXTMENU => menu(point_of(wp as isize)),
            _ => {}
        },
        WM_STOPPED => stopped(wp),
        WM_BROWSER => super::browser::show_waiting(),
        WM_CLIPBOARDUPDATE if WATCHING.get() && !a.quitting.get() => {
            // Our own "Copy address" must not raise a window.
            let own = Wnd(windows_sys::Win32::System::DataExchange::GetClipboardOwner());
            if own != a.hidden && own != a.main.get() {
                let u = clipboard::get_text(a.hidden)
                    .and_then(|t| urls::worth_offering(&t, &a.settings().categories));
                match u {
                    Some(u) if urls::video_page(&u).is_some() => {
                        super::video::open_url(&u, Show::Quiet)
                    }
                    Some(u) if super::refresh::paste(&u) => {}
                    Some(u) => super::add_url::offer(u),
                    None => {}
                }
            }
        }
        WM_COPYDATA => {
            if a.quitting.get() {
                return instance::CLOSING;
            }
            let s = match instance::receive(lp) {
                None => return 0,
                Some(Incoming::Browser(b)) => return super::browser::take(&b),
                Some(Incoming::Launch(s)) => s,
            };
            // Answer first: opening a window here would keep the other program waiting.
            ReplyMessage(instance::TAKEN);
            match urls::parse(&s) {
                Some(u) => {
                    super::file_info::add(&u, None, Show::Guarded);
                }
                None => main_window::show(),
            }
            return instance::TAKEN;
        }
        WM_QUERYENDSESSION => return 1,
        WM_ENDSESSION if wp != 0 => sign_out(),
        _ if msg != 0 && msg == TASKBAR.get() => {
            // Explorer restarted and forgot the icon.
            if !a.quitting.get() {
                set_icon(true);
            }
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

fn menu(at: (i32, i32)) {
    use main_window::M::*;
    let items = vec![
        Cmd(cmd::SHOW, "&Open Tidepull".into()),
        Sep,
        Cmd(cmd::ADD, "&Add new download...".into()),
        Cmd(cmd::BATCH, "Add &batch from clipboard...".into()),
        Sep,
        Cmd(cmd::STOP_ALL, "&Stop all".into()),
        Sub(
            "Start &queue".into(),
            main_window::queue_items(cmd::Q_START),
        ),
        Sub("S&top queue".into(), main_window::queue_items(cmd::Q_STOP)),
        Sub("Speed &limiter".into(), main_window::limiter_items()),
        Cmd(cmd::POWER_OFF, main_window::POWER_OFF_TEXT.into()),
        Sep,
        Cmd(cmd::OPTIONS, "O&ptions...".into()),
        Cmd(cmd::EXIT, "E&xit".into()),
    ];
    let a = app();
    // The menu closes on an outside click only if its window is in front.
    unsafe { SetForegroundWindow(a.hidden.0) };
    if let Some(id) = main_window::popup(a.hidden, items, at, Some(cmd::SHOW)) {
        main_window::command(id);
    }
}
