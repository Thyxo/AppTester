//! Al styring af telefonen går gennem én tråd: fingeren, hjulet, tasterne og Claudes handlinger.
//! Bevægelserne (hold-tider, hjul til finger-træk, momentum) følger IceScreen Touch (MIT).

use crate::hid::{AXIS_MAX, Contact, Report, consumer};
use crate::keys::Stroke;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

/// Et punkt på billedet, 0..1 i begge retninger.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}
pub const fn pt(x: f64, y: f64) -> Pt {
    Pt { x, y }
}
impl Pt {
    fn add(self, o: Pt) -> Pt {
        pt(self.x + o.x, self.y + o.y)
    }
    fn sub(self, o: Pt) -> Pt {
        pt(self.x - o.x, self.y - o.y)
    }
    fn scale(self, k: f64) -> Pt {
        pt(self.x * k, self.y * k)
    }
    fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    fn clamp(self, margin: f64) -> Pt {
        pt(self.x.clamp(margin, 1.0 - margin), self.y.clamp(margin, 1.0 - margin))
    }
}

/// Telefonen vil have punkter i stående format. Ligger billedet ned, skal de drejes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Rotation {
    R0 = 0,
    R90 = 1,
    R270 = 3,
}
impl Rotation {
    fn apply(self, p: Pt) -> Pt {
        match self {
            Self::R0 => p,
            Self::R90 => pt(1.0 - p.y, p.x),
            Self::R270 => pt(p.y, 1.0 - p.x),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Home,
    AppSwitcher,
    Siri,
    Lock,
    VolumeUp,
    VolumeDown,
    Keyboard,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BleState {
    Starting,
    Waiting,
    Pairing,
    Connected(String),
    Failed(String),
}

#[derive(Clone, Debug)]
pub enum Step {
    Tap { p: Pt, hold: u64 },
    Swipe { from: Pt, to: Pt, ms: u64, settle: bool },
    Pinch { center: Pt, from: f64, to: f64, ms: u64 },
    Keys(Vec<Stroke>),
    Button(Button),
    Wait(u64),
}

pub enum Cmd {
    Down { p: Pt, pinch: bool },
    Move(Pt),
    Up(Pt),
    Wheel { p: Pt, dx: f64, dy: f64 },
    Keys { mods: u8, keys: Vec<u8> },
    Mouse { buttons: u8, dx: i32, dy: i32, wheel: i32 },
    /// Brugerens egen handling fra knapperne i vinduet.
    Run(Vec<Step>),
    /// Claudes handling. Afbrydes, hvis brugeren selv tager fat.
    Script(Vec<Step>, Sender<Result<(), String>>),
    Cancel,
    Bluetooth { keyboard: bool },
    Wake,
}

pub trait Sink {
    fn ready(&self) -> bool;
    fn send(&mut self, report: &Report) -> Result<(), String>;
    fn poll(&mut self) {}
}

/// Det, vinduet og MCP-serveren kan se af styringen.
pub struct Shared {
    tx: Sender<Cmd>,
    ble: Mutex<BleState>,
    rotation: AtomicU8,
    /// Fingre, som Claude har på skærmen lige nu (tegnes oven på billedet).
    pub dots: Mutex<Vec<Pt>>,
    pub scripted: AtomicBool,
    pub sent: AtomicU64,
    pub failed: AtomicU64,
    changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
}
impl Shared {
    pub fn new() -> (Arc<Self>, Receiver<Cmd>) {
        let (tx, rx) = channel();
        let shared = Self {
            tx,
            ble: Mutex::new(BleState::Starting),
            rotation: AtomicU8::new(0),
            dots: Mutex::default(),
            scripted: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            changed: OnceLock::new(),
        };
        (Arc::new(shared), rx)
    }
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.changed.set(Box::new(f));
    }
    pub fn changed(&self) {
        if let Some(f) = self.changed.get() {
            f();
        }
    }
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
    pub fn wake(&self) {
        self.send(Cmd::Wake);
    }
    pub fn ble(&self) -> BleState {
        self.ble.lock().unwrap().clone()
    }
    pub fn set_ble(&self, state: BleState) {
        let mut now = self.ble.lock().unwrap();
        if *now != state {
            crate::log!("styring: {:?}", state);
            *now = state;
            drop(now);
            self.changed();
        }
    }
    pub fn set_rotation(&self, r: Rotation) {
        self.rotation.store(r as u8, Ordering::Relaxed);
    }
    fn rotation(&self) -> Rotation {
        match self.rotation.load(Ordering::Relaxed) {
            1 => Rotation::R90,
            3 => Rotation::R270,
            _ => Rotation::R0,
        }
    }
    /// Kører trin for Claude og venter, til de er færdige.
    pub fn script(&self, steps: Vec<Step>) -> Result<(), String> {
        let (tx, rx) = channel();
        self.send(Cmd::Script(steps, tx));
        rx.recv().unwrap_or_else(|_| Err("AppTester er ved at lukke".into()))
    }
}

const MIN_HOLD: Duration = Duration::from_millis(70);
const MIN_GAP: Duration = Duration::from_millis(25);
const FRAME: Duration = Duration::from_millis(12);
// Hjulet.
const STEP_PER_NOTCH: f64 = 0.05;
const EDGE: f64 = 0.05;
const ARRIVED: f64 = 0.0005;
const MIN_STEP: f64 = 0.002;
const MIN_STROKE: f64 = 0.1;
const FOLLOW: f64 = 0.060;
const GLIDE_FOLLOW: f64 = 0.140;
const IDLE_END: Duration = Duration::from_millis(120);
const SPEED_WINDOW: Duration = Duration::from_millis(200);
const MOMENTUM: f64 = 0.1;
const GLIDE_TIME: f64 = 0.4;
const SETTLE: Duration = Duration::from_millis(150);
const REGRAB_SETTLE: Duration = Duration::from_millis(100);
/// Et bittesmå ryk fortæller iOS, at fingeren ligger stille. Uden det husker iOS den sidste fart.
const JITTER: u16 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Moving,
    Resting { again: bool },
    Regrab,
}
struct Scroll {
    anchor: Pt,
    pos: Pt,
    target: Pt,
    phase: Phase,
    phase_at: Instant,
    wheel_at: Instant,
    frame_at: Instant,
    recent: Vec<(Instant, Pt)>,
    glided: bool,
}

struct Finger {
    pinch: bool,
    rotation: Rotation,
    at: Pt,
    down_at: Instant,
    moved_at: Option<Instant>,
}

enum Stop {
    User,
    Cancelled,
    Lost(String),
}

pub struct Engine<S: Sink> {
    sink: Option<S>,
    rx: Receiver<Cmd>,
    shared: Arc<Shared>,
    queue: VecDeque<Cmd>,
    finger: Option<Finger>,
    contacts: Vec<Contact>,
    lifted_at: Option<Instant>,
    scroll: Option<Scroll>,
    odd: bool,
    keys_down: bool,
}

impl<S: Sink> Engine<S> {
    pub fn new(shared: Arc<Shared>, rx: Receiver<Cmd>) -> Self {
        Self {
            sink: None,
            rx,
            shared,
            queue: VecDeque::new(),
            finger: None,
            contacts: vec![],
            lifted_at: None,
            scroll: None,
            odd: false,
            keys_down: false,
        }
    }

