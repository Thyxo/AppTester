#![windows_subsystem = "windows"]
//! AppTester: spejl og styr din iPhone fra Windows, og lad Claude teste dine apps.
//!
//! `AppTester.exe`        vinduet
//! `AppTester.exe mcp`    Claudes forbindelse (stdin/stdout)
//! `AppTester.exe prøve`  vinduet uden Bluetooth: styringen bliver kun skrevet i loggen

mod airplay;
mod app;
mod audio;
mod ble;
mod gfx;
mod h264;
mod hid;
mod input;
mod keys;
#[macro_use]
mod log;
mod mcp;
mod ocr;
mod tools;
mod ui;
mod video;

use std::sync::{Arc, Mutex};
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx},
        Threading::CreateMutexW,
    },
};

fn main() {
    // SAFETY: hver tråd starter sit eget COM; her er det hovedtrådens.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "mcp" {
        return mcp::stdio();
    }
    // Kun ét vindue: to ville slås om Bluetooth og AirPlay-navnet.
    // SAFETY: mutexen holdes, til programmet slutter.
    let _only = unsafe {
        let mutex = CreateMutexW(None, false, windows::core::w!("Local\\AppTester"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            ui::show_existing();
            return;
        }
        mutex
    };
    log::start();
    log!("AppTester {}", env!("CARGO_PKG_VERSION"));
    let video = match video::Video::new() {
        Ok(video) => Arc::new(video),
        Err(e) => return ui::fatal(&format!("Grafikkortet kunne ikke bruges: {}", e.message())),
    };
    let settings = app::Settings::load();
    let (input, commands) = input::Shared::new();
    let keyboard = settings.bt_keyboard;
    let shared = input.clone();
    std::thread::Builder::new()
        .name("styring".into())
        .spawn(move || {
            // SAFETY: som ovenfor.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if mode == "prøve" {
                input::Engine::new(shared, commands).run(|shared, _| Ok(input::Recorder { log: Arc::default(), shared }), keyboard);
            } else {
                input::Engine::new(shared, commands).run(ble::Ble::start, keyboard);
            }
        })
        .expect("tråd");
    let app = Arc::new(app::App {
        airplay: airplay::AirPlay::start(video.clone(), "AppTester".into(), settings.size(), settings.sound),
        video,
        input,
        settings: Mutex::new(settings),
        claude: Mutex::default(),
        turn: Mutex::new(()),
    });
    mcp::serve(app.clone());
    if let Err(e) = ui::run(app.clone()) {
        ui::fatal(&format!("Vinduet kunne ikke åbnes: {}", e.message()));
    }
    // Slip fingre og taster, før Bluetooth lukker.
    app.input.send(input::Cmd::Cancel);
    std::thread::sleep(std::time::Duration::from_millis(80));
}
