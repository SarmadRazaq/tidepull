#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Tidepull: a download manager for Windows.
mod app;
mod args;
mod format;
mod icons;
mod mock_engine;
mod model;
mod settings;
mod ui;
mod urls;
mod win32;

use dm_api::Waker;
use std::process::ExitCode;
use std::sync::Arc;
use win32::dialog::Show;
use win32::{dialog, instance, instance::Incoming, message_box, shell, BoxKind, Wnd};

const APP: &str = "Tidepull";
const PING: &[u8] = br#"{"v":1,"type":"ping"}"#;

fn fail(text: &str) -> ExitCode {
    message_box(Wnd::NULL, APP, text, BoxKind::Error);
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let a = match args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => return fail(&e),
    };
    let dir = a.data_dir.clone().unwrap_or_else(args::default_data_dir);
    let made = std::fs::create_dir_all(&dir).and_then(|_| std::path::absolute(&dir));
    let dir = match made {
        Ok(d) => d,
        Err(e) => {
            return fail(&format!(
                "The data folder cannot be used:\n{}\n\n{e}",
                dir.display()
            ))
        }
    };

    let name = args::instance_name(&dir);
    if a.no_shell {
        shell::turn_off();
    }
    let mut tries = 0;
    let _guard = loop {
        if let Some(g) = instance::claim(&name) {
            break g;
        }
        // Starting it in the background once more must not bring up its window.
        let what = match &a.url {
            None if a.minimized => Incoming::Browser(PING.to_vec()),
            u => Incoming::Launch(u.clone().unwrap_or_default()),
        };
        match instance::hand_over(&name, &what) {
            instance::Handed::Taken => return ExitCode::SUCCESS,
            // Its place is free as soon as the engine has saved its state; then we take the
            // address ourselves.
            instance::Handed::Closing => tries += 1,
            instance::Handed::NoAnswer => tries += 10,
        }
        if tries > 60 {
            return fail("Tidepull is already running but does not answer. Try again in a moment.");
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    };

    win32::init_controls();
    shell::com_init();
    let hidden = ui::tray::create_hidden(&name);
    let target = hidden.0 as isize;
    let waker: Waker = Arc::new(move || Wnd(target as _).post(ui::tray::WM_ENGINE, 0, 0));
    let engine = if a.mock {
        mock_engine::start(a.seed, &dir.join("mock-downloads"), waker)
    } else {
        match dm_engine::start(
            dm_engine::EngineConfig {
                data_dir: dir.clone(),
                video: dm_engine::VideoTools::default(),
            },
            waker,
        ) {
            Ok(e) => e,
            Err(e) => {
                return fail(&format!(
                    "The download engine could not start: {}\n\nData folder: {}",
                    format::error(&e),
                    dir.display()
                ))
            }
        }
    };

    let settings = settings::UiSettings::load(&dir);
    let app = app::App::install(engine.clone(), dir, settings, a.no_clipboard, hidden);
    ui::main_window::create(&app, a.minimized);
    ui::tray::begin(&app);
    if let Some(u) = a.url {
        ui::file_info::add(&u, None, Show::Guarded);
    }
    while dialog::pump_one() {}
    engine.shutdown();
    app.finish_saving();
    ExitCode::SUCCESS
}
