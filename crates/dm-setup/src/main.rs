#![windows_subsystem = "windows"]
//! `tidepull-setup.exe` with files packed into it installs; without them it is `Uninstall.exe`.
use dm_setup::args::{self, Args, HELP};
use dm_setup::places::Places;
use dm_setup::resource::{own, Id, RT_RCDATA};
use dm_setup::*;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

fn main() -> ExitCode {
    win::harden();
    let given: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let silent = given.iter().any(|a| a.eq_ignore_ascii_case("/S"));
    let r = args::parse(given.iter().cloned())
        .map_err(|e| Fail::new(code::BAD_ARGUMENTS, format!("{e}\n\n{HELP}")))
        .and_then(|a| run(&a, &given));
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            if !silent && !f.shown && f.code != code::CANCELLED {
                wizard::message("Tidepull Setup", &f.text);
            }
            ExitCode::from(f.code)
        }
    }
}

fn run(a: &Args, given: &[String]) -> Res<()> {
    let bad = |t: String| Fail::new(code::BAD_ARGUMENTS, t);
    if a.help {
        if !a.silent {
            wizard::message("Tidepull Setup", HELP);
        }
        return Ok(());
    }
    let full = a.log.as_deref().map(std::path::absolute).transpose();
    let full = full.map_err(|e| bad(format!("The log cannot be written: {e}")))?;
    // Keeps neither the download folder nor the install folder in use.
    let _ = std::env::set_current_dir(win::system_dir());
    let places = Places::new(a.test.as_ref())
        .ok_or_else(|| Fail::new(code::FAILED, "Windows does not say where your folders are."))?;
    let packed = own(RT_RCDATA, &Id::text(payload::NAME));

    if packed.is_none() && a.from.is_none() {
        let me = std::env::current_exe().ok();
        let dir = me.as_deref().and_then(std::path::Path::parent);
        let dir = dir.map(|d| d.to_string_lossy().into_owned());
        let dir = uninstall::check(&dir.unwrap_or_default(), &places)?;
        let mut given = given.to_vec();
        if let Some(l) = full {
            // The copy runs in another folder.
            given.retain(|a| !a.to_ascii_uppercase().starts_with("/LOG="));
            given.push(format!("/LOG={}", l.display()));
        }
        return uninstall::start_copy(&places, &dir, &given);
    }

    let log = Log::to(full.as_deref());
    let log = Arc::new(log.map_err(|e| bad(format!("The log cannot be written: {e}")))?);
    let r = match packed {
        Some(b) => payload::unpack(b).and_then(|p| set_up(a, &places, p, &log)),
        None => remove(a, &places, &log),
    };
    // The last line; whoever waits for the uninstaller's copy looks for it.
    match &r {
        Ok(()) => log.line("exit code 0"),
        Err(f) => {
            log.line(&f.text);
            log.line(format!("exit code {}", f.code));
        }
    }
    if a.from.is_some() {
        uninstall::vanish();
    }
    r
}
fn only_one(p: &Places) -> Res<win::Process> {
    let t = "Setup or the uninstaller is already open. Finish that one first.";
    win::claim(&p.mutex()).ok_or_else(|| Fail::new(code::BUSY, t))
}

fn set_up(a: &Args, p: &Places, pay: payload::Payload<'static>, log: &Arc<Log>) -> Res<()> {
    let _one = only_one(p)?;
    shell::com_init();
    let mut c = install::defaults(p);
    if a.no_desktop {
        c.desktop = false;
    }
    if a.no_start_menu {
        c.start_menu = false;
    }
    c.autostart |= a.autostart;
    if let Some(b) = &a.browsers {
        c.browsers = b.clone();
    }
    if !a.silent {
        if let Some(d) = &a.dir {
            c.dir = d.into();
        }
        return wizard::install(p.clone(), pay, c, log.clone());
    }
    let raw = a.dir.clone();
    let raw = raw.unwrap_or_else(|| c.dir.to_string_lossy().into_owned());
    c.dir = install::check_target(&raw, p)?;
    let close = || app::close(&c.dir, wait(a), log, &|| true);
    close()?;
    install::install(p, &pay, &c, log, &close, &|_| {})?;
    if a.run {
        wizard::start_app(p, &c.dir, log);
    }
    Ok(())
}
fn wait(a: &Args) -> Duration {
    Duration::from_secs(a.wait.unwrap_or(60))
}
fn remove(a: &Args, p: &Places, log: &Arc<Log>) -> Res<()> {
    if let Some(first) = a.parent.and_then(win::Process::open) {
        first.ended(Duration::from_secs(20));
    }
    let _one = only_one(p)?;
    shell::com_init();
    let from = a.from.as_deref().unwrap_or(std::path::Path::new(""));
    let dir = uninstall::check(&from.to_string_lossy(), p)?;
    if !a.silent {
        return wizard::uninstall(p.clone(), dir, a.delete_data, log.clone());
    }
    app::close(&dir, wait(a), log, &|| true)?;
    uninstall::uninstall(p, &dir, a.delete_data, log).map(|_| ())
}