    pub fn run(mut self, make: impl Fn(Arc<Shared>, bool) -> Result<S, String>, mut keyboard: bool) {
        let mut retry_at = Instant::now();
        let mut polled = Instant::now();
        loop {
            if self.sink.is_none() && Instant::now() >= retry_at {
                self.shared.set_ble(BleState::Starting);
                match make(self.shared.clone(), keyboard) {
                    Ok(mut sink) => {
                        sink.poll();
                        self.sink = Some(sink);
                    }
                    Err(error) => {
                        self.shared.set_ble(BleState::Failed(error));
                        retry_at = Instant::now() + Duration::from_secs(5);
                    }
                }
            }
            if polled.elapsed() > Duration::from_secs(1) {
                polled = Instant::now();
                self.poll();
            }
            let busy = self.scroll.is_some() || self.finger.as_ref().is_some_and(|f| f.moved_at.is_some());
            let wait = Duration::from_millis(if busy { 4 } else { 250 });
            match self.next(wait) {
                Ok(Cmd::Bluetooth { keyboard: wanted }) => {
                    self.release_all();
                    keyboard = wanted;
                    self.sink = None;
                    retry_at = Instant::now() + Duration::from_millis(500);
                }
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.tick();
        }
    }

    fn poll(&mut self) {
        if let Some(sink) = &mut self.sink {
            sink.poll();
            if !sink.ready() {
                self.finger = None;
                self.scroll = None;
                self.contacts.clear();
            }
        }
    }

    /// Næste besked. Flere flyt i træk bliver til ét, så fingeren aldrig halter bagefter musen.
    fn next(&mut self, wait: Duration) -> Result<Cmd, RecvTimeoutError> {
        let mut cmd = match self.queue.pop_front() {
            Some(cmd) => cmd,
            None => self.rx.recv_timeout(wait)?,
        };
        loop {
            let Some(next) = self.queue.pop_front().or_else(|| self.rx.try_recv().ok()) else { break };
            cmd = match (cmd, next) {
                (Cmd::Move(_), Cmd::Move(p)) => Cmd::Move(p),
                (
                    Cmd::Mouse { buttons: a, dx, dy, wheel },
                    Cmd::Mouse { buttons: b, dx: dx2, dy: dy2, wheel: w2 },
                ) if a == b => Cmd::Mouse { buttons: a, dx: dx + dx2, dy: dy + dy2, wheel: wheel + w2 },
                (cmd, next) => {
                    self.queue.push_front(next);
                    return Ok(cmd);
                }
            };
        }
        Ok(cmd)
    }

    fn ready(&self) -> bool {
        self.sink.as_ref().is_some_and(S::ready)
    }

    fn emit(&mut self, report: Report, neutral: bool) -> Result<(), String> {
        let sink = self.sink.as_mut().ok_or("Bluetooth er ikke startet")?;
        // Et løft må ikke gå tabt: så hænger fingeren på telefonen.
        let mut result = sink.send(&report);
        for _ in 0..if neutral { 2 } else { 0 } {
            if result.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            result = sink.send(&report);
        }
        let counter = if result.is_ok() { &self.shared.sent } else { &self.shared.failed };
        counter.fetch_add(1, Ordering::Relaxed);
        result
    }

    fn axis(p: Pt, r: Rotation) -> Contact {
        let p = r.apply(p.clamp(0.0));
        let v = |u: f64| (u * AXIS_MAX as f64).round() as u16;
        Contact { x: v(p.x), y: v(p.y), tip: true }
    }

    fn put(&mut self, points: &[Pt], rotation: Rotation) -> Result<(), String> {
        self.contacts = points.iter().map(|p| Self::axis(*p, rotation)).collect();
        if self.shared.scripted.load(Ordering::Relaxed) {
            *self.shared.dots.lock().unwrap() = points.to_vec();
            self.shared.changed();
        }
        self.emit(Report::touch(&self.contacts), false)
    }

    fn jitter(&mut self) {
        self.odd = !self.odd;
        let j = if self.odd { JITTER } else { 0 };
        let moved: Vec<_> = self
            .contacts
            .iter()
            .map(|c| Contact { x: c.x.min(AXIS_MAX - j) + j, y: c.y.min(AXIS_MAX - j) + j, tip: true })
            .collect();
        let _ = self.emit(Report::touch(&moved), false);
    }

    fn lift(&mut self) {
        self.finger = None;
        if self.contacts.is_empty() {
            return;
        }
        let up: Vec<_> = self.contacts.drain(..).map(|c| Contact { tip: false, ..c }).collect();
        let _ = self.emit(Report::touch(&up), true);
        self.lifted_at = Some(Instant::now());
        let mut dots = self.shared.dots.lock().unwrap();
        if !dots.is_empty() {
            dots.clear();
            drop(dots);
            self.shared.changed();
        }
    }

    fn release_all(&mut self) {
        self.scroll = None;
        self.lift();
        if std::mem::take(&mut self.keys_down) {
            let _ = self.emit(Report::keyboard(0, &[]), true);
        }
    }

    fn gap(&self) {
        if let Some(at) = self.lifted_at {
            std::thread::sleep(MIN_GAP.saturating_sub(at.elapsed()));
        }
    }

    fn points(p: Pt, pinch: bool) -> Vec<Pt> {
        if pinch { vec![p, pt(1.0 - p.x, 1.0 - p.y)] } else { vec![p] }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Down { p, pinch } => {
                self.release_all();
                if !self.ready() {
                    return;
                }
                self.gap();
                let rotation = self.shared.rotation();
                self.finger = Some(Finger { pinch, rotation, at: p, down_at: Instant::now(), moved_at: None });
                let _ = self.put(&Self::points(p, pinch), rotation);
            }
            Cmd::Move(p) => {
                let Some(f) = &mut self.finger else { return };
                if f.at == p {
                    return;
                }
                if let Some(at) = f.moved_at {
                    std::thread::sleep(FRAME.saturating_sub(at.elapsed()));
                }
                f.at = p;
                f.moved_at = Some(Instant::now());
                let (pinch, rotation) = (f.pinch, f.rotation);
                let _ = self.put(&Self::points(p, pinch), rotation);
            }
            Cmd::Up(p) => {
                self.handle(Cmd::Move(p));
                if let Some(f) = &self.finger {
                    // Et for kort tryk bliver overset af iOS.
                    std::thread::sleep(MIN_HOLD.saturating_sub(f.down_at.elapsed()));
                    self.lift();
                }
            }
            Cmd::Wheel { p, dx, dy } => self.wheel(p, pt(-dx * STEP_PER_NOTCH, dy * STEP_PER_NOTCH)),
            Cmd::Keys { mods, keys } => {
                self.keys_down = mods != 0 || !keys.is_empty();
                let _ = self.emit(Report::keyboard(mods, &keys), !self.keys_down);
            }
            Cmd::Mouse { buttons, mut dx, mut dy, wheel } => {
                // Store ryk deles op, for en rapport kan højst flytte 127.
                loop {
                    let (sx, sy) = (dx.clamp(-127, 127), dy.clamp(-127, 127));
                    let _ = self.emit(Report::mouse(buttons, sx, sy, wheel), buttons == 0 && dx == 0 && dy == 0);
                    dx -= sx;
                    dy -= sy;
                    if dx == 0 && dy == 0 {
                        break;
                    }
                }
            }
            Cmd::Run(steps) => {
                let _ = self.play(steps);
            }
            Cmd::Script(steps, reply) => {
                let result = if self.ready() {
                    self.shared.scripted.store(true, Ordering::Relaxed);
                    let result = self.play(steps);
                    self.shared.scripted.store(false, Ordering::Relaxed);
                    self.shared.changed();
                    result.map_err(|stop| match stop {
                        Stop::User => "Afbrudt: brugeren styrer selv telefonen lige nu".into(),
                        Stop::Cancelled => "Stoppet af brugeren i AppTester".into(),
                        Stop::Lost(why) => why,
                    })
                } else {
                    Err("iPhonen er ikke forbundet over Bluetooth, så den kan ikke styres".into())
                };
                let _ = reply.send(result);
            }
            Cmd::Cancel => self.release_all(),
            Cmd::Wake => self.poll(),
            Cmd::Bluetooth { .. } => self.queue.push_back(cmd),
        }
    }

