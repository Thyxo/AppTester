mod apps;
mod appwin;
mod manifest;
mod secrets;
mod store;

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Manager, State, Url};

use apps::AppsFile;
use manifest::Meta;
use store::Store;

/// Det launcher-griddet viser for én app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppView {
    id: String,
    name: String,
    url: Url,
    preview: Option<Url>,
    /// Om der er gemt et Vercel bypass-token i keychain.
    has_bypass: bool,
    favorite: bool,
    last_opened: Option<u64>,
    /// Plads i brugerens egen rækkefølge (`None` = ikke placeret endnu).
    position: Option<usize>,
    /// Sidst hentede manifest-data (fra cache – virker offline).
    meta: Option<Meta>,
}

struct Http(reqwest::Client);

fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_cache_dir().map_err(|e| e.to_string())
}

#[tauri::command]
fn list_apps(
    app: AppHandle,
    apps: State<AppsFile>,
    store: State<Store>,
) -> Result<Vec<AppView>, String> {
    let cache = cache_dir(&app).ok();
    let order = store.read(|s| s.order.clone());
    let views = apps
        .load()?
        .iter()
        .map(|a| AppView {
            id: a.id.clone(),
            name: a.name.clone(),
            url: a.url.clone(),
            preview: a.preview.clone(),
            has_bypass: a.preview.is_some() && secrets::bypass_token(&a.id).is_some(),
            favorite: store.read(|s| s.favorites.contains(&a.id)),
            last_opened: store.read(|s| s.last_opened.get(&a.id).copied()),
            position: order.iter().position(|id| *id == a.id),
            meta: cache
                .as_deref()
                .and_then(|c| manifest::load_cached(c, &a.id)),
        })
        .collect();
    Ok(views)
}

/// Henter manifest + ikon på ny og opdaterer cachen.
#[tauri::command]
async fn refresh_meta(
    app: AppHandle,
    apps: State<'_, AppsFile>,
    http: State<'_, Http>,
    id: String,
) -> Result<Meta, String> {
    let entry = apps.find(&id)?;
    let meta = manifest::fetch(&http.0, &entry.url).await?;
    if let Err(err) = manifest::save_cached(&cache_dir(&app)?, &id, &meta) {
        eprintln!("Kunne ikke cache ikon for {id}: {err}");
    }
    Ok(meta)
}

#[tauri::command]
fn toggle_favorite(apps: State<AppsFile>, store: State<Store>, id: String) -> Result<bool, String> {
    apps.find(&id)?;
    Ok(store.update(|s| {
        if s.favorites.remove(&id) {
            false
        } else {
            s.favorites.insert(id);
            true
        }
    }))
}

/// Gemmer brugerens rækkefølge af app-kortene (træk og slip i launcheren).
#[tauri::command]
fn set_order(store: State<Store>, ids: Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<String> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect();
    store.update(|s| s.order = ids);
}

/// Gemmer (eller sletter ved tom streng) bypass-token til appens preview.
#[tauri::command]
fn set_bypass_token(apps: State<AppsFile>, id: String, token: String) -> Result<bool, String> {
    let entry = apps.find(&id)?;
    if entry.preview.is_none() {
        return Err(format!("{} har ingen \"preview\" i apps.json", entry.name));
    }
    secrets::set_bypass_token(&id, Some(&token))?;
    Ok(secrets::bypass_token(&id).is_some())
}

/// Skal være `async`: på Windows går WebView2 i baglås, hvis et vindue
/// oprettes fra en synkron kommando (den kører på hovedtråden).
#[tauri::command]
async fn open_app(
    app: AppHandle,
    apps: State<'_, AppsFile>,
    store: State<'_, Store>,
    id: String,
) -> Result<(), String> {
    let entry = apps.find(&id)?;
    let meta = cache_dir(&app)
        .ok()
        .and_then(|c| manifest::load_cached(&c, &id));
    appwin::open(&app, &entry, meta.as_ref())
        .map_err(|e| format!("{} kunne ikke åbnes: {e}", entry.name))?;
    store.update(|s| s.last_opened.insert(id, store::now_ms()));
    Ok(())
}

