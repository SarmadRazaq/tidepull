//! The main window: side panel with the kinds of download and the speed, search, commands and
//! the list. All of it is painted here; the controls underneath stay standard ones, so that the
//! keyboard and screen readers work as usual.
use super::{batch, prompts, small, tray};
use crate::app::{app, App};
use crate::icons::{self, Art};
use crate::model::{self, Caps, Filter, Mood, Scope, SortBy};
use crate::win32::gdi::{self, Icon, ImageList};
use crate::win32::theme::{self, Face};
use crate::win32::{listview as lv, *};
use crate::{format, urls};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub mod cmd {
    pub const ADD: u16 = 1001;
    pub const BATCH: u16 = 1002;
    pub const EXPORT: u16 = 1003;
    pub const IMPORT: u16 = 1004;
    pub const EXIT: u16 = 1005;
    pub const PASTE: u16 = 1006;
    pub const STOP: u16 = 1010;
    pub const REMOVE: u16 = 1011;
    pub const RESUME: u16 = 1012;
    pub const REDOWNLOAD: u16 = 1013;
    pub const STOP_ALL: u16 = 1014;
    pub const DELETE_DONE: u16 = 1015;
    pub const FIND: u16 = 1016;
    pub const SCHEDULER: u16 = 1018;
    pub const LIMIT_ON: u16 = 1021;
    pub const LIMIT_OFF: u16 = 1022;
    pub const LIMIT_SET: u16 = 1023;
    pub const OPTIONS: u16 = 1024;
    pub const CATEGORIES: u16 = 1030;
    /// Plus the position in `ARRANGE`.
    pub const ARRANGE: u16 = 1040;
    /// Buttons that open a menu.
    pub const QUEUES: u16 = 1055;
    pub const SORT: u16 = 1056;
    pub const MENU: u16 = 1057;
    pub const ABOUT: u16 = 1060;
    pub const DATA_FOLDER: u16 = 1061;
    pub const KEYS: u16 = 1062;
    pub const OPEN: u16 = 1070;
    pub const OPEN_WITH: u16 = 1071;
    pub const OPEN_FOLDER: u16 = 1072;
    pub const COPY_URL: u16 = 1073;
    pub const PROPERTIES: u16 = 1074;
    pub const PROGRESS: u16 = 1075;
    pub const DEQUEUE: u16 = 1076;
    pub const SELECT_ALL: u16 = 1077;
    pub const SHOW: u16 = 1078;
    pub const NEW_LINK: u16 = 1079;
    pub const POWER_OFF: u16 = 1080;
    /// Plus the position in the queue list.
    pub const Q_START: u16 = 3000;
    pub const Q_STOP: u16 = 3200;
    pub const Q_ADD: u16 = 3400;
}
pub const POWER_OFF_TEXT: &str = "Shut do&wn the PC when finished";
const ARRANGE: [(SortBy, &str); 10] = [
    (SortBy::Added, "By &order of addition"),
    (SortBy::Name, "By file &name"),
    (SortBy::Size, "By &size"),
    (SortBy::Status, "By s&tatus"),
    (SortBy::TimeLeft, "By time &left"),
    (SortBy::Rate, "By transfer &rate"),
    (SortBy::LastTry, "By last tr&y date"),
    (SortBy::Description, "By &description"),
    (SortBy::Folder, "By &folder"),
    (SortBy::Queue, "By &queue"),
];
const TOOLS: [(u16, &str, Art); 8] = [
    (cmd::RESUME, "Resume", Art::Resume),
    (cmd::STOP, "Pause", Art::Pause),
    (cmd::REMOVE, "Remove", Art::Delete),
    (cmd::STOP_ALL, "Pause all", Art::PauseAll),
    (cmd::DELETE_DONE, "Clear finished", Art::Clear),
    (cmd::QUEUES, "Queues", Art::Queue),
    (cmd::SORT, "Sort", Art::Sort),
    (cmd::MENU, "Menu", Art::Menu),
];
/// Kinds of file in the side panel, in order.
const KINDS: [(Category, Art); 6] = [
    (Category::Video, Art::Video),
    (Category::Music, Art::Music),
    (Category::Documents, Art::Documents),
    (Category::Programs, Art::Programs),
    (Category::Compressed, Art::Compressed),
    (Category::General, Art::Other),
];
/// Sizes at 96 dpi.
const SIDE: i32 = 214;
const NODE: i32 = 29;
const ROW: i32 = 64;
/// Speeds kept for the picture, two a second.
const TIDE: usize = 60;
const CLASS: &str = "TidepullMain";
const WM_UPDATE: u32 = WM_APP + 10;
const ID_TOOL: usize = 10;
const ID_TREE: usize = 11;
const ID_LIST: usize = 12;
const ID_SEARCH: usize = 13;

/// One line of the side panel.
#[derive(Clone, PartialEq)]
struct Node {
    /// Heading above it, on the first of a group.
    head: Option<&'static str>,
    text: String,
    art: Art,
    filter: Filter,
}
#[derive(Default)]
struct Main {
    w: Cell<Option<Wnd>>,
    add: Cell<Option<Wnd>>,
    tool: Cell<Option<Wnd>>,
    tree: Cell<Option<Wnd>>,
    list: Cell<Option<Wnd>>,
    search: Cell<Option<Wnd>>,
    dpi: Cell<u32>,
    icons: RefCell<HashMap<(u8, i32, u32), Icon>>,
    file_icons: RefCell<HashMap<String, Icon>>,
    /// Empty pictures that give rows and buttons their size.
    rows: RefCell<Option<ImageList>>,
    tool_size: RefCell<Option<ImageList>>,
    /// Room the buttons need with their words, and whether they are without them now.
    tools_width: Cell<i32>,
    short_tools: Cell<bool>,
    view: RefCell<Vec<DownloadId>>,
    filter: Cell<Filter>,
    query: RefCell<String>,
    nodes: RefCell<Vec<Node>>,
    tide: RefCell<VecDeque<u64>>,
    flat: Cell<bool>,
    /// Set while the program itself changes the selection.
    filling: Cell<bool>,
    update_posted: Cell<bool>,
}
thread_local! {
    static MAIN: Rc<Main> = Rc::new(Main::default());
    /// Window and tray icons at the system scale, kept until the program ends.
    static ICONS: RefCell<Option<(Icon, Icon)>> = const { RefCell::new(None) };
}
fn main_win() -> Rc<Main> {
    MAIN.with(|m| m.clone())
}
pub fn small_icon() -> HICON {
    ICONS.with_borrow(|i| i.as_ref().map_or(null_mut(), |i| i.1 .0))
}

pub fn create(a: &App, minimized: bool) {
    unsafe {
        let big = icons::icon(Art::App, GetSystemMetrics(SM_CXICON));
        let small = icons::icon(Art::App, GetSystemMetrics(SM_CXSMICON));
        dialog::set_icons(big.0, small.0);
        ICONS.set(Some((big, small)));
    }
    super::segment_bar::register();
    register_class(CLASS, Some(proc), null_mut(), 0);
    let ui = a.ui();
    main_win().tide.replace(vec![0; TIDE].into());
    let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
    let w = create_window(
        CLASS,
        "Tidepull",
        style,
        0,
        (CW_USEDEFAULT, 0, 100, 100),
        Wnd::NULL,
        0,
    );
    a.main.set(w);
    let dpi = w.dpi();
    let show = match ui.window {
        Some(r) if on_screen(&r) => {
            w.place(r[0], r[1], r[2] - r[0], r[3] - r[1]);
            if ui.maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            }
        }
        _ => {
            let (sw, sh) =
                unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            w.place(
                0,
                0,
                scale(1080, dpi).min(sw * 9 / 10),
                scale(660, dpi).min(sh * 8 / 10),
            );
            center(w, Wnd::NULL, 0);
            SW_SHOWNORMAL
        }
    };
    dialog::set_prefilter(Box::new(accelerators()));
    if !minimized {
        unsafe { ShowWindow(w.0, show) };
    }
}
fn on_screen(r: &[i32; 4]) -> bool {
    // The title bar must be reachable; a monitor may have gone since last time.
    let title = RECT {
        left: r[0] + 40,
        top: r[1],
        right: r[2] - 40,
        bottom: r[1] + 30,
    };
    r[2] - r[0] > 200
        && r[3] - r[1] > 150
        && !unsafe { MonitorFromRect(&title, MONITOR_DEFAULTTONULL) }.is_null()
}

