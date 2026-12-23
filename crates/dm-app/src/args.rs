//! Command line.
pub use dm_api::browser::{default_data_dir, instance_name};
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub mock: bool,
    pub seed: u64,
    pub data_dir: Option<PathBuf>,
    pub minimized: bool,
    /// Test aid: never touch the clipboard.
    pub no_clipboard: bool,
    /// Test aid: never open files or folders, or write the start-up entry.
    pub no_shell: bool,
    pub url: Option<String>,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        seed: 1,
        ..Default::default()
    };
    let mut it = args.into_iter();
    while let Some(s) = it.next() {
        let mut value = |n: &str| it.next().ok_or(format!("{n} needs a value."));
        match s.as_str() {
            "--mock" => a.mock = true,
            "--minimized" => a.minimized = true,
            "--no-clipboard" => a.no_clipboard = true,
            "--no-shell" => a.no_shell = true,
            "--seed" => {
                a.seed = value("--seed")?
                    .parse()
                    .map_err(|_| "--seed needs a whole number.")?
            }
            "--data-dir" => {
                let v = value("--data-dir")?;
                if v.is_empty() || v.starts_with("--") {
                    return Err("--data-dir needs a folder.".into());
                }
                a.data_dir = Some(v.into());
            }
            _ if s.starts_with("--") => return Err(format!("Unknown option: {s}")),
            _ if a.url.is_some() => return Err("Give only one address.".into()),
            _ => match crate::urls::parse(&s) {
                Some(u) => a.url = Some(u),
                // It may hold a password.
                None if s.contains('@') => {
                    return Err("The address is not an http or https one.".into())
                }
                None => return Err(format!("Not an http or https address: {s}")),
            },
        }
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
    fn all_options() {
        let a = p(&[
            "--mock",
            "--seed",
            "7",
            "--data-dir",
            "D:\\x y",
            "--minimized",
            "https://a.test/f.zip",
        ])
        .unwrap();
        assert!(a.mock && a.minimized && a.seed == 7);
        assert_eq!(a.data_dir, Some("D:\\x y".into()));
        assert_eq!(a.url.as_deref(), Some("https://a.test/f.zip"));
        assert_eq!(p(&[]).unwrap().seed, 1);
    }
    #[test]
    fn bad_input() {
        for v in [
            &["--data-dir"][..],
            &["--data-dir", "--mock"],
            &["--seed", "x"],
            &["--what"],
            &["ftp://a/b"],
            &["file:///c:/windows/system32/calc.exe"],
            &["http://a/", "http://b/"],
        ] {
            assert!(p(v).is_err(), "{v:?}");
        }
    }
}
