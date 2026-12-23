//! Værktøjerne, som Claude kan bruge. Koordinater er pixels i skærmbilledet fra `screenshot`,
//! hvor den længste side altid er 1000.

use crate::{
    airplay::State,
    app::{App, rgb},
    input::{BleState, Button, Pt, Step, pt},
    keys, ocr,
    video::Shot,
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};

const LONG_SIDE: f64 = 1000.0;

type Content = Vec<Value>;

/// Listen, som Claude får. Uafhængig af, om vinduet kører.
pub fn list() -> Value {
    let shot = json!({"type": "boolean", "description": "Få et nyt skærmbillede med tilbage (standard: ja)"});
    let tool = |name: &str, text: &str, props: Value, required: Value| {
        let mut props = props;
        if !matches!(name, "status" | "screenshot" | "read_screen") {
            props["screenshot"] = shot.clone();
        }
        json!({"name": name, "description": text,
               "inputSchema": {"type": "object", "properties": props, "required": required}})
    };
    let num = |d: &str| json!({"type": "number", "description": d});
    let text = |d: &str| json!({"type": "string", "description": d});
    json!([
        tool("status", "Er iPhonens skærm og styring forbundet? Brug den først, hvis noget fejler.", json!({}), json!([])),
        tool(
            "screenshot",
            "Se iPhonens skærm. Længste side er 1000 pixels, og alle x/y i de andre værktøjer er pixels i dette billede.",
            json!({"save": {"type": "boolean", "description": "Gem også i fuld størrelse i Billeder\\AppTester og få stien"}}),
            json!([])
        ),
        tool(
            "read_screen",
            "Al tekst på skærmen med midtpunkt (x, y). Hurtigere og mere præcis end at gætte koordinater ud fra billedet.",
            json!({}),
            json!([])
        ),
        tool(
            "tap",
            "Tryk på en tekst (text) eller et punkt (x, y).",
            json!({
                "text": text("Tekst på skærmen, der skal trykkes på"),
                "index": {"type": "integer", "description": "Hvilken, hvis teksten findes flere steder (1 = bedste match)"},
                "x": num("Pixels fra venstre"), "y": num("Pixels fra toppen"),
                "hold_ms": num("Hold fingeren nede så længe (600+ = langt tryk)"),
                "count": {"type": "integer", "description": "Antal tryk (2 = dobbelttryk)"}
            }),
            json!([])
        ),
        tool(
            "swipe",
            "Træk fingeren fra et punkt til et andet. Også til skydere og swipe-skrivning.",
            json!({"x1": num("Fra x"), "y1": num("Fra y"), "x2": num("Til x"), "y2": num("Til y"),
                   "ms": num("Varighed (standard 300)"),
                   "settle": {"type": "boolean", "description": "Stands før løft, så intet glider videre"}}),
            json!(["x1", "y1", "x2", "y2"])
        ),
        tool(
            "scroll",
            "Rul indholdet. down = se det, der ligger længere nede.",
            json!({"direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                   "amount": num("Andel af skærmen, 0.1-0.8 (standard 0.5)"),
                   "x": num("Rul i dette område (standard midten)"), "y": num("")}),
            json!(["direction"])
        ),
        tool(
            "pinch",
            "Knib med to fingre. scale over 1 zoomer ind, under 1 zoomer ud.",
            json!({"scale": num("Fx 2 eller 0.5"), "x": num("Midte x"), "y": num("Midte y")}),
            json!(["scale"])
        ),
        tool(
            "type_text",
            "Skriv i det felt, der har markøren, som et Bluetooth-tastatur. Tryk på feltet først. Skal selve skærmtastaturet testes (fx SecretKeys), så brug tap på tasterne i stedet.",
            json!({"text": text("Teksten"), "enter": {"type": "boolean", "description": "Tryk retur bagefter"}}),
            json!(["text"])
        ),
        tool(
            "press_key",
            "Tryk en tast eller genvej: return, backspace, escape, tab, space, up/down/left/right, cmd+a, cmd+space, shift+tab …",
            json!({"key": text("Tasten"), "count": {"type": "integer", "description": "Antal gange"}}),
            json!(["key"])
        ),
        tool(
            "button",
            "Telefonens knapper. keyboard viser/skjuler skærmtastaturet.",
            json!({"name": {"type": "string", "enum": ["home", "app_switcher", "back", "keyboard", "lock", "volume_up", "volume_down", "siri"]}}),
            json!(["name"])
        ),
        tool("open_app", "Åbn en app ved navn gennem Spotlight.", json!({"name": text("Appens navn")}), json!(["name"])),
        tool(
            "wait_for",
            "Vent, til en tekst er på skærmen (eller er væk).",
            json!({"text": text("Teksten"), "gone": {"type": "boolean", "description": "Vent på, at den forsvinder"},
                   "timeout_s": num("Højst så længe (standard 10)")}),
            json!(["text"])
        ),
        tool(
            "run",
            "Kør flere handlinger i træk uden skærmbilleder imellem. Meget hurtigere, når du kender vejen. Stopper ved første fejl.",
            json!({"steps": {"type": "array", "items": {"type": "object", "properties": {
                "tool": text("tap, swipe, scroll, pinch, type_text, press_key, button, open_app, wait_for eller wait"),
                "args": {"type": "object", "description": "Værktøjets argumenter (wait: {ms})"}}, "required": ["tool"]}}}),
            json!(["steps"])
        ),
    ])
}