fn accelerators() -> impl Fn(&MSG) -> bool {
    const C: u8 = FCONTROL | FVIRTKEY;
    let keys: [(u8, u16, u16); 14] = [
        (C, b'N' as u16, cmd::ADD),
        (C, b'B' as u16, cmd::BATCH),
        (C, b'V' as u16, cmd::PASTE),
        (C, b'C' as u16, cmd::COPY_URL),
        (C, b'F' as u16, cmd::FIND),
        (C, b'A' as u16, cmd::SELECT_ALL),
        (C, b'R' as u16, cmd::RESUME),
        (C, b'S' as u16, cmd::STOP),
        (C | FSHIFT, b'S' as u16, cmd::STOP_ALL),
        (C, b'O' as u16, cmd::OPTIONS),
        (FVIRTKEY, VK_DELETE, cmd::REMOVE),
        (C, VK_RETURN, cmd::OPEN_FOLDER),
        (FALT | FVIRTKEY, VK_RETURN, cmd::PROPERTIES),
        (C, b'Q' as u16, cmd::EXIT),
    ];
    let v: Vec<ACCEL> = keys
        .iter()
        .map(|k| ACCEL {
            fVirt: k.0,
            key: k.1,
            cmd: k.2,
        })
        .collect();
    // Freed by Windows when the program ends.
    let table = unsafe { CreateAcceleratorTableW(v.as_ptr(), v.len() as i32) } as isize;
    move |m| unsafe {
        let me = main_win();
        let Some(w) = me.w.get() else { return false };
        if (m.hwnd != w.0 && IsChild(w.0, m.hwnd) == 0) || !w.enabled() {
            return false;
        }
        let (Some(tree), Some(list), Some(find)) = (me.tree.get(), me.list.get(), me.search.get())
        else {
            return false;
        };
        let key = m.wParam as u16;
        if m.message == WM_KEYDOWN && key == VK_TAB && !key_down(VK_CONTROL) {
            // Round the window: search, list, side panel, new download.
            let mut stops = vec![find, list];
            if let (true, Some(a)) = (tree.visible(), me.add.get()) {
                stops.extend([a, tree]);
            }
            let at = stops.iter().position(|s| s.0 == GetFocus()).unwrap_or(0);
            let n = stops.len();
            let step = if key_down(VK_SHIFT) { n - 1 } else { 1 };
            w.send(
                WM_CHANGEUISTATE,
                (UISF_HIDEFOCUS << 16 | UIS_CLEAR) as usize,
                0,
            );
            stops[(at + step) % n].focus();
            return true;
        }
        if m.hwnd == find.0 && m.message == WM_KEYDOWN {
            match key {
                VK_ESCAPE => {
                    find.set_text("");
                    list.focus();
                    return true;
                }
                VK_RETURN | VK_DOWN => {
                    if lv::selected(list).is_none() && !me.view.borrow().is_empty() {
                        lv::select(list, 0);
                    }
                    list.focus();
                    return true;
                }
                // These belong to the text being typed.
                VK_DELETE => return false,
                VK_A | VK_C | VK_V if key_down(VK_CONTROL) => return false,
                _ => {}
            }
        }
        TranslateAcceleratorW(w.0, table as HACCEL, m) != 0
    }
}

// ---- Menus ----

pub enum M {
    Cmd(u16, String),
    Sep,
    Sub(String, Vec<M>),
}
fn build(menu: HMENU, items: Vec<M>) {
    for i in items {
        unsafe {
            match i {
                M::Cmd(id, t) => {
                    AppendMenuW(menu, MF_STRING, id as usize, wide(&t).as_ptr());
                }
                M::Sep => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                M::Sub(t, v) => {
                    let s = CreatePopupMenu();
                    build(s, v);
                    AppendMenuW(menu, MF_POPUP, s as usize, wide(&t).as_ptr());
                }
            }
        }
    }
}
pub fn queue_items(base: u16) -> Vec<M> {
    let q = app().queues();
    let esc = |s: &str| s.replace('&', "&&");
    q.iter()
        .take(200)
        .enumerate()
        .map(|(n, q)| M::Cmd(base + n as u16, esc(&q.name)))
        .collect()
}
pub fn limiter_items() -> Vec<M> {
    vec![
        M::Cmd(cmd::LIMIT_ON, "Turn o&n".into()),
        M::Cmd(cmd::LIMIT_OFF, "Turn o&ff".into()),
        M::Sep,
        M::Cmd(cmd::LIMIT_SET, "&Set the limit...".into()),
    ]
}
/// The whole program in one menu. The queues to start and to stop are given.
fn main_menu(start: Vec<M>, stop: Vec<M>) -> Vec<M> {
    use M::*;
    let c = |id, s: &str| Cmd(id, s.into());
    let arrange = ARRANGE
        .iter()
        .enumerate()
        .map(|(n, a)| c(cmd::ARRANGE + n as u16, a.1))
        .collect();
    vec![
        c(cmd::ADD, "&New download...\tCtrl+N"),
        c(cmd::BATCH, "New downloads from the clip&board...\tCtrl+B"),
        Sub(
            "&Lists of addresses".into(),
            vec![
                c(cmd::IMPORT, "&Import from a text file..."),
                c(cmd::EXPORT, "&Export to a text file..."),
            ],
        ),
        Sep,
        Sub(
            "&Selected".into(),
            vec![
                c(cmd::OPEN, "&Open"),
                c(cmd::OPEN_FOLDER, "Open &folder\tCtrl+Enter"),
                Sep,
                c(cmd::RESUME, "&Resume\tCtrl+R"),
                c(cmd::STOP, "&Pause\tCtrl+S"),
                c(cmd::REMOVE, "Re&move\tDel"),
                c(cmd::REDOWNLOAD, "&Download again"),
                c(cmd::NEW_LINK, "&Get a new link..."),
                Sep,
                c(cmd::PROPERTIES, "Proper&ties\tAlt+Enter"),
            ],
        ),
        c(cmd::SELECT_ALL, "Select &all\tCtrl+A"),
        c(cmd::FIND, "&Find\tCtrl+F"),
        Sub("Sor&t by".into(), arrange),
        Sep,
        c(cmd::STOP_ALL, "Pa&use all\tCtrl+Shift+S"),
        c(cmd::DELETE_DONE, "&Clear finished"),
        Sub("Start &queue".into(), start),
        Sub("St&op queue".into(), stop),
        c(cmd::SCHEDULER, "Sc&hedule..."),
        Sub("Speed li&mit".into(), limiter_items()),
        c(cmd::POWER_OFF, POWER_OFF_TEXT),
        Sep,
        c(cmd::CATEGORIES, "Side pan&el"),
        c(cmd::OPTIONS, "Opt&ions...\tCtrl+O"),
        Sub(
            "Hel&p".into(),
            vec![
                c(cmd::KEYS, "&Keyboard shortcuts"),
                c(cmd::DATA_FOLDER, "Open the &data folder"),
                c(cmd::ABOUT, "&About Tidepull"),
            ],
        ),
        Sep,
        c(cmd::EXIT, "E&xit\tCtrl+Q"),
    ]
}
/// Opens the menu of a button under it.
fn button_menu(id: u16) {
    let me = main_win();
    let (Some(w), Some(t)) = (me.w.get(), me.tool.get()) else {
        return;
    };
    if !w.enabled() {
        return;
    }
    let mut r = zero::<RECT>();
    t.send(TB_GETRECT, id as usize, &mut r as *mut _ as isize);
    let mut p = POINT {
        x: r.left,
        y: r.bottom + scale(2, me.dpi.get()),
    };
    unsafe { ClientToScreen(t.0, &mut p) };
    let items = match id {
        cmd::SORT => ARRANGE
            .iter()
            .enumerate()
            .map(|(n, a)| M::Cmd(cmd::ARRANGE + n as u16, a.1.into()))
            .collect(),
        cmd::QUEUES => vec![
            M::Sub("&Start".into(), queue_items(cmd::Q_START)),
            M::Sub("S&top".into(), queue_items(cmd::Q_STOP)),
            M::Sep,
            M::Cmd(cmd::SCHEDULER, "S&chedule...".into()),
        ],
        _ => main_menu(queue_items(cmd::Q_START), queue_items(cmd::Q_STOP)),
    };
    if let Some(id) = popup(w, items, (p.x, p.y), None) {
        command(id);
    }
}
/// Shows a menu at a screen position and returns the chosen command.
pub fn popup(owner: Wnd, items: Vec<M>, at: (i32, i32), default: Option<u16>) -> Option<u16> {
    unsafe {
        let m = CreatePopupMenu();
        build(m, items);
        set_states(m);
        if let Some(d) = default {
            SetMenuDefaultItem(m, d as u32, 0);
        }
        let _b = Blocking::new();
        let f = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY;
        let id = TrackPopupMenu(m, f, at.0, at.1, 0, owner.0, null());
        DestroyMenu(m);
        owner.post(WM_NULL, 0, 0);
        (id > 0).then_some(id as u16)
    }
}
/// Greys and ticks every command in a menu, submenus included.
fn set_states(menu: HMENU) {
    unsafe {
        for n in 0..GetMenuItemCount(menu) {
            let sub = GetSubMenu(menu, n);
            if !sub.is_null() {
                set_states(sub);
                continue;
            }
            let id = GetMenuItemID(menu, n) as u16;
            if id == 0 {
                continue;
            }
            let on = if enabled(id) { MF_ENABLED } else { MF_GRAYED };
            EnableMenuItem(menu, n as u32, MF_BYPOSITION | on);
            let tick = if ticked(id) { MF_CHECKED } else { MF_UNCHECKED };
            CheckMenuItem(menu, n as u32, MF_BYPOSITION | tick);
        }
    }
}

// ---- What applies now ----