    // ---- Hjulet: en finger, der følger hjulet og glider videre ----

    fn wheel(&mut self, p: Pt, delta: Pt) {
        let now = Instant::now();
        if let Some(s) = &mut self.scroll {
            s.target = s.target.add(delta);
            s.recent.push((now, delta));
            s.wheel_at = now;
            s.glided = false;
            if s.phase == (Phase::Resting { again: false }) {
                s.phase = Phase::Moving;
            }
            return;
        }
        if self.finger.is_some() || !self.ready() || delta == Pt::default() {
            return;
        }
        self.gap();
        let now = Instant::now();
        let anchor = p.clamp(EDGE);
        self.scroll = Some(Scroll {
            anchor,
            pos: anchor,
            target: anchor.add(delta),
            phase: Phase::Moving,
            phase_at: now,
            wheel_at: now,
            frame_at: now,
            recent: vec![(now, delta)],
            glided: false,
        });
        let rotation = self.shared.rotation();
        let _ = self.put(&[anchor], rotation);
    }

    fn tick(&mut self) {
        let now = Instant::now();
        // Trukket og så holdt stille: fortæl det til iOS, så listen ikke skøjter videre ved løft.
        if let Some(f) = &self.finger
            && let Some(at) = f.moved_at
        {
            let still = at.elapsed();
            if still > Duration::from_millis(300) {
                self.finger.as_mut().unwrap().moved_at = None;
            } else if still > Duration::from_millis(40) {
                self.jitter();
                std::thread::sleep(FRAME);
            }
        }
        let Some(mut s) = self.scroll.take() else { return };
        let dt = now - s.frame_at;
        if dt < FRAME {
            self.scroll = Some(s);
            return;
        }
        s.frame_at = now;
        let rotation = self.shared.rotation();
        match s.phase {
            Phase::Regrab => {
                if now - s.phase_at >= MIN_GAP {
                    // Sæt fingeren, hvor rullet begyndte, eller på midten, hvis der ikke er plads derfra.
                    let rest = s.target.sub(s.pos);
                    let reach = s.anchor.add(rest).clamp(EDGE).sub(s.anchor);
                    let short = |rest: f64, reach: f64| {
                        rest.abs() >= ARRIVED && reach.abs() < rest.abs().min(MIN_STROKE) - ARRIVED
                    };
                    if short(rest.x, reach.x) {
                        s.anchor.x = 0.5;
                    }
                    if short(rest.y, reach.y) {
                        s.anchor.y = 0.5;
                    }
                    s.target = s.anchor.add(rest);
                    s.pos = s.anchor;
                    s.phase = Phase::Moving;
                    let _ = self.put(&[s.pos], rotation);
                }
            }
            Phase::Moving => {
                let idle = now - s.wheel_at >= IDLE_END;
                if idle && !s.glided {
                    s.glided = true;
                    let from = s.wheel_at;
                    let sum = s
                        .recent
                        .drain(..)
                        .filter(|(at, _)| from.saturating_duration_since(*at) <= SPEED_WINDOW)
                        .fold(Pt::default(), |a, (_, d)| a.add(d));
                    s.target = s.target.add(sum.scale(MOMENTUM * GLIDE_TIME / SPEED_WINDOW.as_secs_f64()));
                }
                let goal = s.target.clamp(EDGE);
                let left = goal.sub(s.pos);
                if left.len() < ARRIVED {
                    let again = s.target.sub(goal).len() >= ARRIVED;
                    if again || idle {
                        s.phase = Phase::Resting { again };
                        s.phase_at = now;
                    }
                } else {
                    let follow = if s.glided { GLIDE_FOLLOW } else { FOLLOW };
                    let mut step = left.scale(1.0 - (-dt.as_secs_f64() / follow).exp());
                    if step.len() < MIN_STEP {
                        step = if left.len() <= MIN_STEP { left } else { left.scale(MIN_STEP / left.len()) };
                    }
                    s.pos = s.pos.add(step);
                    let _ = self.put(&[s.pos], rotation);
                }
            }
            Phase::Resting { again } => {
                let settle = if again { REGRAB_SETTLE } else { SETTLE };
                if now - s.phase_at + FRAME > settle {
                    let _ = self.put(&[s.pos], rotation);
                    self.lift();
                    if !again {
                        return;
                    }
                    s.phase = Phase::Regrab;
                    s.phase_at = Instant::now();
                } else {
                    self.jitter();
                }
            }
        }
        self.scroll = Some(s);
    }

