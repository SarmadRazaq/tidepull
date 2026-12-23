//! Interface settings the engine does not own: `<data dir>\ui.json`.
use crate::model::SortBy;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Duplicate {
    #[default]
    Ask,
    AddNumbered,
    ShowExisting,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub version: u32,
    /// left, top, right, bottom of the restored window.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    pub show_categories: bool,
    pub sort: SortBy,
    pub sort_desc: bool,
    pub close_to_tray: bool,
    pub tray_notice_shown: bool,
    pub watch_clipboard: bool,
    pub run_at_login: bool,
    pub show_file_info: bool,
    pub show_progress: bool,
    pub show_complete: bool,
    pub ask_queue: bool,
    pub progress_details: bool,
    pub duplicate: Duplicate,
    /// Last speed limit used, so the limiter can be switched off and on again.
    pub limit_kb: u64,
    /// Sites with a saved login. Passwords are held by the engine, never here.
    pub logins: Vec<Login>,
    pub proxy_user: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub host: String,
    pub user: String,
}
impl Default for UiSettings {
    fn default() -> Self {
        UiSettings {
            version: 1,
            window: None,
            maximized: false,
            show_categories: true,
            sort: SortBy::Added,
            sort_desc: false,
            close_to_tray: true,
            tray_notice_shown: false,
            watch_clipboard: false,
            run_at_login: false,
            show_file_info: true,
            show_progress: true,
            show_complete: true,
            ask_queue: true,
            progress_details: false,
            duplicate: Duplicate::Ask,
            limit_kb: 1024,
            logins: vec![],
            proxy_user: String::new(),
        }
    }
}
impl UiSettings {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("ui.json");
        let mut u = match std::fs::read(&file) {
            Ok(b) => {
                let (u, whole) = Self::salvage(&b);
                if !whole {
                    // The next save would wipe out what could not be read.
                    let _ = std::fs::copy(&file, dir.join("ui.json.bak"));
                }
                u
            }
            Err(_) => Self::default(),
        };
        u.limit_kb = u.limit_kb.clamp(1, 1 << 30);
        u
    }
    /// Reads what makes sense and leaves the rest at its default. False = something did not.
    fn salvage(b: &[u8]) -> (Self, bool) {
        use serde_json::Value;
        let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
        let mut good = Self::default();
        let (Ok(Value::Object(file)), Ok(mut all)) =
            (serde_json::from_slice(b), serde_json::to_value(&good))
        else {
            return (good, false);
        };
        let mut whole = true;
        for (k, mut v) in file {
            if let ("logins", Value::Array(l)) = (k.as_str(), &mut v) {
                let n = l.len();
                l.retain(|x| Login::deserialize(x).is_ok());
                whole &= l.len() == n;
            }
            // Unknown names, from another version perhaps, are passed over.
            let Some(slot) = all.get_mut(&k) else {
                continue;
            };
            let old = std::mem::replace(slot, v);
            match Self::deserialize(&all) {
                Ok(u) => good = u,
                Err(_) => {
                    all[&k] = old;
                    whole = false;
                }
            }
        }
        (good, whole)
    }
    /// Writes a new file and swaps it in, so a crash leaves the old or the new one.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let tmp = dir.join("ui.json.new");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dir.join("ui.json"))
    }
    pub fn remember_login(&mut self, host: &str, user: &str) {
        self.logins.retain(|l| !l.host.eq_ignore_ascii_case(host));
        self.logins.push(Login {
            host: host.into(),
            user: user.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_and_load() {
        let d = std::env::temp_dir().join(format!("tidepull-ui-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut u = UiSettings {
            sort: SortBy::Rate,
            ..Default::default()
        };
        u.remember_login("a.test", "x");
        u.remember_login("A.TEST", "y");
        assert_eq!(u.logins.len(), 1);
        u.save(&d).unwrap();
        u.save(&d).unwrap();
        assert_eq!(UiSettings::load(&d), u);
        assert!(!d.join("ui.json.new").exists());
        std::fs::write(d.join("ui.json"), "{\"limit_kb\":0,\"unknown\":1}").unwrap();
        assert_eq!(UiSettings::load(&d).limit_kb, 1);
        assert!(!d.join("ui.json.bak").exists());
        // One bad value costs that value only, and the file is kept.
        let bad = r#"{"sort":"Nonsense","limit_kb":300,"window":[1,"x"],"proxy_user":"p",
            "logins":[{"host":"a.test","user":"x"},{"host":5}]}"#;
        std::fs::write(d.join("ui.json"), bad).unwrap();
        let mut want = UiSettings {
            limit_kb: 300,
            proxy_user: "p".into(),
            ..Default::default()
        };
        want.remember_login("a.test", "x");
        assert_eq!(UiSettings::load(&d), want);
        assert_eq!(std::fs::read_to_string(d.join("ui.json.bak")).unwrap(), bad);
        std::fs::write(d.join("ui.json"), "broken").unwrap();
        assert_eq!(UiSettings::load(&d), UiSettings::default());
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn risky_options_start_off() {
        let u = UiSettings::default();
        assert!(!u.run_at_login && !u.watch_clipboard);
    }
}
