pub mod add_url;
pub mod batch;
pub mod browser;
pub mod complete;
pub mod file_info;
pub mod handed;
pub mod main_window;
pub mod options;
pub mod power;
pub mod progress;
pub mod prompts;
pub mod properties;
pub mod refresh;
pub mod scheduler;
pub mod segment_bar;
pub mod small;
pub mod tool;
pub mod tray;
pub mod video;

use crate::win32::gdi::Icon;
use crate::win32::Wnd;
use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL as C, IDOK as O, STM_SETICON};

pub const IDOK: i32 = O;
pub const IDCANCEL: i32 = C;

/// Puts an icon in a static control. The caller keeps the icon alive.
pub fn set_icon(w: Wnd, id: i32, i: &Icon) {
    w.item(id).send(STM_SETICON, i.0 as usize, 0);
}

#[cfg(test)]
mod tests {
    use crate::win32::template::{layout_faults, parse, Template};

    fn all() -> Vec<(&'static str, Template)> {
        let mut v = vec![
            ("add_url", super::add_url::template()),
            ("batch", super::batch::template()),
            ("complete", super::complete::template()),
            ("complete list", super::complete::list_template()),
            ("file_info", super::file_info::template()),
            ("power", super::power::template()),
            ("properties", super::properties::template(false)),
            ("properties video", super::properties::template(true)),
            ("refresh", super::refresh::template()),
            ("video", super::video::template()),
        ];
        v.extend(super::small::templates());
        v.extend(super::progress::templates());
        v.extend(super::options::templates());
        v.extend(super::scheduler::templates());
        v.extend(super::prompts::templates());
        v
    }
    #[test]
    fn templates_are_well_formed() {
        for (n, t) in all() {
            let (title, items) = parse(&t.build());
            assert_eq!(title, t.title, "{n}");
            assert_eq!(items.len(), t.items.len(), "{n}");
            let mut ids: Vec<i32> = items.iter().map(|i| i.0).filter(|i| *i != -1).collect();
            let count = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), count, "{n} repeats an id");
        }
    }
    #[test]
    fn nothing_overlaps_or_is_cut_off() {
        let bad: Vec<String> = all()
            .iter()
            .flat_map(|(n, t)| {
                layout_faults(t)
                    .into_iter()
                    .map(move |f| format!("{n}: {f}"))
            })
            .collect();
        assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    }
    #[test]
    fn mnemonics_do_not_clash() {
        for (n, t) in all() {
            let mut seen = vec![];
            for i in &t.items {
                if let Some((_, r)) = i.text.split_once('&') {
                    let k = r[..1].to_lowercase();
                    assert!(!seen.contains(&k), "{n}: '{}' repeats Alt+{k}", i.text);
                    seen.push(k);
                }
            }
        }
    }
}
