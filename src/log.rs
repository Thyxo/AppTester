//! Lille logfil til fejlsøgning: %LOCALAPPDATA%\AppTester\log.txt. Skriv aldrig indtastet tekst i den.

use std::{fs::File, io::Write, path::PathBuf, sync::Mutex, time::Instant};

static LOG: Mutex<Option<(File, Instant)>> = Mutex::new(None);

pub fn folder() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("AppTester")
}

pub fn start() {
    let _ = std::fs::create_dir_all(folder());
    if let Ok(file) = File::create(folder().join("log.txt")) {
        *LOG.lock().unwrap() = Some((file, Instant::now()));
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        line(&format!("PANIK {info}"));
        default(info);
    }));
}

pub fn line(text: &str) {
    if let Ok(mut log) = LOG.try_lock()
        && let Some((file, start)) = log.as_mut()
    {
        let _ = writeln!(file, "{:9.3} {text}", start.elapsed().as_secs_f64());
        let _ = file.flush();
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::line(&format!($($arg)*)) };
}
