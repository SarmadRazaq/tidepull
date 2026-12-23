//! Command line of setup and uninstaller.
use crate::places::{Browser, TEST_KEY};
use std::path::PathBuf;

pub const HELP: &str = "\
/S  install or remove without any window\n\
/D=<folder>  where to install (quote the whole option if it has spaces)\n\
/NODESKTOP  no desktop shortcut\n\
/NOSTART  no Start menu shortcut\n\
/AUTOSTART  start Tidepull when signing in to Windows\n\
/BROWSERS=<list>  chrome,edge,brave,chromium or none\n\
/RUN  start Tidepull after /S\n\
/WAIT=<seconds>  how long /S waits for a running Tidepull to close (60)\n\
/DELETEDATA  uninstall only: also delete settings and unfinished downloads\n\
/LOG=<file>  write what is done to a file";

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Args {
    pub silent: bool,
    pub help: bool,
    pub dir: Option<String>,
    pub no_desktop: bool,
    pub no_start_menu: bool,
    pub autostart: bool,
    pub browsers: Option<Vec<Browser>>,
    pub run: bool,
    pub wait: Option<u64>,
    pub delete_data: bool,
    pub log: Option<PathBuf>,
    /// The uninstaller's working copy: the folder to remove and the process to wait for.
    pub from: Option<PathBuf>,
    pub parent: Option<u32>,
    pub test: Option<Test>,
}
/// Redirects everything outside the install folder. Needs `/TESTMODE` as well.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Test {
    pub reg: String,
    pub root: PathBuf,
    pub dpi: Option<u32>,
    /// Ends the program at once after this many changes, as a power cut would.
    pub stop: Option<u32>,
    /// Waits at the point with this name; see `Places::pause`.
    pub pause: Option<String>,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let (mut mode, mut t) = (false, Test::default());
    let mut tests = false;
    for s in args {
        let (k, v) = match s.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (s.as_str(), None),
        };
        let key = k.to_ascii_uppercase();
        let plain = |set: &mut bool| match v {
            None => {
                *set = true;
                Ok(())
            }
            Some(_) => Err(format!("{key} takes no value.")),
        };
        let value = || match v {
            // What is left of a "…\" that ended in a backslash.
            Some(v) if v.contains('"') => Err(format!("{key} has a stray quotation mark.")),
            Some(v) if !v.is_empty() => Ok(v),
            _ => Err(format!("{key} needs a value.")),
        };
        let number = |v: &str| {
            v.parse::<u32>()
                .map_err(|_| format!("{key} needs a number."))
        };
        match key.as_str() {
            "/S" => plain(&mut a.silent)?,
            "/?" | "/HELP" => plain(&mut a.help)?,
            "/D" => a.dir = Some(value()?.into()),
            "/NODESKTOP" => plain(&mut a.no_desktop)?,
            "/NOSTART" | "/NOSTARTMENU" => plain(&mut a.no_start_menu)?,
            "/AUTOSTART" => plain(&mut a.autostart)?,
            "/RUN" => plain(&mut a.run)?,
            "/DELETEDATA" => plain(&mut a.delete_data)?,
            "/WAIT" => a.wait = Some(number(value()?)?.into()),
            "/LOG" => a.log = Some(value()?.into()),
            "/BROWSERS" => {
                let v = value()?;
                let names = v.split(',').map(str::trim).filter(|n| *n != "none");
                let all = names
                    .map(|n| Browser::from_name(n).ok_or_else(|| format!("Unknown browser: {n}")));
                a.browsers = Some(all.collect::<Result<_, _>>()?);
            }
            "/FROM" => a.from = Some(value()?.into()),
            "/PARENT" => a.parent = Some(number(value()?)?),
            "/TESTMODE" => plain(&mut mode)?,
            "/TESTREG" => (tests, t.reg) = (true, value()?.into()),
            "/TESTROOT" => (tests, t.root) = (true, value()?.into()),
            "/TESTDPI" => (tests, t.dpi) = (true, Some(number(value()?)?.clamp(96, 480))),
            "/TESTSTOP" => (tests, t.stop) = (true, Some(number(value()?)?)),
            "/TESTPAUSE" => (tests, t.pause) = (true, Some(value()?.into())),
            _ => return Err(format!("Unknown option: {s}")),
        }
    }
    if mode {
        // Half a redirection would let a test touch the real account.
        let ours = t
            .reg
            .strip_prefix(TEST_KEY)
            .and_then(|r| r.strip_prefix('\\'));
        if !ours.is_some_and(|r| !r.is_empty() && !r.contains('\\')) || !t.root.is_absolute() {
            return Err("/TESTMODE needs /TESTREG and /TESTROOT.".into());
        }
        a.test = Some(t);
    } else if tests {
        return Err("Unknown option.".into());
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(v: &[&str]) -> Result<Args, String> {
        parse(v.iter().map(|s| s.to_string()))
    }
    #[test]
    fn options() {
        let a = p(&[
            "/s",
            "/D=C:\\a b=c",
            "/NODESKTOP",
            "/nostart",
            "/BROWSERS=edge,brave",
        ]);
        let a = a.unwrap();
        assert!(a.silent && a.no_desktop && a.no_start_menu && !a.autostart && a.test.is_none());
        assert_eq!(a.dir.as_deref(), Some("C:\\a b=c"));
        assert_eq!(a.browsers, Some(vec![Browser::Edge, Browser::Brave]));
        assert_eq!(p(&["/BROWSERS=none"]).unwrap().browsers, Some(vec![]));
    }
    #[test]
    fn bad_options() {
        // An unquoted folder with spaces must not install into its first word.
        for v in [
            &["/D=C:\\Program", "Files"][..],
            &["/D="],
            &["/D"],
            &["/D=C:\\x\""],
            &["/S=1"],
            &["/BROWSERS=opera"],
            &["/WAIT=x"],
        ] {
            assert!(p(v).is_err(), "{v:?}");
        }
    }
    #[test]
    fn test_options_need_the_switch() {
        let (r, d) = ("/TESTREG=Software\\TidepullTest\\a", "/TESTROOT=C:\\t");
        assert!(p(&["/TESTMODE", r, d]).unwrap().test.is_some());
        for v in [
            &[r, d][..],
            &["/TESTDPI=192"],
            &["/TESTSTOP=1"],
            &["/TESTPAUSE=x"],
            &["/TESTMODE"],
            &["/TESTMODE", r],
            &["/TESTMODE", d],
            &["/TESTMODE", d, "/TESTREG=Software\\Microsoft"],
            &["/TESTMODE", d, "/TESTREG=Software\\TidepullTest\\a\\..\\b"],
            &["/TESTMODE", r, "/TESTROOT=here"],
        ] {
            assert!(p(v).is_err(), "{v:?}");
        }
    }
}
