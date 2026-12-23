//! Claudes vej ind. Vinduet lytter på et lokalt navngivet rør, og `AppTester.exe mcp` oversætter
//! mellem Claude (JSON-RPC på stdin/stdout) og røret. Intet er åbent på netværket.

use crate::{app::App, tools};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::windows::io::FromRawHandle,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE},
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::*,
    },
    core::HSTRING,
};

fn pipe_name() -> String {
    // Eget navn pr. bruger, så to konti på samme pc ikke rammer hinanden.
    format!(r"\\.\pipe\AppTester-{}", std::env::var("USERNAME").unwrap_or_default())
}

/// Det, Claude får at vide, når den forbinder sig.
const INSTRUCTIONS: &str = "\
Styrer brugerens rigtige iPhone. Begynd med screenshot eller read_screen. Brug helst tap med text. \
Brug run til flere trin i træk. Bliver du afbrudt af brugeren, så stop og spørg.

Ny version af en app, brugeren er ved at teste, må du selv hente i SideStore:
1. Er versionen lige udgivet, så vent, til den står i appens SideStore-source (sidestore/apps.json på main i appens repo).
2. open_app SideStore, tryk My Apps, og træk ned for at opdatere listen. Ser du ikke opdateringen, så se under Sources eller Browse.
3. Tryk Update ud for netop den app. Spørger SideStore, om app-udvidelser skal beholdes, så behold dem.
4. Bliv i SideStore, til den er færdig (wait_for med timeout_s 120, evt. flere gange). Åbn så appen, og tjek versionen.
Kan SideStore ikke forbinde, så tjek, at dens VPN-app (fx LocalDevVPN eller StosVPN) er slået til, og prøv én gang til.
Opdatér, geninstallér eller slet aldrig SideStore selv, LiveContainer eller andre apps uden at spørge: brugeren har en særlig \
SideStore med ur-understøttelse. Deaktivér ikke apps for at få plads. Skal der bruges Apple ID, adgangskode, kode eller Face ID, \
så lad brugeren gøre det.";

/// Kører i vinduets proces.
pub fn serve(app: Arc<App>) {
    thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            let name = HSTRING::from(pipe_name());
            loop {
                // SAFETY: røret er lokalt (fjernklienter afvises); håndtaget går videre til File, som lukker det.
                let file = unsafe {
                    let pipe = CreateNamedPipeW(
                        &name,
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        PIPE_UNLIMITED_INSTANCES,
                        1 << 16,
                        1 << 16,
                        0,
                        None,
                    );
                    if pipe == INVALID_HANDLE_VALUE {
                        crate::log!("mcp: {}", windows::core::Error::from_win32());
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    let connected = ConnectNamedPipe(pipe, None);
                    let file = File::from_raw_handle(pipe.0);
                    if connected.is_err_and(|e| e.code() != ERROR_PIPE_CONNECTED.to_hresult()) {
                        continue;
                    }
                    file
                };
                let app = app.clone();
                thread::spawn(move || {
                    let _ = client(&app, file);
                });
            }
        })
        .expect("tråd");
}

fn client(app: &App, file: File) -> std::io::Result<()> {
    let mut reader = BufReader::new(file.try_clone()?);
    let mut writer = file;
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(r) => match tools::call(app, r["tool"].as_str().unwrap_or(""), &r["args"]) {
                Ok(content) => json!({"content": content, "isError": false}),
                Err(why) => json!({"content": [{"type": "text", "text": why}], "isError": true}),
            },
            Err(_) => json!({"content": [{"type": "text", "text": "Ugyldig besked"}], "isError": true}),
        };
        writer.write_all(format!("{answer}\n").as_bytes())?;
        line.clear();
    }
    Ok(())
}

fn connect() -> Result<File, String> {
    let open = || OpenOptions::new().read(true).write(true).open(pipe_name());
    if let Ok(file) = open() {
        return Ok(file);
    }
    // Vinduet er lukket: åbn det, og vent på det.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("AppTester kunne ikke åbnes: {e}"))?;
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(150));
        if let Ok(file) = open() {
            return Ok(file);
        }
    }
    Err("AppTester er ikke åben".into())
}

fn ask(tool: &str, args: &Value) -> Value {
    let result = (|| -> Result<Value, String> {
        let mut file = connect()?;
        file.write_all(format!("{}\n", json!({"tool": tool, "args": args})).as_bytes()).map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(file).read_line(&mut line).map_err(|e| e.to_string())?;
        serde_json::from_str(&line).map_err(|_| "AppTester blev lukket".into())
    })();
    result.unwrap_or_else(|why| json!({"content": [{"type": "text", "text": why}], "isError": true}))
}

/// `AppTester.exe mcp`
pub fn stdio() {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let reply = move |id: &Value, body: Value| {
        let mut message = json!({"jsonrpc": "2.0", "id": id});
        message.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
        let mut out = out.lock().unwrap();
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    };
    let mut running = vec![];
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        let id = m["id"].clone();
        match m["method"].as_str().unwrap_or("") {
            "initialize" => reply(
                &id,
                json!({"result": {
                    "protocolVersion": m["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "AppTester", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS
                }}),
            ),
            "tools/list" => reply(&id, json!({"result": {"tools": tools::list()}})),
            "tools/call" => {
                let reply = reply.clone();
                running.push(thread::spawn(move || {
                    let p = &m["params"];
                    reply(&id, json!({"result": ask(p["name"].as_str().unwrap_or(""), &p["arguments"])}));
                }));
                running.retain(|t| !t.is_finished());
            }
            "notifications/cancelled" => {
                ask("_cancel", &Value::Null);
            }
            "ping" => reply(&id, json!({"result": {}})),
            _ if !id.is_null() => reply(&id, json!({"error": {"code": -32601, "message": "Ukendt metode"}})),
            _ => {}
        }
    }
    for thread in running {
        let _ = thread.join();
    }
}