    // ---- Handlinger med flere trin (knapper og Claude) ----

    /// Venter, men holder øje med brugeren: rører de selv telefonen, stopper Claude.
    fn pause(&mut self, time: Duration) -> Result<(), Stop> {
        let until = Instant::now() + time;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            match self.rx.recv_timeout(left) {
                Ok(Cmd::Cancel) => return Err(Stop::Cancelled),
                Ok(Cmd::Wake) => self.poll(),
                Ok(Cmd::Move(_) | Cmd::Up(_)) => {}
                Ok(Cmd::Mouse { buttons: 0, wheel: 0, .. }) => {}
                Ok(Cmd::Keys { mods: 0, keys }) if keys.is_empty() => {}
                Ok(cmd @ (Cmd::Script(..) | Cmd::Run(_) | Cmd::Bluetooth { .. })) => self.queue.push_back(cmd),
                Ok(cmd) => {
                    self.queue.push_front(cmd);
                    return Err(Stop::User);
                }
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => return Err(Stop::Cancelled),
            }
        }
    }

    fn play(&mut self, steps: Vec<Step>) -> Result<(), Stop> {
        self.release_all();
        self.gap();
        let result = steps.into_iter().try_for_each(|step| self.step(step));
        self.release_all();
        result
    }

    fn step(&mut self, step: Step) -> Result<(), Stop> {
        let rotation = self.shared.rotation();
        let ms = Duration::from_millis;
        match step {
            Step::Tap { p, hold } => {
                self.put(&[p], rotation).map_err(Stop::Lost)?;
                self.pause(ms(hold.max(MIN_HOLD.as_millis() as u64)))?;
                self.lift();
                self.pause(ms(60))
            }
            Step::Swipe { from, to, ms: time, settle } => {
                self.put(&[from], rotation).map_err(Stop::Lost)?;
                self.pause(FRAME)?;
                self.glide(time, rotation, |t| {
                    // Med stop til sidst bremses der op, så listen bliver liggende.
                    let t = if settle { 1.0 - (1.0 - t).powi(3) } else { t };
                    vec![from.add(to.sub(from).scale(t))]
                })?;
                if settle {
                    for _ in 0..10 {
                        self.jitter();
                        self.pause(FRAME)?;
                    }
                }
                self.lift();
                self.pause(ms(60))
            }
            Step::Pinch { center, from, to, ms: time } => {
                self.glide(time, rotation, |t| {
                    let r = pt(0.0, (from + (to - from) * t) / 2.0);
                    vec![center.sub(r), center.add(r)]
                })?;
                self.lift();
                self.pause(ms(60))
            }
            Step::Keys(strokes) => {
                for (mods, key) in strokes {
                    self.keys_down = true;
                    if mods != 0 {
                        self.emit(Report::keyboard(mods, &[]), false).map_err(Stop::Lost)?;
                        self.pause(ms(15))?;
                    }
                    self.emit(Report::keyboard(mods, &[key]), false).map_err(Stop::Lost)?;
                    self.pause(ms(25))?;
                    self.emit(Report::keyboard(0, &[]), true).map_err(Stop::Lost)?;
                    self.keys_down = false;
                    self.pause(ms(20))?;
                }
                Ok(())
            }
            Step::Button(button) => {
                let (usage, presses, hold) = match button {
                    Button::Home => (consumer::MENU, 1, 60),
                    Button::AppSwitcher => (consumer::MENU, 2, 60),
                    Button::Siri => (consumer::MENU, 1, 1200),
                    Button::Lock => (consumer::POWER, 1, 80),
                    Button::VolumeUp => (consumer::VOLUME_UP, 1, 60),
                    Button::VolumeDown => (consumer::VOLUME_DOWN, 1, 60),
                    Button::Keyboard => (consumer::EJECT, 1, 60),
                };
                for _ in 0..presses {
                    self.emit(Report::consumer(usage), false).map_err(Stop::Lost)?;
                    let held = self.pause(ms(hold));
                    self.emit(Report::consumer(0), true).map_err(Stop::Lost)?;
                    held?;
                    self.pause(ms(90))?;
                }
                Ok(())
            }
            Step::Wait(time) => self.pause(ms(time)),
        }
    }