fn selection() -> Vec<DownloadId> {
    let me = main_win();
    let Some(l) = me.list.get() else {
        return vec![];
    };
    let view = me.view.borrow().clone();
    let mut out = vec![];
    let mut at = -1;
    while let Some(n) = lv::next(l, at, LVNI_SELECTED) {
        at = n;
        out.extend(view.get(n as usize));
    }
    out
}
fn selected_caps() -> Caps {
    let s = selection();
    app().with_list(|d, _| model::caps(&s.iter().filter_map(|i| d.get(i)).collect::<Vec<_>>()))
}
fn queue_at(id: u16, base: u16) -> Option<QueueInfo> {
    app()
        .queues()
        .into_iter()
        .nth(id.checked_sub(base)? as usize)
}
/// The queue chosen in the tree, else the main queue.
fn current_queue() -> QueueId {
    match main_win().filter.get().scope {
        Scope::Queue(q) => q,
        _ => QueueId(0),
    }
}
fn enabled(id: u16) -> bool {
    let c = selected_caps();
    enabled_for(id, &c)
}
fn enabled_for(id: u16, c: &Caps) -> bool {
    let a = app();
    let any = |f: &dyn Fn(&DownloadInfo) -> bool| a.with_list(|d, _| d.values().any(f));
    match id {
        cmd::RESUME => c.resume,
        cmd::STOP => c.stop,
        cmd::REMOVE => c.delete,
        cmd::REDOWNLOAD => c.redownload,
        cmd::NEW_LINK => c.refresh,
        cmd::OPEN | cmd::OPEN_WITH => c.open,
        cmd::OPEN_FOLDER | cmd::PROPERTIES | cmd::PROGRESS => c.one,
        cmd::COPY_URL => c.delete,
        cmd::DEQUEUE => c.dequeue,
        cmd::STOP_ALL => {
            any(&|i| model::can_stop(&i.status)) || a.queues().iter().any(|q| q.running)
        }
        cmd::DELETE_DONE => any(&|i| i.status == Status::Complete),
        cmd::EXPORT | cmd::SELECT_ALL => any(&|_| true),
        cmd::LIMIT_ON => a.settings().speed_limit.is_none(),
        cmd::LIMIT_OFF => a.settings().speed_limit.is_some(),
        cmd::Q_START..cmd::Q_STOP => queue_at(id, cmd::Q_START).is_some_and(|q| !q.running),
        cmd::Q_STOP..cmd::Q_ADD => queue_at(id, cmd::Q_STOP).is_some_and(|q| q.running),
        cmd::Q_ADD.. => c.enqueue,
        _ => true,
    }
}
fn ticked(id: u16) -> bool {
    let u = app().ui();
    match id {
        cmd::CATEGORIES => u.show_categories,
        cmd::POWER_OFF => super::power::on(),
        _ => {
            let n = id.wrapping_sub(cmd::ARRANGE) as usize;
            ARRANGE.get(n).is_some_and(|a| a.0 == u.sort)
        }
    }
}
fn update_tools() {
    let me = main_win();
    me.update_posted.set(false);
    let Some(t) = me.tool.get() else { return };
    let c = selected_caps();
    for (id, ..) in TOOLS {
        let on = enabled_for(id, &c);
        if (t.send(TB_ISBUTTONENABLED, id as usize, 0) != 0) != on {
            t.send(TB_ENABLEBUTTON, id as usize, on as isize);
        }
    }
}

// ---- Commands ----

/// The window that has to be answered before the main window can be used again.
fn blocking() -> Option<Wnd> {
    let w = app().main.get();
    let own = |p: &Wnd| *p != w && p.visible();
    // Message boxes are Windows' own and only known as pop-ups.
    let popup = || Some(Wnd(unsafe { GetLastActivePopup(w.0) })).filter(own);
    let any = || Some(Wnd(unsafe { GetWindow(w.0, GW_ENABLEDPOPUP) })).filter(own);
    dialog::question().or_else(popup).or_else(any)
}
pub fn show() {
    let w = app().main.get();
    // Asked first: coming to the front makes the main window itself the last active one.
    let q = if w.enabled() { None } else { blocking() };
    w.to_front_from_outside();
    if let Some(q) = q {
        dialog::present(q, dialog::Show::Guarded);
    }
}
/// Brings up the question that is open, without the main window if that is hidden.
pub fn show_question() {
    if app().main.get().visible() {
        return show();
    }
    match blocking() {
        Some(q) => dialog::present(q, dialog::Show::Guarded),
        None => show(),
    }
}
pub fn command(id: u16) {
    let a = app();
    if a.quitting.get() {
        return;
    }
    let w = a.main.get();
    // While a blocking window is open, tray commands only bring it forward.
    if id == cmd::SHOW || !w.enabled() {
        return show();
    }
    let (sel, me) = (selection(), main_win());
    let first = sel.first().copied();
    if !enabled(id) {
        return;
    }
    match id {
        cmd::ADD => super::add_url::open(None),
        cmd::PASTE => {
            let t = if a.no_clipboard {
                None
            } else {
                clipboard::get_text(w)
            }
            .unwrap_or_default();
            match urls::extract(&t).as_slice() {
                [] => {}
                [one] => super::add_url::open(Some(one.clone())),
                _ => batch::open(urls::extract(&t)),
            }
        }
        cmd::BATCH => {
            let t = if a.no_clipboard {
                None
            } else {
                clipboard::get_text(w)
            }
            .unwrap_or_default();
            let v = urls::extract(&t);
            if v.is_empty() {
                small::notice(
                    "No addresses found",
                    "The clipboard has no http or https addresses.\n\n\
                     Copy some text that contains links, then choose this command again.",
                );
            } else {
                batch::open(v);
            }
        }
        cmd::EXPORT => export(w),
        cmd::IMPORT => import(w),
        cmd::EXIT => tray::quit(),
        cmd::STOP => {
            small::stop(w, sel);
        }
        cmd::STOP_ALL => small::stop_all(w),
        cmd::RESUME => resume(&sel),
        cmd::REDOWNLOAD => redownload(w, sel),
        cmd::NEW_LINK => first.into_iter().for_each(super::refresh::open),
        cmd::REMOVE => small::delete(w, sel),
        cmd::DELETE_DONE => {
            let n = a.with_list(|d, _| d.values().filter(|i| i.status == Status::Complete).count());
            let q = format!(
                "Remove {n} completed download{} from the list?\n\nThe downloaded files stay on the disk.",
                if n == 1 { "" } else { "s" }
            );
            if message_box(w, "Delete completed", &q, BoxKind::YesNoWarn) {
                a.send(Command::DeleteCompleted);
            }
        }
        cmd::FIND => {
            if let Some(f) = me.search.get() {
                f.focus();
                f.send(EM_SETSEL, 0, -1);
            }
        }
        cmd::SCHEDULER => super::scheduler::open(current_queue()),
        cmd::LIMIT_ON => set_limit(Some(a.ui().limit_kb)),
        cmd::LIMIT_OFF => set_limit(None),
        cmd::LIMIT_SET => {
            let on = a.settings().speed_limit.is_some();
            if let Some((on, kb)) = small::limiter(w, on, a.ui().limit_kb) {
                a.update_ui(|u| u.limit_kb = kb);
                set_limit(on.then_some(kb));
            }
        }
        cmd::POWER_OFF => {
            super::power::set(!super::power::on());
            w.invalidate();
        }
        cmd::OPTIONS => super::options::run(w),
        cmd::CATEGORIES => {
            a.update_ui(|u| u.show_categories = !u.show_categories);
            layout();
        }
        cmd::QUEUES | cmd::SORT | cmd::MENU => button_menu(id),
        cmd::ABOUT => small::about(w),
        cmd::KEYS => small::keys(w),
        cmd::DATA_FOLDER => shell::open_folder(a.data_dir.join("ui.json")),
        cmd::OPEN => {
            if let Some(i) = first.and_then(|i| a.download(i)) {
                shell::open_file(i.dir.join(i.file_name));
            }
        }
        cmd::OPEN_WITH => {
            if let Some(i) = first.and_then(|i| a.download(i)) {
                shell::open_with(i.dir.join(i.file_name));
            }
        }
        cmd::OPEN_FOLDER => {
            if let Some(i) = first.and_then(|i| a.download(i)) {
                shell::open_folder(i.dir.join(i.file_name));
            }
        }
        cmd::COPY_URL => {
            let v: Vec<_> = sel
                .iter()
                .filter_map(|i| a.download(*i))
                .map(|i| i.url)
                .collect();
            if a.no_clipboard {
                eprintln!("no-clipboard: would copy {v:?}");
            } else {
                clipboard::set_text(w, &v.join("\r\n"));
            }
        }
        cmd::PROPERTIES => first.into_iter().for_each(super::properties::open),
        cmd::PROGRESS => first.into_iter().for_each(super::progress::open),
        cmd::DEQUEUE => a.send(Command::SetQueue {
            ids: sel,
            queue: None,
        }),
        cmd::SELECT_ALL => {
            if let Some(l) = me.list.get() {
                lv::set_state(l, -1, LVIS_SELECTED, LVIS_SELECTED);
                l.focus();
            }
        }
        cmd::Q_START..cmd::Q_STOP => {
            if let Some(q) = queue_at(id, cmd::Q_START) {
                a.send(Command::StartQueue(q.id));
            }
        }
        cmd::Q_STOP..cmd::Q_ADD => {
            if let Some(q) = queue_at(id, cmd::Q_STOP) {
                small::stop_queue(w, q.id);
            }
        }
        cmd::Q_ADD.. => {
            if let Some(q) = queue_at(id, cmd::Q_ADD) {
                let ids = a.with_list(|d, _| {
                    let open =
                        |i: &DownloadId| d.get(i).is_some_and(|i| i.status != Status::Complete);
                    sel.into_iter().filter(open).collect()
                });
                a.send(Command::SetQueue {
                    ids,
                    queue: Some(q.id),
                });
            }
        }
        _ => {
            if let Some(s) = ARRANGE.get(id.wrapping_sub(cmd::ARRANGE) as usize) {
                sort_by(s.0);
            }
        }
    }
}
/// Starts the given downloads and shows progress when there is just one.
pub fn resume(ids: &[DownloadId]) {
    let a = app();
    // Those that wait for an answer go on once they get it.
    for id in ids {
        if a.download(*id)
            .is_some_and(|i| i.status == Status::WaitingUser)
        {
            prompts::show_for(*id);
        }
    }
    let ids_open: Vec<_> = ids
        .iter()
        .copied()
        .filter(|i| a.download(*i).is_some_and(|i| model::can_resume(&i.status)))
        .collect();
    if let (true, [one]) = (a.ui().show_progress, ids_open.as_slice()) {
        super::progress::open(*one);
    }
    if !ids_open.is_empty() {
        a.send(Command::Resume(ids_open));
    }
}
fn redownload(w: Wnd, ids: Vec<DownloadId>) {
    let a = app();
    let ids: Vec<_> = ids
        .into_iter()
        .filter(|i| {
            a.download(*i)
                .is_some_and(|i| i.status != Status::Assembling)
        })
        .collect();
    let partial = ids
        .iter()
        .filter(|i| {
            a.download(**i)
                .is_some_and(|i| i.status != Status::Complete && i.downloaded > 0)
        })
        .count();
    if partial > 0 {
        let q = format!(
            "Start again from the beginning?\n\nThe part already received for {partial} \
             unfinished download{} will be discarded.",
            if partial == 1 { "" } else { "s" }
        );
        if !message_box(w, "Redownload", &q, BoxKind::YesNoWarn) {
            return;
        }
    }
    a.send(Command::Redownload(ids));
}
fn set_limit(kb: Option<u64>) {
    let a = app();
    let mut s = a.settings();
    s.speed_limit = kb.map(|k| k * 1024);
    a.set_settings(s);
}
fn export(w: Wnd) {
    let a = app();
    let start = std::path::Path::new("downloads.txt");
    let filter = "Text files|*.txt|All files|*.*|";
    let Some(p) = shell::pick_save(w, "Export addresses", start, filter) else {
        return;
    };
    let q = format!("{} already exists.\n\nReplace it?", p.display());
    if p.exists() && !message_box(w, "Export addresses", &q, BoxKind::YesNoWarn) {
        return;
    }
    let text = a.with_list(|d, _| {
        d.values()
            .map(|i| format!("{}\r\n", i.url))
            .collect::<String>()
    });
    if let Err(e) = std::fs::write(&p, text) {
        message_box(
            w,
            "Export addresses",
            &format!("The file was not written.\n\n{e}"),
            BoxKind::Error,
        );
    }
}
fn import(w: Wnd) {
    let filter = "Text files|*.txt|All files|*.*|";
    let Some(p) = shell::pick_open(w, "Import addresses", filter) else {
        return;
    };
    let big = std::fs::metadata(&p).is_ok_and(|m| m.len() > 8 << 20);
    let read = if big {
        Err("The file is larger than 8 MB.".to_owned())
    } else {
        std::fs::read(&p).map_err(|e| e.to_string())
    };
    match read.map(|b| urls::extract(&String::from_utf8_lossy(&b))) {
        Ok(v) if !v.is_empty() => batch::open(v),
        Ok(_) => small::notice(
            "No addresses found",
            "The file has no http or https addresses.",
        ),
        Err(e) => small::notice("The file could not be read", &e),
    }
}
fn sort_by(s: SortBy) {
    app().update_ui(|u| {
        u.sort_desc = u.sort == s && !u.sort_desc;
        u.sort = s;
    });
    refresh();
}
// ---- Keeping the list current ----