fn say(text: impl Into<String>) -> Value {
    json!({"type": "text", "text": text.into()})
}

fn frame(shot: &Shot) -> (f64, f64) {
    let (w, h) = (shot.width as f64, shot.height as f64);
    let k = LONG_SIDE / w.max(h);
    ((w * k).round(), (h * k).round())
}

fn look(app: &App) -> Result<Shot, String> {
    app.video.snapshot().ok_or_else(|| {
        "iPhonens skærm er ikke forbundet. Brugeren skal åbne Kontrolcenter, trykke Skærmspejling og vælge AppTester".into()
    })
}

fn picture(shot: &Shot) -> Result<Value, String> {
    let (w, h) = frame(shot);
    let small = image::imageops::resize(&rgb(shot), w as u32, h as u32, image::imageops::FilterType::CatmullRom);
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85).encode_image(&small).map_err(|e| e.to_string())?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    Ok(json!({"type": "image", "data": data, "mimeType": "image/jpeg"}))
}

/// Et groft aftryk af billedet til at se, om noget bevæger sig.
fn print(shot: &Shot) -> Vec<u8> {
    let (w, h) = (shot.width as usize, shot.height as usize);
    (0..64 * 32).map(|i| shot.bgra[((i / 32 * h / 64) * w + i % 32 * w / 32) * 4 + 1]).collect()
}
fn differs(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 12).count() > a.len() / 200
}

/// Venter, til animationer er færdige.
fn settle(app: &App, limit: Duration) {
    let until = Instant::now() + limit;
    thread::sleep(Duration::from_millis(150));
    let Some(mut before) = app.video.snapshot().map(|s| print(&s)) else { return };
    let mut still = 0;
    while Instant::now() < until && still < 2 {
        thread::sleep(Duration::from_millis(90));
        let Some(now) = app.video.snapshot().map(|s| print(&s)) else { return };
        still = if differs(&before, &now) { 0 } else { still + 1 };
        before = now;
    }
}

fn number(args: &Value, key: &str) -> Option<f64> {
    args[key].as_f64().filter(|v| v.is_finite())
}

fn point(app: &App, args: &Value, x: &str, y: &str) -> Result<Option<Pt>, String> {
    let (Some(px), Some(py)) = (number(args, x), number(args, y)) else { return Ok(None) };
    let (w, h) = frame(&look(app)?);
    if !(0.0..=w).contains(&px) || !(0.0..=h).contains(&py) {
        return Err(format!("({px}, {py}) ligger uden for skærmen, som er {w} x {h}"));
    }
    Ok(Some(pt(px / w, py / h)))
}

