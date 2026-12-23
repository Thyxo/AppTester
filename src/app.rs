//! Det, som vinduet og Claude deler: billedet, styringen og indstillingerne.

use crate::{
    airplay::{AirPlay, Size, State},
    input::{BleState, Shared},
    keys::Layout,
    log,
    video::{Shot, Video},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// true = touch (kræver Zoom på telefonen), false = mus (AssistiveTouch).
    pub touch: bool,
    pub typing: bool,
    pub sound: bool,
    pub on_top: bool,
    pub sharp: bool,
    pub claude: bool,
    pub panel: bool,
    pub bt_keyboard: bool,
    pub layout: Layout,
    pub flip: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            touch: true,
            typing: true,
            sound: true,
            on_top: false,
            sharp: false,
            claude: true,
            panel: true,
            bt_keyboard: true,
            layout: Layout::Dansk,
            flip: false,
        }
    }
}
impl Settings {
    fn path() -> PathBuf {
        log::folder().join("indstillinger.json")
    }
    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let _ = std::fs::write(Self::path(), serde_json::to_vec_pretty(self).unwrap_or_default());
    }
    pub fn size(&self) -> Size {
        if self.sharp { Size(3840, 2160) } else { Size(2560, 1440) }
    }
}

#[derive(Default)]
pub struct Claude {
    pub doing: Option<String>,
    pub last: Option<Instant>,
}

pub struct App {
    pub video: Arc<Video>,
    pub airplay: Arc<AirPlay>,
    pub input: Arc<Shared>,
    pub settings: Mutex<Settings>,
    pub claude: Mutex<Claude>,
    /// Kun én af Claudes handlinger ad gangen.
    pub turn: Mutex<()>,
}

impl App {
    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
    pub fn change(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.lock().unwrap();
        f(&mut s);
        s.save();
        drop(s);
        self.input.changed();
    }
    pub fn live(&self) -> bool {
        self.airplay.state() == State::Live
    }
    pub fn connected(&self) -> Option<String> {
        match self.input.ble() {
            BleState::Connected(name) => Some(name),
            _ => None,
        }
    }
    pub fn claude_active(&self) -> bool {
        let c = self.claude.lock().unwrap();
        c.doing.is_some() || c.last.is_some_and(|t| t.elapsed() < Duration::from_secs(4))
    }
    /// Stop-knappen: afbryder straks, og Claude får ikke lov igen, før kontakten slås til.
    pub fn stop_claude(&self) {
        self.change(|s| s.claude = false);
        self.input.send(crate::input::Cmd::Cancel);
    }

    /// Gemmer et skærmbillede i fuld størrelse i Billeder\AppTester.
    pub fn save_shot(&self, shot: &Shot) -> Result<PathBuf, String> {
        use windows::Win32::{
            System::{Com::CoTaskMemFree, SystemInformation::GetLocalTime},
            UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
        };
        // SAFETY: Windows giver os en streng, som vi kopierer og frigiver.
        let (pictures, t) = unsafe {
            let raw = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).map_err(|e| e.message())?;
            let path = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as *const _));
            (PathBuf::from(path), GetLocalTime())
        };
        let folder = pictures.join("AppTester");
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let name = format!(
            "iPhone {}-{:02}-{:02} {:02}.{:02}.{:02}.{:03}.png",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
        );
        let path = folder.join(name);
        rgb(shot).save(&path).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

pub fn rgb(shot: &Shot) -> image::RgbImage {
    let mut out = Vec::with_capacity(shot.bgra.len() / 4 * 3);
    for px in shot.bgra.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    image::RgbImage::from_raw(shot.width, shot.height, out).expect("rigtig størrelse")
}