/// Rebuilds the list, keeping the selection by download rather than by row.
pub fn refresh() {
    let me = main_win();
    let Some(l) = me.list.get() else { return };
    let u = app().ui();
    let new = app().with_list(|d, r| {
        let q = me.query.borrow();
        model::view(d, r, me.filter.get(), &q, u.sort, u.sort_desc)
    });
    if *me.view.borrow() != new {
        let sel: HashSet<DownloadId> = selection().into_iter().collect();
        let focus =
            lv::next(l, -1, LVNI_FOCUSED).and_then(|n| me.view.borrow().get(n as usize).copied());
        me.filling.set(true);
        lv::set_state(l, -1, 0, LVIS_SELECTED | LVIS_FOCUSED);
        me.view.replace(new.clone());
        l.send(LVM_SETITEMCOUNT, new.len(), LVSICF_NOSCROLL as isize);
        for (n, id) in new.iter().enumerate() {
            let mut s = 0;
            if sel.contains(id) {
                s |= LVIS_SELECTED;
            }
            if focus == Some(*id) {
                s |= LVIS_FOCUSED;
            }
            if s != 0 {
                lv::set_state(l, n as i32, s, s);
            }
        }
        me.filling.set(false);
        fit_column();
    }
    l.invalidate();
    if let Some(t) = me.tree.get() {
        t.invalidate();
    }
    if let Some(w) = me.w.get() {
        w.invalidate();
    }
    post_update();
}
/// Speeds changed: re-sort only if the order depends on them, and redraw what is on screen.
pub fn refresh_progress() {
    let me = main_win();
    let Some(l) = me.list.get() else { return };
    let still = {
        let mut t = me.tide.borrow_mut();
        t.pop_front();
        t.push_back(app().total_rate().1);
        t.iter().all(|n| *n == 0)
    };
    // One more picture after the last movement, so that it ends flat.
    if let (true, Some(w)) = (l.visible() && !(still && me.flat.get()), me.w.get()) {
        unsafe { InvalidateRect(w.0, &plan().speed, 0) };
    }
    me.flat.set(still);
    if !l.visible() || app().with_list(|_, r| r.is_empty()) {
        return;
    }
    if matches!(
        app().ui().sort,
        SortBy::Rate | SortBy::TimeLeft | SortBy::Status
    ) {
        return refresh();
    }
    let top = l.send(LVM_GETTOPINDEX, 0, 0) as usize;
    let page = l.send(LVM_GETCOUNTPERPAGE, 0, 0) as usize + 1;
    let rows: Vec<usize> = app().with_list(|_, r| {
        let v = me.view.borrow();
        (top..(top + page).min(v.len()))
            .filter(|n| r.contains_key(&v[*n]))
            .collect()
    });
    for n in rows {
        l.send(LVM_REDRAWITEMS, n, n as isize);
    }
}
fn post_update() {
    let me = main_win();
    if !me.update_posted.replace(true) {
        if let Some(w) = me.w.get() {
            w.post(WM_UPDATE, 0, 0);
        }
    }
}
pub fn queues_changed() {
    fill_tree();
    if let Some(t) = main_win().tree.get() {
        t.invalidate();
    }
    post_update();
}
fn fill_tree() {
    let me = main_win();
    let Some(t) = me.tree.get() else { return };
    let node = |head, text: &str, art, scope, category| Node {
        head,
        text: text.into(),
        art,
        filter: Filter { scope, category },
    };
    let mut v = vec![
        node(None, "All downloads", Art::All, Scope::All, None),
        node(None, "In progress", Art::Active, Scope::Unfinished, None),
        node(None, "Finished", Art::Finished, Scope::Finished, None),
    ];
    for (n, (c, art)) in KINDS.into_iter().enumerate() {
        v.push(node(
            (n == 0).then_some("Categories"),
            format::category(c),
            art,
            Scope::All,
            Some(c),
        ));
    }
    for (n, q) in app().queues().iter().enumerate() {
        let head = (n == 0).then_some("Queues");
        v.push(node(head, &q.name, Art::Queue, Scope::Queue(q.id), None));
    }
    // Leave it alone when only the running state changed.
    if *me.nodes.borrow() == v {
        return;
    }
    let cur = me.filter.get();
    let pick = v.iter().position(|n| n.filter == cur);
    if pick.is_none() {
        me.filter.set(Filter::default());
    }
    me.nodes.replace(v.clone());
    me.filling.set(true);
    set_redraw(t, false);
    t.send(TVM_DELETEITEM, 0, TVI_ROOT);
    let items: Vec<isize> = v
        .iter()
        .enumerate()
        .map(|(n, x)| lv::tree_insert(t, &x.text, n as isize, x.head.is_some()))
        .collect();
    t.send(
        TVM_SELECTITEM,
        TVGN_CARET as usize,
        items[pick.unwrap_or(0)],
    );
    t.send(TVM_ENSUREVISIBLE, 0, items[0]);
    set_redraw(t, true);
    me.filling.set(false);
    if pick.is_none() {
        refresh();
    }
}

// ---- Appearance ----