fn locate(app: &App, text: &str, index: usize) -> Result<Pt, String> {
    // Teksten kan være på vej ind i en animation.
    let until = Instant::now() + Duration::from_millis(2500);
    loop {
        let lines = ocr::read(&look(app)?)?;
        let hits = ocr::find(&lines, text);
        if let Some(r) = hits.get(index.max(1) - 1) {
            return Ok(pt((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0));
        }
        if Instant::now() > until {
            let seen: Vec<_> = lines.iter().map(ocr::Line::text).take(40).collect();
            return Err(format!("Fandt ikke \"{text}\" ({} match). På skærmen står: {}", hits.len(), seen.join(" | ")));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// Udfører en handling. Teksten er det, brugeren ser i vinduet imens.
fn act(app: &App, name: &str, args: &Value) -> Result<(), String> {
    let settings = app.settings();
    let layout = settings.layout;
    let needs_keyboard = || {
        if settings.bt_keyboard {
            Ok(())
        } else {
            Err("Bluetooth-tastaturet er slået fra i AppTester. Tryk på tasterne på skærmen med tap i stedet".to_string())
        }
    };
    let touch = matches!(name, "tap" | "swipe" | "scroll" | "pinch") || args["name"] == "back";
    if touch && !settings.touch {
        return Err("AppTester står på Mus. Brugeren skal vælge Touch, før Claude kan trykke".into());
    }
    let center = |x: f64, y: f64| -> Result<Pt, String> { Ok(point(app, args, "x", "y")?.unwrap_or(pt(x, y))) };
    match name {
        "tap" => {
            let p = match (args["text"].as_str(), point(app, args, "x", "y")?) {
                (_, Some(p)) => p,
                (Some(text), None) => locate(app, text, args["index"].as_u64().unwrap_or(1) as usize)?,
                (None, None) => return Err("tap kræver text eller x og y".into()),
            };
            let hold = number(args, "hold_ms").unwrap_or(0.0).clamp(0.0, 10_000.0) as u64;
            let count = args["count"].as_u64().unwrap_or(1).clamp(1, 20) as usize;
            app.input.script(vec![Step::Tap { p, hold }; count])
        }
        "swipe" => {
            let missing = "swipe kræver x1, y1, x2 og y2";
            let from = point(app, args, "x1", "y1")?.ok_or(missing)?;
            let to = point(app, args, "x2", "y2")?.ok_or(missing)?;
            let ms = number(args, "ms").unwrap_or(300.0).clamp(30.0, 10_000.0) as u64;
            app.input.script(vec![Step::Swipe { from, to, ms, settle: args["settle"].as_bool().unwrap_or(false) }])
        }
        "scroll" => {
            let c = center(0.5, 0.5)?;
            let amount = number(args, "amount").unwrap_or(0.5).clamp(0.05, 0.8) / 2.0;
            let (dx, dy) = match args["direction"].as_str() {
                Some("down") => (0.0, -amount),
                Some("up") => (0.0, amount),
                Some("right") => (-amount, 0.0),
                Some("left") => (amount, 0.0),
                _ => return Err("direction skal være up, down, left eller right".into()),
            };
            // Hold fingeren væk fra kanterne, hvor iOS har sine egne bevægelser.
            let clear = |v: f64, d: f64| v.clamp(0.08 + d.abs(), 0.92 - d.abs());
            let c = pt(if dx != 0.0 { clear(c.x, dx) } else { c.x }, if dy != 0.0 { clear(c.y, dy) } else { c.y });
            let (from, to) = (pt(c.x - dx, c.y - dy), pt(c.x + dx, c.y + dy));
            app.input.script(vec![Step::Swipe { from, to, ms: 350, settle: true }])
        }
        "pinch" => {
            let scale = number(args, "scale").filter(|s| *s > 0.0).ok_or("pinch kræver scale")?.clamp(0.1, 10.0);
            let (from, to) = if scale > 1.0 { (0.6 / scale, 0.6) } else { (0.6, 0.6 * scale) };
            app.input.script(vec![Step::Pinch { center: center(0.5, 0.5)?, from, to, ms: 400 }])
        }
        "type_text" => {
            needs_keyboard()?;
            let (mut strokes, skipped) = keys::for_text(args["text"].as_str().ok_or("type_text kræver text")?, layout);
            if args["enter"].as_bool() == Some(true) {
                strokes.push((0, 0x28));
            }
            app.input.script(vec![Step::Keys(strokes)])?;
            if skipped.is_empty() { Ok(()) } else { Err(format!("Skrev resten, men kunne ikke skrive: {skipped}")) }
        }
        "press_key" => {
            needs_keyboard()?;
            let key = args["key"].as_str().ok_or("press_key kræver key")?;
            let stroke = keys::for_name(key, layout).ok_or_else(|| format!("Kender ikke tasten {key}"))?;
            let count = args["count"].as_u64().unwrap_or(1).clamp(1, 200) as usize;
            app.input.script(vec![Step::Keys(vec![stroke; count])])
        }
        "button" => {
            let step = match args["name"].as_str() {
                Some("home") => Step::Button(Button::Home),
                Some("app_switcher") => Step::Button(Button::AppSwitcher),
                Some("keyboard") => Step::Button(Button::Keyboard),
                Some("lock") => Step::Button(Button::Lock),
                Some("volume_up") => Step::Button(Button::VolumeUp),
                Some("volume_down") => Step::Button(Button::VolumeDown),
                Some("siri") => Step::Button(Button::Siri),
                Some("back") => Step::Swipe { from: pt(0.003, 0.5), to: pt(0.7, 0.5), ms: 250, settle: false },
                _ => return Err("Ukendt knap".into()),
            };
            app.input.script(vec![step])
        }
        "open_app" => {
            needs_keyboard()?;
            let (strokes, _) = keys::for_text(args["name"].as_str().ok_or("open_app kræver name")?, layout);
            app.input.script(vec![Step::Button(Button::Home), Step::Wait(500), Step::Keys(vec![(keys::CMD, 0x2C)])])?;
            settle(app, Duration::from_millis(1500));
            app.input.script(vec![Step::Keys(strokes), Step::Wait(900), Step::Keys(vec![(0, 0x28)]), Step::Wait(400)])
        }
        "wait_for" => {
            let text = args["text"].as_str().ok_or("wait_for kræver text")?;
            let gone = args["gone"].as_bool().unwrap_or(false);
            let limit = number(args, "timeout_s").unwrap_or(10.0).clamp(0.5, 120.0);
            let until = Instant::now() + Duration::from_secs_f64(limit);
            loop {
                if ocr::find(&ocr::read(&look(app)?)?, text).is_empty() == gone {
                    return Ok(());
                }
                if Instant::now() > until {
                    let what = if gone { "forsvandt ikke" } else { "kom ikke" };
                    return Err(format!("\"{text}\" {what} inden for {limit} sekunder"));
                }
                if !app.settings().claude {
                    return Err("Stoppet af brugeren i AppTester".into());
                }
                thread::sleep(Duration::from_millis(250));
            }
        }
        "wait" => app.input.script(vec![Step::Wait(number(args, "ms").unwrap_or(500.0).clamp(0.0, 60_000.0) as u64)]),
        _ => Err(format!("Ukendt værktøj: {name}")),
    }
}

/// Kort dansk tekst til vinduet. Skrevet tekst vises aldrig.
fn describe(name: &str, args: &Value) -> String {
    let text = |k: &str| args[k].as_str().unwrap_or("").chars().take(24).collect::<String>();
    match name {
        "tap" if args["text"].is_string() => format!("Trykker på {}", text("text")),
        "tap" => "Trykker".into(),
        "swipe" => "Swiper".into(),
        "scroll" => "Ruller".into(),
        "pinch" => "Zoomer".into(),
        "type_text" => "Skriver".into(),
        "press_key" => format!("Taster {}", text("key")),
        "button" => "Trykker på en knap".into(),
        "open_app" => format!("Åbner {}", text("name")),
        "wait_for" => format!("Venter på {}", text("text")),
        "screenshot" | "read_screen" => "Kigger på skærmen".into(),
        _ => "Arbejder".into(),
    }
}

fn status(app: &App) -> Value {
    let screen = match app.airplay.state() {
        State::Live => {
            let size = app.video.snapshot().map(|s| frame(&s)).unwrap_or_default();
            json!({"forbundet": true, "bredde": size.0, "højde": size.1})
        }
        State::Failed(why) => json!({"forbundet": false, "fejl": why}),
        _ => json!({"forbundet": false, "gør": "Kontrolcenter → Skærmspejling → AppTester på iPhonen"}),
    };
    let control = match app.input.ble() {
        BleState::Connected(name) => json!({"forbundet": true, "telefon": name}),
        BleState::Failed(why) => json!({"forbundet": false, "fejl": why}),
        BleState::Pairing => json!({"forbundet": false, "gør": "Godkend parringen på pc'en og iPhonen"}),
        _ => json!({"forbundet": false, "gør": "Indstillinger → Bluetooth på iPhonen, og vælg pc'en"}),
    };
    let s = app.settings();
    json!({"skærm": screen, "styring": control, "tilstand": if s.touch { "touch" } else { "mus" },
           "bluetooth_tastatur": s.bt_keyboard, "version": env!("CARGO_PKG_VERSION")})
}

pub fn call(app: &App, name: &str, args: &Value) -> Result<Content, String> {
    if name == "_cancel" {
        app.input.send(crate::input::Cmd::Cancel);
        return Ok(vec![]);
    }
    if name == "status" {
        return Ok(vec![say(status(app).to_string())]);
    }
    if !app.settings().claude {
        return Err("Claude er slået fra i AppTester. Brugeren skal slå \"Claude må styre\" til i vinduet".into());
    }
    let _turn = app.turn.lock().unwrap_or_else(|e| e.into_inner());
    let show = |doing: Option<String>| {
        let mut c = app.claude.lock().unwrap();
        c.last = Some(Instant::now());
        c.doing = doing;
        drop(c);
        app.input.changed();
    };
    show(Some(describe(name, args)));
    let result = work(app, name, args, &|step, args| show(Some(describe(step, args))));
    show(None);
    result
}

fn work(app: &App, name: &str, args: &Value, show: &dyn Fn(&str, &Value)) -> Result<Content, String> {
    match name {
        "screenshot" => {
            let shot = look(app)?;
            let (w, h) = frame(&shot);
            let mut out = vec![picture(&shot)?, say(format!("{w} x {h}"))];
            if args["save"].as_bool() == Some(true) {
                out.push(say(format!("Gemt: {}", app.save_shot(&shot)?.display())));
            }
            return Ok(out);
        }
        "read_screen" => {
            let shot = look(app)?;
            let (w, h) = frame(&shot);
            let lines = ocr::read(&shot)?;
            let rows = lines.iter().map(|l| {
                let r = l.rect();
                format!("({:.0}, {:.0}) {}", (r[0] + r[2]) / 2.0 * w, (r[1] + r[3]) / 2.0 * h, l.text())
            });
            let text = rows.collect::<Vec<_>>().join("\n");
            return Ok(vec![say(if text.is_empty() { "Ingen tekst på skærmen".into() } else { text })]);
        }
        "run" => {
            let steps = args["steps"].as_array().ok_or("run kræver steps")?;
            for (i, step) in steps.iter().enumerate() {
                let tool = step["tool"].as_str().unwrap_or("");
                show(tool, &step["args"]);
                act(app, tool, &step["args"]).map_err(|e| format!("Trin {} ({tool}): {e}", i + 1))?;
                if i + 1 < steps.len() && tool != "wait" {
                    settle(app, Duration::from_millis(1200));
                }
            }
        }
        _ => act(app, name, args)?,
    }
    let mut out = vec![];
    if args["screenshot"].as_bool() != Some(false) {
        settle(app, Duration::from_millis(1800));
        // Handlingen er udført, også selvom billedet mangler (fx når telefonen låses).
        match look(app).and_then(|shot| picture(&shot)) {
            Ok(image) => out.push(image),
            Err(why) => out.push(say(why)),
        }
    }
    out.push(say("OK"));
    Ok(out)
}
