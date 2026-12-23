//! AirPlay-modtageren. UxPlay (GPL-3.0) kører som skjult hjælpeprogram og sender billede og lyd videre
//! til os på 127.0.0.1. Opsætningen følger iMirror (GPL-3.0).

use crate::{
    audio,
    h264::H264Assembler,
    video::{Decoder, Video},
};
use std::{
    io::{BufRead, BufReader, Read},
    net::UdpSocket,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx},
            JobObjects::*,
            Threading::{
                CreateEventW, GetCurrentThread, ResetEvent, SetEvent, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                WaitForSingleObject,
            },
        },
    },
    core::{HSTRING, Result as WinResult},
};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    Waiting,
    Live,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Size(pub u32, pub u32);

/// Navngiven hændelse, som hjælpeprogrammet kender gennem sine miljøvariabler.
struct Event(HANDLE, String);
// SAFETY: en hændelse må bruges fra alle tråde.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}
impl Event {
    fn new() -> WinResult<Self> {
        let name = format!("Local\\AppTester-AirPlay-{:?}", windows::core::GUID::new()?);
        // SAFETY: Windows kopierer navnet; håndtaget lukkes i Drop.
        let handle = unsafe { CreateEventW(None, true, false, &HSTRING::from(&name))? };
        Ok(Self(handle, name))
    }
    fn taken(&self) -> bool {
        // SAFETY: håndtaget er åbent, så længe self lever.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 && ResetEvent(self.0).is_ok() }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: vi ejer håndtaget.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Windows lukker hjælpeprogrammet, hvis AppTester forsvinder.
struct Job(HANDLE);
impl Job {
    fn new(child: &Child) -> WinResult<Self> {
        // SAFETY: jobbet er nyt, og strukturen er udfyldt med den rigtige størrelse.
        unsafe {
            let job = Self(CreateJobObjectW(None, None)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of_val(&limits) as u32,
            )?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))?;
            Ok(job)
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: vi ejer håndtaget.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct Helper {
    child: Child,
    stop: Event,
    gone: Arc<Event>,
    _job: Job,
}
impl Helper {
    fn start(runtime: &Path, name: &str, size: Size, video: u16, sound: u16) -> Result<Self, String> {
        let exe = runtime.join("UxPlay.exe");
        if !exe.is_file() {
            return Err("AirPlay-mappen mangler ved siden af AppTester.exe".into());
        }
        let fail = |e: &dyn std::fmt::Display| format!("AirPlay kunne ikke starte: {e}");
        let stop = Event::new().map_err(|e| fail(&e))?;
        let gone = Arc::new(Event::new().map_err(|e| fail(&e))?);
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32");
        let path = std::env::join_paths([runtime.to_path_buf(), system]).map_err(|e| fail(&e))?;
        let plugins = runtime.join("lib/gstreamer-1.0");
        let to = |port: u16| format!("udpsink host=127.0.0.1 port={port} sync=false async=false");
        let mut child = Command::new(exe)
            .current_dir(runtime)
            .args(["-n", name, "-nh", "-nofreeze", "-reset", "10", "-fps", "60", "-vs", "fakesink"])
            .args(["-s", &format!("{}x{}", size.0, size.1)])
            .args(["-vrtp", &format!("pt=96 config-interval=-1 ! {}", to(video))])
            .args(["-artp", &format!("pt=97 ! {}", to(sound))])
            .env("PATH", path)
            .env("IMIRROR_STOP_EVENT", &stop.1)
            .env("IMIRROR_DISCONNECT_EVENT", &gone.1)
            .env("GST_PLUGIN_PATH", &plugins)
            .env("GST_PLUGIN_PATH_1_0", &plugins)
            .env("GST_PLUGIN_SYSTEM_PATH", "")
            .env("GST_PLUGIN_SYSTEM_PATH_1_0", "")
            .env("GST_REGISTRY_1_0", crate::log::folder().join("gstreamer.bin"))
            .env("GST_REGISTRY_FORK", "no")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(0x0800_0000) // intet konsolvindue
            .spawn()
            .map_err(|e| fail(&e))?;
        let job = match Job::new(&child) {
            Ok(job) => job,
            Err(e) => {
                let _ = child.kill();
                return Err(fail(&e));
            }
        };
        if let Some(out) = child.stdout.take() {
            drain(out);
        }
        if let Some(err) = child.stderr.take() {
            drain(err);
        }
        Ok(Self { child, stop, gone, _job: job })
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        // SAFETY: hændelsen ejes af os. Hjælpeprogrammet får 2 sekunder til at lukke pænt.
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Hjælpeprogrammets udskrift skal læses, ellers går det i stå. Kun de første linjer gemmes i loggen.
fn drain(input: impl Read + Send + 'static) {
    thread::spawn(move || {
        let mut left = 200;
        let mut lines = BufReader::new(input);
        let mut bytes = Vec::new();
        while let Ok(n) = lines.by_ref().take(4096).read_until(b'\n', &mut bytes) {
            if n == 0 {
                break;
            }
            if left > 0 {
                left -= 1;
                crate::log!("airplay: {}", String::from_utf8_lossy(&bytes).trim_end());
            }
            bytes.clear();
        }
    });
}

pub struct AirPlay {
    pub state: Mutex<State>,
    pub fps: AtomicU32,
    pub sound: Arc<AtomicBool>,
    tx: Mutex<Sender<Size>>,
}

impl AirPlay {
    pub fn start(video: Arc<Video>, name: String, size: Size, sound: bool) -> Arc<Self> {
        let (tx, rx) = channel();
        let this = Arc::new(Self {
            state: Mutex::new(State::Starting),
            fps: AtomicU32::new(0),
            sound: Arc::new(AtomicBool::new(sound)),
            tx: Mutex::new(tx),
        });
        let me = this.clone();
        thread::Builder::new().name("airplay".into()).spawn(move || me.run(video, name, size, rx)).unwrap();
        this
    }
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    /// Ny opløsning: modtageren genstarter, og telefonen skal vælge skærmspejling igen.
    pub fn resize(&self, size: Size) {
        let _ = self.tx.lock().unwrap().send(size);
    }
    fn set(&self, video: &Video, state: State) {
        let mut now = self.state.lock().unwrap();
        if *now == state {
            return;
        }
        crate::log!("skærm: {state:?}");
        let live = state == State::Live;
        *now = state;
        drop(now);
        if !live {
            video.clear();
        }
    }

    fn run(&self, video: Arc<Video>, name: String, mut size: Size, rx: Receiver<Size>) {
        // SAFETY: tråden får sit eget COM og lidt højere prioritet.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        let runtime = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("AirPlay"))).unwrap_or_default();
        loop {
            self.set(&video, State::Starting);
            let error = match self.session(&video, &runtime, &name, size, &rx) {
                Ok(new) => {
                    size = new;
                    continue;
                }
                Err(Some(error)) => error,
                Err(None) => return,
            };
            crate::log!("airplay: {error}");
            self.set(&video, State::Failed(error));
            match rx.recv_timeout(Duration::from_secs(4)) {
                Ok(new) => size = new,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Ok(størrelse) = start igen, Err(None) = AppTester lukker.
    fn session(
        &self,
        video: &Video,
        runtime: &Path,
        name: &str,
        size: Size,
        rx: &Receiver<Size>,
    ) -> Result<Size, Option<String>> {
        let fail = |e: std::io::Error| Some(format!("AirPlay kunne ikke starte: {e}"));
        let socket = UdpSocket::bind(("127.0.0.1", 0)).map_err(fail)?;
        let _ = socket2::SockRef::from(&socket).set_recv_buffer_size(4 << 20);
        socket.set_read_timeout(Some(Duration::from_millis(100))).map_err(fail)?;
        let speaker = audio::Speaker::start(self.sound.clone()).map_err(fail)?;
        let port = socket.local_addr().map_err(fail)?.port();
        let mut helper = Helper::start(runtime, name, size, port, speaker.port).map_err(Some)?;
        let mut decoder = Decoder::new(video).map_err(|e| Some(format!("Videodekoderen mangler: {}", e.message())))?;
        let mut parser = H264Assembler::default();
        let mut bytes = vec![0u8; 65536];
        let started = Instant::now();
        let mut checked = Instant::now();
        let mut counted = (Instant::now(), 0u32);
        let mut errors = 0u32;
        loop {
            if checked.elapsed() > Duration::from_millis(100) {
                checked = Instant::now();
                match rx.try_recv() {
                    Ok(new) => return Ok(new),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(None),
                    Err(_) => {}
                }
                if let Ok(Some(status)) = helper.child.try_wait() {
                    return Err(Some(format!("AirPlay stoppede ({status})")));
                }
                if helper.gone.taken() {
                    parser = H264Assembler::default();
                    decoder.reset();
                    self.fps.store(0, Ordering::Relaxed);
                    self.set(video, State::Waiting);
                } else if self.state() == State::Starting && started.elapsed() > Duration::from_millis(1200) {
                    self.set(video, State::Waiting);
                }
            }
            if counted.0.elapsed() >= Duration::from_secs(1) {
                self.fps.store(counted.1, Ordering::Relaxed);
                counted = (Instant::now(), 0);
            }
            let Ok(length) = socket.recv(&mut bytes) else { continue };
            let Ok(Some(frame)) = parser.push(&bytes[..length]) else { continue };
            match decoder.decode(video, &frame) {
                Ok(()) => {
                    counted.1 += 1;
                    if video.latest().is_some() {
                        self.set(video, State::Live);
                    }
                }
                Err(error) => {
                    errors += 1;
                    if errors <= 20 {
                        crate::log!("{error}");
                    }
                }
            }
        }
    }
}