    fn glide(&mut self, time: u64, rotation: Rotation, at: impl Fn(f64) -> Vec<Pt>) -> Result<(), Stop> {
        let start = Instant::now();
        let time = Duration::from_millis(time.max(30));
        loop {
            let t = (start.elapsed().as_secs_f64() / time.as_secs_f64()).min(1.0);
            self.put(&at(t), rotation).map_err(Stop::Lost)?;
            if t >= 1.0 {
                return Ok(());
            }
            self.pause(FRAME)?;
        }
    }
}

/// Prøvetilstand uden telefon: skriver rapporterne ned i stedet for at sende dem.
pub struct Recorder {
    pub log: Arc<Mutex<Vec<Report>>>,
    pub shared: Arc<Shared>,
}
impl Sink for Recorder {
    fn ready(&self) -> bool {
        true
    }
    fn send(&mut self, report: &Report) -> Result<(), String> {
        // Samme tempo som en rigtig Bluetooth-forbindelse.
        std::thread::sleep(Duration::from_millis(8));
        crate::log!("sendt {report:?}");
        self.log.lock().unwrap().push(*report);
        Ok(())
    }
    fn poll(&mut self) {
        self.shared.set_ble(BleState::Connected("Prøve-iPhone".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Log = Arc<Mutex<Vec<Report>>>;

    fn start() -> (Arc<Shared>, Log) {
        let (shared, rx) = Shared::new();
        let log: Log = Arc::default();
        let (s, l) = (shared.clone(), log.clone());
        std::thread::spawn(move || {
            Engine::new(s, rx).run(move |shared, _| Ok(Recorder { log: l.clone(), shared }), true)
        });
        while !matches!(shared.ble(), BleState::Connected(_)) {
            std::thread::sleep(Duration::from_millis(2));
        }
        (shared, log)
    }
    fn touches(log: &Log) -> Vec<(bool, u16, u16)> {
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|r| match r {
                Report::Touch(b) => {
                    Some((b[0] == 1, u16::from_le_bytes([b[2], b[3]]), u16::from_le_bytes([b[4], b[5]])))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn tap_lifts_where_it_landed() {
        let (shared, log) = start();
        shared.script(vec![Step::Tap { p: pt(0.25, 0.75), hold: 0 }]).unwrap();
        assert_eq!(touches(&log), [(true, 2500, 7500), (false, 2500, 7500)]);
    }

    #[test]
    fn quick_click_is_held_long_enough() {
        let (shared, log) = start();
        let started = Instant::now();
        shared.send(Cmd::Down { p: pt(0.5, 0.5), pinch: false });
        shared.send(Cmd::Up(pt(0.5, 0.5)));
        while touches(&log).len() < 2 {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(started.elapsed() >= MIN_HOLD);
    }

    #[test]
    fn landscape_is_turned_to_portrait() {
        assert_eq!(Rotation::R90.apply(pt(0.0, 0.0)), pt(1.0, 0.0));
        assert_eq!(Rotation::R270.apply(pt(0.0, 0.0)), pt(0.0, 1.0));
        let (shared, log) = start();
        shared.set_rotation(Rotation::R90);
        shared.script(vec![Step::Tap { p: pt(0.1, 0.2), hold: 0 }]).unwrap();
        assert_eq!(touches(&log)[0], (true, 8000, 1000));
    }

    #[test]
    fn swipe_ends_at_the_goal_and_lifts() {
        let (shared, log) = start();
        shared.script(vec![Step::Swipe { from: pt(0.5, 0.8), to: pt(0.5, 0.2), ms: 200, settle: true }]).unwrap();
        let t = touches(&log);
        assert!(t.len() > 10, "{} punkter", t.len());
        assert_eq!(t[0], (true, 5000, 8000));
        let last = t[t.len() - 1];
        assert!(!last.0 && last.2 == 2000, "{last:?}");
        assert!(t.windows(2).all(|w| w[1].2 <= w[0].2 + JITTER));
    }

    #[test]
    fn wheel_moves_the_finger_and_always_lifts() {
        let (shared, log) = start();
        for _ in 0..30 {
            // Langt nok til, at fingeren må sættes ned flere gange.
            shared.send(Cmd::Wheel { p: pt(0.5, 0.5), dx: 0.0, dy: -1.0 });
        }
        std::thread::sleep(Duration::from_millis(200));
        while shared.sent.load(Ordering::Relaxed) == 0 || touches(&log).last().unwrap().0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(3000));
        let t = touches(&log);
        assert!(!t.last().unwrap().0);
        let lifts = t.iter().filter(|p| !p.0).count();
        assert!(lifts >= 2, "kun {lifts} løft");
        assert!(t.iter().all(|p| p.2 >= 500 && p.2 <= 9500 + JITTER));
    }

    #[test]
    fn the_user_interrupts_claude() {
        let (shared, log) = start();
        let user = shared.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            user.send(Cmd::Down { p: pt(0.9, 0.9), pinch: false });
            user.send(Cmd::Up(pt(0.9, 0.9)));
        });
        let result = shared.script(vec![Step::Tap { p: pt(0.1, 0.1), hold: 5000 }]);
        assert!(result.unwrap_err().contains("brugeren"));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            touches(&log),
            [(true, 1000, 1000), (false, 1000, 1000), (true, 9000, 9000), (false, 9000, 9000)]
        );
    }

    #[test]
    fn cancel_stops_typing_and_releases_the_key() {
        let (shared, log) = start();
        let user = shared.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            user.send(Cmd::Cancel);
        });
        assert!(shared.script(vec![Step::Keys(vec![(2, 4); 500])]).is_err());
        assert_eq!(log.lock().unwrap().last(), Some(&Report::keyboard(0, &[])));
    }

    #[test]
    fn app_switcher_is_two_presses() {
        let (shared, log) = start();
        shared.script(vec![Step::Button(Button::AppSwitcher)]).unwrap();
        let menu = Report::consumer(consumer::MENU);
        assert_eq!(*log.lock().unwrap(), [menu, Report::consumer(0), menu, Report::consumer(0)]);
    }
}