/// Åbner to apps – eller samme app to gange – side om side i ét vindue.
/// Samme app får en anden enhed i højre side, så den kan sammenlignes.
#[tauri::command]
async fn open_side_by_side(
    app: AppHandle,
    apps: State<'_, AppsFile>,
    store: State<'_, Store>,
    ids: Vec<String>,
) -> Result<(), String> {
    let (left, right) = match ids.as_slice() {
        [a] => (a.clone(), a.clone()),
        [a, b] => (a.clone(), b.clone()),
        _ => return Err("Vælg én eller to apps.".into()),
    };
    let a = apps.find(&left)?;
    let b = apps.find(&right)?;
    let cache = cache_dir(&app).ok();
    let meta = |id: &str| cache.as_deref().and_then(|c| manifest::load_cached(c, id));
    let (meta_a, meta_b) = (meta(&a.id), meta(&b.id));
    let right_device = (left == right).then(|| {
        let current = store
            .read(|s| s.devices.get(&left).map(|c| c.device.clone()))
            .unwrap_or_default();
        let other = if current == "pixel-8" {
            "iphone-15-pro"
        } else {
            "pixel-8"
        };
        (appwin::device::index_of(other), false)
    });
    appwin::open_side_by_side(
        &app,
        [
            appwin::ScreenSpec {
                entry: &a,
                meta: meta_a.as_ref(),
                device: None,
            },
            appwin::ScreenSpec {
                entry: &b,
                meta: meta_b.as_ref(),
                device: right_device,
            },
        ],
    )?;
    let now = store::now_ms();
    store.update(|s| {
        s.last_opened.insert(left, now);
        s.last_opened.insert(right, now);
    });
    Ok(())
}

/// Tilføjer en app ud fra et link. Navn og ikon hentes fra appens manifest,
/// hvis det kan lade sig gøre (ellers bruges domænet).
#[tauri::command]
async fn add_app(
    app: AppHandle,
    apps: State<'_, AppsFile>,
    http: State<'_, Http>,
    url: String,
    name: Option<String>,
    preview: Option<String>,
) -> Result<String, String> {
    let address = apps::normalize_url(&url)?;
    let meta = manifest::fetch(&http.0, &address).await.ok();
    let name = name
        .filter(|n| !n.trim().is_empty())
        .or_else(|| meta.as_ref().and_then(|m| m.name.clone()));
    let entry = apps.add(address.as_str(), name.as_deref(), preview.as_deref())?;
    if let (Some(meta), Ok(cache)) = (meta, cache_dir(&app)) {
        let _ = manifest::save_cached(&cache, &entry.id, &meta);
    }
    Ok(entry.id)
}

/// Fjerner appen fra listen (dens gemte data i app-vinduet bevares).
#[tauri::command]
fn remove_app(app: AppHandle, apps: State<AppsFile>, id: String) -> Result<(), String> {
    apps.remove(&id)?;
    appwin::close_app(&app, &id);
    Ok(())
}

/// Åbner apps.json i standardeditoren (Notesblok, hvis .json ikke har en).
#[tauri::command]
fn edit_apps_file(app: AppHandle, apps: State<AppsFile>) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    apps.ensure_exists()
        .map_err(|e| format!("Kan ikke oprette {}: {e}", apps.path().display()))?;
    let path = apps.path().to_string_lossy().into_owned();
    let opened = app.opener().open_path(&path, None::<&str>);
    #[cfg(windows)]
    let opened = opened.or_else(|_| app.opener().open_path(&path, Some("notepad.exe")));
    opened.map_err(|e| format!("Kunne ikke åbne {path}: {e}"))
}

/// Mockup-rammen henter sit udgangspunkt (enheder, layout, status).
#[tauri::command]
fn frame_init(app: AppHandle, label: String) -> Result<appwin::FrameInit, String> {
    appwin::frame_init(&app, &label).ok_or_else(|| "Vinduet er lukket".into())
}

/// Knapper i mockup-rammens værktøjslinje.
#[tauri::command]
fn frame_action(app: AppHandle, label: String, action: String) -> Result<(), String> {
    appwin::actions::run(&app, &label, &action)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let apps = AppsFile::new(config_dir.join("apps.json"));
            if let Err(err) = apps.ensure_exists() {
                eprintln!("Kunne ikke oprette {}: {err}", apps.path().display());
            }
            app.manage(apps);
            app.manage(Store::load(config_dir.join("state.json")));
            app.manage(Http(manifest::http_client()));
            app.manage(appwin::Windows::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_apps,
            refresh_meta,
            toggle_favorite,
            set_bypass_token,
            add_app,
            remove_app,
            edit_apps_file,
            open_app,
            open_side_by_side,
            set_order,
            frame_init,
            frame_action
        ])
        .run(tauri::generate_context!())
        .expect("PWA Launcher kunne ikke starte");
}