/// Everything the main window draws itself, in pixels at the present scale.
struct Plan {
    /// Side panel, or 0 when it is hidden.
    side: i32,
    title: RECT,
    search: RECT,
    tools: RECT,
    list: RECT,
    add: RECT,
    tree: RECT,
    speed: RECT,
}
fn plan() -> Plan {
    let me = main_win();
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let r = me.w.get().map_or(zero::<RECT>(), |w| w.client());
    let side = if app().ui().show_categories {
        s(SIDE)
    } else {
        0
    };
    let speed = s(104);
    let room = r.right - side;
    let find = s(230).min(room * 2 / 5);
    let pad = s(20);
    let tools = theme::rect(side + s(12), s(68), (room - s(24)).max(0), s(36));
    let top = tools.bottom + s(8);
    Plan {
        side,
        title: theme::rect(side + pad, s(12), (room - find - 3 * pad).max(0), s(50)),
        search: theme::rect(r.right - pad - find, s(18), find, s(32)),
        tools,
        list: theme::rect(side, top, room.max(0), (r.bottom - top).max(0)),
        add: theme::rect(s(14), s(66), s(SIDE - 28), s(36)),
        tree: theme::rect(0, s(114), side, (r.bottom - s(114) - speed).max(0)),
        speed: theme::rect(0, r.bottom - speed, side, speed),
    }
}
fn put(w: Option<Wnd>, r: &RECT) {
    if let Some(w) = w {
        w.place(r.left, r.top, r.right - r.left, r.bottom - r.top);
    }
}
/// Applies fonts and images for the current scale and colours.
fn restyle() {
    let me = main_win();
    let (Some(w), Some(tree), Some(list), Some(find)) =
        (me.w.get(), me.tree.get(), me.list.get(), me.search.get())
    else {
        return;
    };
    let dpi = me.dpi.get();
    let p = theme::pal();
    theme::caption(w, p.deep, p.deep_text);
    me.icons.borrow_mut().clear();
    me.file_icons.borrow_mut().clear();
    let body = theme::font(dpi, Face::Body) as usize;
    for c in [tree, list, find] {
        c.send(WM_SETFONT, body, 1);
    }
    if let Some(a) = me.add.get() {
        a.send(WM_SETFONT, theme::font(dpi, Face::Strong) as usize, 1);
    }
    tree.send(TVM_SETBKCOLOR, 0, p.deep as isize);
    tree.send(TVM_SETITEMHEIGHT, scale(NODE, dpi) as usize, 0);
    list.send(LVM_SETBKCOLOR, 0, p.bg as isize);
    // The height of a row is that of its picture, so there is an empty one.
    let rows = ImageList::blank(scale(ROW, dpi));
    list.send(LVM_SETIMAGELIST, LVSIL_SMALL as usize, rows.0);
    me.rows.replace(Some(rows));
    fill_tools();
    layout();
    set_redraw(w, true);
}
fn layout() {
    let me = main_win();
    let (Some(w), Some(tree), Some(find)) = (me.w.get(), me.tree.get(), me.search.get()) else {
        return;
    };
    if w.client().right == 0 {
        return;
    }
    let p = plan();
    let d = me.dpi.get();
    tree.show(p.side > 0);
    if let Some(a) = me.add.get() {
        a.show(p.side > 0);
    }
    put(me.add.get(), &p.add);
    put(me.tree.get(), &p.tree);
    put(me.list.get(), &p.list);
    // The words go when there is no room for them; the pictures and tips stay.
    let room = p.tools.right - p.tools.left;
    let short = room < me.tools_width.get();
    if me.short_tools.replace(short) != short {
        fill_tools();
    }
    put(me.tool.get(), &p.tools);
    let (h, left) = (scale(18, d), scale(34, d));
    let r = RECT {
        left: p.search.left + left,
        top: p.search.top + (p.search.bottom - p.search.top - h) / 2,
        right: p.search.right - scale(10, d),
        bottom: 0,
    };
    find.place(r.left, r.top, (r.right - r.left).max(0), h);
    fit_column();
    w.invalidate();
}
/// The one column is as wide as the list.
fn fit_column() {
    if let Some(l) = main_win().list.get() {
        let cw = l.client().right;
        if l.send(LVM_GETCOLUMNWIDTH, 0, 0) as i32 != cw {
            l.send(LVM_SETCOLUMNWIDTH, 0, cw as isize);
        }
    }
}
/// Puts the buttons in anew, so that their widths are measured again.
fn fill_tools() {
    let me = main_win();
    let Some(tool) = me.tool.get() else { return };
    let dpi = me.dpi.get();
    let short = me.short_tools.get();
    tool.send(WM_SETFONT, theme::font(dpi, Face::Body) as usize, 0);
    let px = scale(16, dpi);
    let blank = ImageList::blank(px);
    tool.send(TB_SETIMAGELIST, 0, blank.0);
    me.tool_size.replace(Some(blank));
    tool.send(
        TB_SETPADDING,
        0,
        (scale(18, dpi) | scale(16, dpi) << 16) as isize,
    );
    while tool.send(TB_BUTTONCOUNT, 0, 0) > 0 {
        tool.send(TB_DELETEBUTTON, 0, 0);
    }
    let texts = TOOLS.map(|t| wide(t.1));
    let b: Vec<TBBUTTON> = TOOLS
        .iter()
        .enumerate()
        .map(|(n, (id, ..))| {
            let mut style = BTNS_BUTTON;
            if matches!(*id, cmd::QUEUES | cmd::SORT | cmd::MENU) {
                style |= BTNS_WHOLEDROPDOWN;
            }
            if !short {
                style |= BTNS_SHOWTEXT | BTNS_AUTOSIZE;
            }
            TBBUTTON {
                iBitmap: 0,
                idCommand: *id as i32,
                fsState: TBSTATE_ENABLED as u8,
                fsStyle: style as u8,
                iString: texts[n].as_ptr() as isize,
                ..zero()
            }
        })
        .collect();
    tool.send(TB_ADDBUTTONSW, b.len(), b.as_ptr() as isize);
    tool.send(
        TB_SETBUTTONSIZE,
        0,
        (scale(34, dpi) << 16 | scale(34, dpi)) as isize,
    );
    if !short {
        let mut r = zero::<RECT>();
        tool.send(TB_GETITEMRECT, TOOLS.len() - 1, &mut r as *mut _ as isize);
        me.tools_width.set(r.right);
    }
    update_tools();
}
/// A picture in one colour, made once.
fn picture(dc: HDC, art: Art, px: i32, color: u32, x: i32, y: i32) {
    let me = main_win();
    let mut v = me.icons.borrow_mut();
    let i = v
        .entry((art as u8, px, color))
        .or_insert_with(|| icons::tinted(art, px, color));
    unsafe { DrawIconEx(dc, x, y, i.0, px, px, 0, null_mut(), DI_NORMAL) };
}
fn paint(w: Wnd) {
    let me = main_win();
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let (l, p) = (plan(), theme::pal());
    let font = |f| theme::font(d, f);
    let (files, busy) = me.summary();
    gdi::paint_buffered(w, |dc, r| {
        gdi::fill(dc, &r, p.bg);
        let mut t = l.title;
        t.bottom = t.top + s(28);
        theme::line_text(dc, font(Face::Title), &me.heading(), t, p.text);
        t.top = t.bottom;
        t.bottom = l.title.bottom;
        let mut under = format!("{files} file{}", if files == 1 { "" } else { "s" });
        if busy > 0 {
            under += &format!(", {busy} downloading");
        }
        theme::line_text(dc, font(Face::Body), &under, t, p.muted);
        theme::round(dc, &l.search, s(8), p.soft);
        let on = me
            .search
            .get()
            .is_some_and(|e| unsafe { GetFocus() } == e.0);
        theme::ring(
            dc,
            &l.search,
            s(8),
            if on { p.accent } else { p.line },
            if on { 2 } else { 1 },
        );
        picture(
            dc,
            Art::Search,
            s(16),
            p.muted,
            l.search.left + s(11),
            l.search.top + s(8),
        );
        if l.side == 0 {
            return;
        }
        gdi::fill(dc, &theme::rect(0, 0, l.side, r.bottom), p.deep);
        if p.contrast {
            gdi::fill(dc, &theme::rect(l.side - 1, 0, 1, r.bottom), p.line);
        }
        picture_app(dc, s(30), s(16), s(18));
        let n = theme::rect(s(56), s(16), l.side - s(64), s(34));
        theme::line_text(dc, font(Face::Title), "Tidepull", n, p.deep_text);
        paint_speed(dc, &l.speed);
    });
}
fn picture_app(dc: HDC, px: i32, x: i32, y: i32) {
    let me = main_win();
    let mut v = me.icons.borrow_mut();
    let i = v
        .entry((Art::App as u8, px, 0))
        .or_insert_with(|| icons::icon(Art::App, px));
    unsafe { DrawIconEx(dc, x, y, i.0, px, px, 0, null_mut(), DI_NORMAL) };
}
/// The tide: total speed over the last half minute.
fn paint_speed(dc: HDC, r: &RECT) {
    let me = main_win();
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let p = theme::pal();
    let now = app().total_rate().1;
    let v = me.tide.borrow();
    let most = v.iter().copied().max().unwrap_or(0).max(64 * 1024) as f32;
    let shape: Vec<f32> = v.iter().map(|n| *n as f32 / most * 0.94).collect();
    let sea = theme::rect(0, r.top + s(50), r.right, s(54));
    theme::area(dc, &sea, &shape, p.tide, s(2) as f32);
    gdi::fill(
        dc,
        &theme::rect(s(14), r.top, r.right - s(28), 1),
        p.deep_line,
    );
    let speed = match now {
        0 => "Idle".into(),
        n => format::rate(n),
    };
    let t = theme::rect(s(18), r.top + s(10), r.right - s(36), s(22));
    theme::line_text(dc, theme::font(d, Face::Name), &speed, t, p.deep_text);
    let limit = match app().settings().speed_limit {
        _ if super::power::on() => "PC shuts down when finished".into(),
        Some(l) => format!("Limited to {}", format::rate(l)),
        None => "No speed limit".into(),
    };
    let t = theme::rect(s(18), r.top + s(31), r.right - s(36), s(18));
    theme::line_text(dc, theme::font(d, Face::Small), &limit, t, p.deep_muted);
}
unsafe fn draw_tool(lp: isize) -> isize {
    let t = &*(lp as *const NMTBCUSTOMDRAW);
    let c = &t.nmcd;
    let p = theme::pal();
    let me = main_win();
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    match c.dwDrawStage {
        CDDS_PREERASE => {
            if let Some(w) = me.tool.get() {
                gdi::fill(c.hdc, &w.client(), p.bg);
            }
            CDRF_SKIPDEFAULT as isize
        }
        CDDS_PREPAINT => {
            // The control also asks before drawing a part of itself, without erasing first.
            gdi::fill(c.hdc, &c.rc, p.bg);
            CDRF_NOTIFYITEMDRAW as isize
        }
        CDDS_ITEMPREPAINT => {
            let id = c.dwItemSpec as u16;
            let Some((_, name, art)) = TOOLS.iter().find(|x| x.0 == id) else {
                return CDRF_DODEFAULT as isize;
            };
            let on = c.uItemState & CDIS_DISABLED == 0;
            let r = theme::rect(
                c.rc.left + 1,
                c.rc.top,
                c.rc.right - c.rc.left - 2,
                c.rc.bottom - c.rc.top,
            );
            gdi::fill(c.hdc, &c.rc, p.bg);
            if on && c.uItemState & (CDIS_HOT | CDIS_SELECTED) != 0 {
                let down = c.uItemState & CDIS_SELECTED != 0;
                theme::round(c.hdc, &r, s(6), if down { p.pick } else { p.soft });
                if p.contrast {
                    theme::ring(c.hdc, &r, s(6), p.accent, 1);
                }
            }
            let ink = match on {
                true => p.text,
                false if p.contrast => GetSysColor(COLOR_GRAYTEXT),
                false => gdi::rgb(168, 181, 185),
            };
            let tint = match id {
                _ if !on => ink,
                cmd::RESUME => p.accent,
                _ => ink,
            };
            let px = s(16);
            let mid = r.top + (r.bottom - r.top - px) / 2;
            let left = if me.short_tools.get() {
                (r.right - r.left - px) / 2
            } else {
                s(9)
            };
            picture(c.hdc, *art, px, tint, r.left + left, mid);
            if !me.short_tools.get() {
                let mut t = r;
                t.left += s(9) + px + s(7);
                let how = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
                let f = theme::font(d, Face::Body);
                theme::text(c.hdc, f, name, t, ink, how);
                if matches!(id, cmd::QUEUES | cmd::SORT) {
                    let px = s(10);
                    let x = t.left + theme::width(c.hdc, f, name) + s(6);
                    picture(
                        c.hdc,
                        Art::Down,
                        px,
                        p.muted,
                        x,
                        r.top + (r.bottom - r.top - px) / 2 + 1,
                    );
                }
            }
            CDRF_SKIPDEFAULT as isize
        }
        _ => CDRF_DODEFAULT as isize,
    }
}
unsafe fn draw_node(lp: isize) -> isize {
    let c = &(*(lp as *const NMTVCUSTOMDRAW)).nmcd;
    match c.dwDrawStage {
        CDDS_PREPAINT => return CDRF_NOTIFYITEMDRAW as isize,
        CDDS_ITEMPREPAINT => {}
        _ => return CDRF_DODEFAULT as isize,
    }
    let me = main_win();
    let (Some(t), nodes) = (me.tree.get(), me.nodes.borrow()) else {
        return CDRF_DODEFAULT as isize;
    };
    let Some(n) = nodes.get(c.lItemlParam as usize) else {
        return CDRF_DODEFAULT as isize;
    };
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let p = theme::pal();
    let mut r = c.rc;
    r.left = 0;
    r.right = t.client().right;
    if r.bottom <= r.top {
        return CDRF_SKIPDEFAULT as isize;
    }
    gdi::fill(c.hdc, &r, p.deep);
    if let Some(h) = n.head {
        // The first of a group is twice as high and carries the heading.
        let t = theme::rect(s(18), r.bottom - s(NODE) - s(23), r.right - s(36), s(20));
        theme::line_text(c.hdc, theme::font(d, Face::Small), h, t, p.deep_muted);
        r.top = r.bottom - s(NODE);
    }
    let on = n.filter == me.filter.get();
    let pill = theme::rect(s(10), r.top + 1, r.right - s(20), r.bottom - r.top - 2);
    if on {
        theme::round(c.hdc, &pill, s(7), p.deep_pick);
        if p.contrast
            || (GetFocus() == t.0 && t.send(WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS == 0)
        {
            theme::ring(c.hdc, &pill, s(7), p.tide, s(1).max(1));
        }
    }
    let running = matches!(n.filter.scope, Scope::Queue(q)
        if app().queues().iter().any(|x| x.id == q && x.running));
    let ink = if on || running { p.tide } else { p.deep_muted };
    picture(
        c.hdc,
        n.art,
        s(16),
        ink,
        s(20),
        r.top + (r.bottom - r.top - s(16)) / 2,
    );
    let count = app().with_list(|d, _| d.values().filter(|i| n.filter.accepts(i)).count());
    let small = theme::font(d, Face::Small);
    let mut right = r.right - s(20);
    if count > 0 {
        let c1 = count.to_string();
        let w = theme::width(c.hdc, small, &c1);
        let t = theme::rect(right - w, r.top, w + 1, r.bottom - r.top);
        theme::line_text(c.hdc, small, &c1, t, p.deep_muted);
        right -= w + s(8);
    }
    let f = theme::font(d, if on { Face::Strong } else { Face::Body });
    let t = RECT {
        left: s(46),
        right,
        ..r
    };
    theme::line_text(c.hdc, f, &n.text, t, p.deep_text);
    CDRF_SKIPDEFAULT as isize
}
unsafe fn draw_row(lp: isize) -> isize {
    let c = &(*(lp as *const NMLVCUSTOMDRAW)).nmcd;
    let me = main_win();
    let Some(l) = me.list.get() else {
        return CDRF_DODEFAULT as isize;
    };
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let p = theme::pal();
    match c.dwDrawStage {
        CDDS_PREPAINT => {
            if me.view.borrow().is_empty() {
                paint_empty(c.hdc, &l.client());
            }
            return CDRF_NOTIFYITEMDRAW as isize;
        }
        CDDS_ITEMPREPAINT => {}
        _ => return CDRF_DODEFAULT as isize,
    }
    let n = c.dwItemSpec;
    let Some(id) = me.view.borrow().get(n).copied() else {
        return CDRF_SKIPDEFAULT as isize;
    };
    let Some(v) = me.row(id) else {
        return CDRF_SKIPDEFAULT as isize;
    };
    let mut r = zero::<RECT>();
    r.left = LVIR_BOUNDS as i32;
    l.send(LVM_GETITEMRECT, n, &mut r as *mut _ as isize);
    r.left = 0;
    r.right = l.client().right;
    let state = l.send(LVM_GETITEMSTATE, n, (LVIS_SELECTED | LVIS_FOCUSED) as isize) as u32;
    let picked = state & LVIS_SELECTED != 0;
    let hot = c.uItemState & CDIS_HOT != 0;
    let dc = c.hdc;
    gdi::fill(dc, &r, p.bg);
    let card = theme::rect(
        s(10),
        r.top + s(2),
        r.right - s(20),
        r.bottom - r.top - s(4),
    );
    if picked || hot {
        theme::round(dc, &card, s(8), if picked { p.pick } else { p.soft });
    } else {
        gdi::fill(
            dc,
            &theme::rect(s(64), r.bottom - 1, r.right - s(84), 1),
            p.line,
        );
    }
    let keys = GetFocus() == l.0 && l.send(WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS == 0;
    if (p.contrast && picked) || (keys && state & LVIS_FOCUSED != 0) {
        theme::ring(dc, &card, s(8), p.accent, s(1).max(1));
    }
    let px = s(32);
    let y = r.top + (r.bottom - r.top - px) / 2;
    me.file_icon(dc, &v.name, s(20), y, px);

    let (left, right) = (s(64), r.right - s(22));
    let ink = match v.mood {
        Mood::Calm => p.muted,
        Mood::Busy => p.accent,
        Mood::Done => p.ok,
        Mood::Bad => p.bad,
    };
    let strong = theme::font(d, Face::Strong);
    let bw = theme::width(dc, strong, &v.badge).min((right - left) / 2);
    // With a bar the words move up a little to make room for it.
    let top = r.top + if v.part.is_some() { s(8) } else { s(12) };
    let b = theme::rect(right - bw, top, bw + 1, s(20));
    theme::line_text(dc, strong, &v.badge, b, ink);
    let t = theme::rect(left, top, right - bw - s(16) - left, s(20));
    theme::line_text(dc, strong, &v.name, t, p.text);
    let t = theme::rect(left, top + s(20), right - left, s(18));
    theme::line_text(
        dc,
        theme::font(d, Face::Body),
        &v.detail,
        t,
        if v.mood == Mood::Bad { p.bad } else { p.muted },
    );
    if let Some(n) = v.part {
        let b = theme::rect(left, r.bottom - s(13), right - left, s(4));
        theme::round(dc, &b, s(2), p.track);
        if p.contrast {
            theme::ring(dc, &b, s(2), p.line, 1);
        }
        let w = ((right - left) as i64 * n as i64 / 1000) as i32;
        if w > 0 {
            let color = if v.mood == Mood::Busy {
                p.accent
            } else {
                gdi::rgb(131, 160, 166)
            };
            let color = if p.contrast { p.accent } else { color };
            theme::round(
                dc,
                &theme::rect(left, b.top, w.max(s(4)), s(4)),
                s(2),
                color,
            );
        }
    }
    CDRF_SKIPDEFAULT as isize
}
fn paint_empty(dc: HDC, r: &RECT) {
    let me = main_win();
    let d = me.dpi.get();
    let s = |v| scale(v, d);
    let p = theme::pal();
    gdi::fill(dc, r, p.bg);
    let searching = !me.query.borrow().is_empty();
    let none = app().with_list(|d, _| d.is_empty());
    let (art, head, more) = match () {
        _ if searching => (
            Art::Search,
            "Nothing matches",
            "Try fewer words, or press Esc to clear the search.",
        ),
        _ if none => (
            Art::All,
            "No downloads yet",
            "Copy a link and press Ctrl+V, or choose New download.",
        ),
        _ => (
            Art::All,
            "Nothing here",
            "Downloads of this kind will appear in this list.",
        ),
    };
    let y = r.top + ((r.bottom - r.top) / 2 - s(70)).max(s(8));
    let px = s(40);
    picture(dc, art, px, p.accent, (r.right - px) / 2, y);
    let how = DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_END_ELLIPSIS | DT_NOPREFIX;
    let t = theme::rect(s(10), y + px + s(12), r.right - s(20), s(24));
    theme::text(dc, theme::font(d, Face::Name), head, t, p.text, how);
    let t = theme::rect(s(10), t.bottom + s(2), r.right - s(20), s(20));
    theme::text(dc, theme::font(d, Face::Body), more, t, p.muted, how);
}
impl Main {
    fn heading(&self) -> String {
        let f = self.filter.get();
        let n = self.nodes.borrow();
        n.iter()
            .find(|n| n.filter == f)
            .map_or("All downloads".into(), |n| n.text.clone())
    }
    /// Files in view, and how many of them are being received.
    fn summary(&self) -> (usize, usize) {
        let v = self.view.borrow();
        let busy = |d: &model::Downloads| {
            let on = |i: &&DownloadId| d.get(i).is_some_and(|i| i.status == Status::Downloading);
            v.iter().filter(on).count()
        };
        (v.len(), app().with_list(|d, _| busy(d)))
    }
    fn row(&self, id: DownloadId) -> Option<model::Row> {
        let q = app().queues();
        app().with_list(|d, r| {
            let i = d.get(&id)?;
            let name = q.iter().find(|q| Some(q.id) == i.queue);
            Some(model::row(i, r, name.map(|q| q.name.as_str())))
        })
    }
    fn file_icon(&self, dc: HDC, name: &str, x: i32, y: i32, px: i32) {
        let ext = urls::extension(name);
        let mut v = self.file_icons.borrow_mut();
        let i = v
            .entry(ext)
            .or_insert_with_key(|e| shell::type_icon(&format!("x.{e}"), true));
        unsafe { DrawIconEx(dc, x, y, i.0, px, px, 0, null_mut(), DI_NORMAL) };
    }
}
pub fn save_layout() {
    let Some(w) = main_win().w.get() else { return };
    let mut p = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..zero()
    };
    unsafe { GetWindowPlacement(w.0, &mut p) };
    let r = p.rcNormalPosition;
    // Placement uses work-area coordinates; on a top or left task bar that is a small shift.
    let max = p.showCmd == SW_SHOWMAXIMIZED as u32 || p.flags & WPF_RESTORETOMAXIMIZED != 0;
    app().update_ui(|u| {
        u.window = Some([r.left, r.top, r.right, r.bottom]);
        u.maximized = max;
    });
}

fn on_create(w: Wnd) {
    let me = main_win();
    me.w.set(Some(w));
    me.dpi.set(w.dpi());
    let child = WS_CHILD | WS_VISIBLE;
    let none = (0, 0, 0, 0);
    let add = create_window(
        "Button",
        "New download",
        child | WS_TABSTOP,
        0,
        none,
        w,
        cmd::ADD as usize,
    );
    theme::primary_on_deep(add);
    let vs = child | WS_TABSTOP | TVS_FULLROWSELECT | TVS_SHOWSELALWAYS | TVS_DISABLEDRAGDROP;
    let tree = create_window("SysTreeView32", "Show", vs, 0, none, w, ID_TREE);
    unsafe { SetWindowTheme(tree.0, windows_sys::core::w!("DarkMode_Explorer"), null()) };
    let x = TVS_EX_DOUBLEBUFFER;
    tree.send(TVM_SETEXTENDEDSTYLE, x as usize, x as isize);
    let es = child | WS_TABSTOP | ES_AUTOHSCROLL as u32;
    let find = create_window("Edit", "", es, 0, none, w, ID_SEARCH);
    find.send(
        EM_SETCUEBANNER,
        1,
        wide("Search downloads").as_ptr() as isize,
    );
    let ts = child
        | TBSTYLE_FLAT
        | TBSTYLE_LIST
        | TBSTYLE_TOOLTIPS
        | TBSTYLE_CUSTOMERASE
        | (CCS_NORESIZE | CCS_NOPARENTALIGN | CCS_NODIVIDER) as u32;
    let tool = create_window("ToolbarWindow32", "Toolbar", ts, 0, none, w, ID_TOOL);
    tool.send(TB_BUTTONSTRUCTSIZE, size_of::<TBBUTTON>(), 0);
    let x = TBSTYLE_EX_MIXEDBUTTONS | TBSTYLE_EX_DOUBLEBUFFER;
    tool.send(TB_SETEXTENDEDSTYLE, 0, x as isize);
    let ls = child
        | WS_TABSTOP
        | LVS_REPORT
        | LVS_OWNERDATA
        | LVS_SHOWSELALWAYS
        | LVS_NOCOLUMNHEADER
        | LVS_SHAREIMAGELISTS;
    let list = create_window("SysListView32", "Downloads", ls, 0, none, w, ID_LIST);
    lv::style(list, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
    lv::column(list, 0, "Download", 100, false);
    me.add.set(Some(add));
    me.tool.set(Some(tool));
    me.tree.set(Some(tree));
    me.list.set(Some(list));
    me.search.set(Some(find));
    restyle();
    fill_tree();
    refresh();
    list.focus();
}

fn in_rect(r: &RECT, p: (i32, i32)) -> bool {
    p.0 >= r.left && p.0 < r.right && p.1 >= r.top && p.1 < r.bottom
}
fn activate(id: DownloadId) {
    let Some(i) = app().download(id) else { return };
    match i.status {
        Status::Complete => shell::open_file(i.dir.join(i.file_name)),
        // Bring back the question it is waiting for.
        Status::WaitingUser if prompts::show_for(id) => {}
        s if model::is_active(&s) => super::progress::open(id),
        _ => super::properties::open(id),
    }
}
fn context_menu(w: Wnd, lp: isize) {
    use M::*;
    let me = main_win();
    let Some(l) = me.list.get() else { return };
    let sel = selection();
    let mut at = point_of(lp);
    if lp == -1 {
        // Opened from the keyboard: put it at the focused row.
        let mut r = RECT {
            left: LVIR_LABEL as i32,
            ..zero()
        };
        let row = lv::next(l, -1, LVNI_FOCUSED).unwrap_or(0);
        l.send(LVM_GETITEMRECT, row as usize, &mut r as *mut _ as isize);
        let mut p = POINT {
            x: r.left,
            y: r.bottom,
        };
        unsafe { ClientToScreen(l.0, &mut p) };
        at = (p.x, p.y);
    }
    let c = |id, s: &str| Cmd(id, s.into());
    if sel.is_empty() {
        let v = vec![
            c(cmd::ADD, "&New download..."),
            c(cmd::BATCH, "New downloads from the clip&board..."),
            Sep,
            c(cmd::SELECT_ALL, "&Select all"),
        ];
        if let Some(id) = popup(w, v, at, None) {
            command(id);
        }
        return;
    }
    let caps = selected_caps();
    let active = sel.len() == 1
        && app()
            .download(sel[0])
            .is_some_and(|i| model::is_active(&i.status));
    let v = vec![
        c(cmd::OPEN, "&Open"),
        c(cmd::OPEN_WITH, "Open &with..."),
        c(cmd::OPEN_FOLDER, "Open &folder"),
        Sep,
        c(cmd::PROGRESS, "Show pro&gress"),
        c(cmd::RESUME, "Resu&me"),
        c(cmd::STOP, "&Pause"),
        c(cmd::REDOWNLOAD, "&Download again"),
        c(cmd::NEW_LINK, "Get a &new link..."),
        c(cmd::REMOVE, "&Remove..."),
        Sep,
        Sub("Add to &queue".into(), queue_items(cmd::Q_ADD)),
        c(cmd::DEQUEUE, "Remove from q&ueue"),
        Sep,
        c(cmd::COPY_URL, "&Copy address"),
        c(cmd::PROPERTIES, "Proper&ties"),
    ];
    let default = match () {
        _ if caps.open => Some(cmd::OPEN),
        _ if active => Some(cmd::PROGRESS),
        _ if caps.one => Some(cmd::PROPERTIES),
        _ => None,
    };
    if let Some(id) = popup(w, v, at, default) {
        command(id);
    }
}

unsafe fn on_notify(w: Wnd, lp: isize) -> isize {
    let me = main_win();
    let h = &*(lp as *const NMHDR);
    let from = h.idFrom;
    match h.code {
        NM_CUSTOMDRAW if from == ID_LIST => return draw_row(lp),
        NM_CUSTOMDRAW if from == ID_TREE => return draw_node(lp),
        NM_CUSTOMDRAW if from == ID_TOOL => return draw_tool(lp),
        NM_CUSTOMDRAW => return theme::button(h, lp).unwrap_or(0),
        LVN_GETDISPINFOW if from == ID_LIST => {
            // Read out by screen readers; what is seen comes from `draw_row`.
            let i = &mut (*(lp as *mut NMLVDISPINFOW)).item;
            let id = me.view.borrow().get(i.iItem as usize).copied();
            if i.mask & LVIF_TEXT != 0 && !i.pszText.is_null() && i.cchTextMax > 0 {
                if let Some(r) = id.and_then(|id| me.row(id)) {
                    copy_wide(
                        std::slice::from_raw_parts_mut(i.pszText, i.cchTextMax as usize),
                        &format!("{}, {}, {}", r.name, r.badge, r.detail),
                    );
                }
            }
        }
        LVN_ODFINDITEMW if from == ID_LIST => {
            let f = &*(lp as *const NMLVFINDITEMW);
            if f.lvfi.flags & (LVFI_STRING | LVFI_PARTIAL) == 0 || f.lvfi.psz.is_null() {
                return -1;
            }
            let n = (0..260).take_while(|&k| *f.lvfi.psz.add(k) != 0).count();
            let t =
                String::from_utf16_lossy(std::slice::from_raw_parts(f.lvfi.psz, n)).to_lowercase();
            let v = me.view.borrow();
            let hit = app().with_list(|d, _| {
                (0..v.len())
                    .map(|k| (f.iStart.max(0) as usize + k) % v.len())
                    .find(|&k| {
                        d.get(&v[k])
                            .is_some_and(|i| i.file_name.to_lowercase().starts_with(&t))
                    })
            });
            return hit.map_or(-1, |n| n as isize);
        }
        LVN_ITEMCHANGED | LVN_ODSTATECHANGED if from == ID_LIST && !me.filling.get() => {
            post_update()
        }
        NM_DBLCLK if from == ID_LIST => {
            let n = (*(lp as *const NMITEMACTIVATE)).iItem;
            let id = me.view.borrow().get(n as usize).copied();
            if let Some(id) = id {
                activate(id);
            }
        }
        NM_RETURN if from == ID_LIST && !key_down(VK_CONTROL) => {
            if let [one] = selection().as_slice() {
                activate(*one);
            }
        }
        TVN_SELCHANGEDW if from == ID_TREE && !me.filling.get() => {
            let n = (*(lp as *const NMTREEVIEWW)).itemNew.lParam as usize;
            let f = me.nodes.borrow().get(n).map(|n| n.filter);
            if let Some(f) = f {
                me.filter.set(f);
                refresh();
            }
        }
        NM_RCLICK if from == ID_TREE => tree_menu(w),
        TBN_DROPDOWN if from == ID_TOOL => {
            button_menu((*(lp as *const NMTOOLBARW)).iItem as u16);
            return TBDDRET_DEFAULT as isize;
        }
        _ => {}
    }
    0
}
/// Right-click on a queue in the tree: start, stop or edit it.
fn tree_menu(w: Wnd) {
    let me = main_win();
    let Some(t) = me.tree.get() else { return };
    let mut h = zero::<TVHITTESTINFO>();
    let mut p = zero::<POINT>();
    unsafe {
        GetCursorPos(&mut p);
        h.pt = p;
        ScreenToClient(t.0, &mut h.pt);
    }
    let item = t.send(TVM_HITTEST, 0, &mut h as *mut _ as isize);
    if item == 0 {
        return;
    }
    t.send(TVM_SELECTITEM, TVGN_CARET as usize, item);
    let Scope::Queue(q) = me.filter.get().scope else {
        return;
    };
    let Some(n) = app().queues().iter().position(|x| x.id == q) else {
        return;
    };
    let v = vec![
        M::Cmd(cmd::Q_START + n as u16, "&Start queue".into()),
        M::Cmd(cmd::Q_STOP + n as u16, "S&top queue".into()),
        M::Sep,
        M::Cmd(cmd::SCHEDULER, "S&chedule...".into()),
    ];
    if let Some(id) = popup(w, v, (p.x, p.y), None) {
        command(id);
    }
}

fn close(w: Wnd) {
    let a = app();
    if !a.ui().close_to_tray {
        return tray::quit();
    }
    save_layout();
    w.show(false);
    if !a.ui().tray_notice_shown {
        a.update_ui(|u| u.tray_notice_shown = true);
        small::notice(
            "Tidepull is still running",
            "Closing the window keeps Tidepull in the notification area next to the clock, so \
             downloads and schedules go on.\n\nTo close it completely, right-click its icon there \
             and choose Exit. You can change this on the General page of Options.",
        );
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let w = Wnd(h);
    let me = main_win();
    match msg {
        WM_CREATE => {
            let (big, small) = ICONS
                .with_borrow(|i| i.as_ref().map(|i| (i.0 .0, i.1 .0)))
                .unwrap_or((null_mut(), null_mut()));
            w.send(WM_SETICON, ICON_BIG as usize, big as isize);
            w.send(WM_SETICON, ICON_SMALL as usize, small as isize);
            on_create(w);
        }
        WM_SIZE if wp != SIZE_MINIMIZED as usize => layout(),
        WM_GETMINMAXINFO => {
            let m = &mut *(lp as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT {
                x: scale(620, w.dpi()),
                y: scale(420, w.dpi()),
            };
        }
        WM_PAINT => paint(w),
        WM_SETFOCUS => {
            if let Some(l) = me.list.get() {
                l.focus();
            }
        }
        WM_ERASEBKGND => return 1,
        WM_CTLCOLOREDIT => {
            let p = theme::pal();
            SetTextColor(wp as HDC, p.text);
            SetBkColor(wp as HDC, p.soft);
            return theme::brush(p.soft);
        }
        WM_COMMAND if loword(wp) as usize == ID_SEARCH => match hiword(wp) {
            EN_CHANGE => {
                let t = Wnd(lp as HWND).text();
                me.query.replace(t.trim().into());
                refresh();
            }
            EN_SETFOCUS | EN_KILLFOCUS => w.invalidate(),
            _ => {}
        },
        WM_COMMAND => {
            // A click on a button must not leave the keys there.
            if let (true, Some(l)) = (lp != 0, me.list.get()) {
                l.focus();
            }
            command(loword(wp) as u16)
        }
        // Alt or F10 alone: there is no menu bar, so open the menu.
        WM_SYSCOMMAND if wp & 0xfff0 == SC_KEYMENU as usize && lp == 0 => button_menu(cmd::MENU),
        WM_NOTIFY => return on_notify(w, lp),
        WM_CONTEXTMENU if Some(Wnd(wp as HWND)) == me.list.get() => context_menu(w, lp),
        WM_UPDATE => update_tools(),
        WM_LBUTTONDOWN if in_rect(&plan().speed, point_of(lp)) => {
            let mut p = zero::<POINT>();
            GetCursorPos(&mut p);
            if let Some(id) = popup(w, limiter_items(), (p.x, p.y), None) {
                command(id);
            }
        }
        WM_LBUTTONDOWN if in_rect(&plan().search, point_of(lp)) => command(cmd::FIND),
        WM_DPICHANGED => {
            me.dpi.set(loword(wp));
            restyle();
            let r = &*(lp as *const RECT);
            w.place(r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            theme::refresh();
            restyle();
            return DefWindowProcW(h, msg, wp, lp);
        }
        WM_CLOSE => close(w),
        WM_QUERYENDSESSION => return 1,
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_ids_are_unique_and_mnemonics_do_not_clash() {
        fn walk(v: &[M], ids: &mut Vec<u16>) {
            let mut keys = vec![];
            for m in v {
                let t = match m {
                    M::Cmd(id, t) => {
                        ids.push(*id);
                        t
                    }
                    M::Sub(t, v) => {
                        walk(v, ids);
                        t
                    }
                    M::Sep => continue,
                };
                let k = t.split_once('&').map(|x| x.1[..1].to_lowercase());
                assert!(k.is_some(), "{t} has no mnemonic");
                assert!(!keys.contains(&k), "{t} repeats a mnemonic");
                keys.push(k);
            }
        }
        let mut ids = vec![];
        walk(&main_menu(vec![], vec![]), &mut ids);
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}
