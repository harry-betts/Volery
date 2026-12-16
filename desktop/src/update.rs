//! In-app updates from the GitHub releases. Tauri's updater downloads and
//! installs, and checks its own (classical) signature; before anything is
//! installed the download must also carry Volery's post-quantum signature.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_updater::{Update, UpdaterExt};
use volery_crypto::{
    app_update,
    sig::{Signature, VerifyingKey},
};

const ENDPOINT: &str = "https://github.com/harry-betts/Volery/releases/latest/download/latest.json";

#[cfg(target_os = "linux")]
const OS: &str = "linux";
#[cfg(target_os = "macos")]
const OS: &str = "darwin";
#[cfg(target_os = "windows")]
const OS: &str = "windows";

fn target() -> String {
    format!("{OS}-{}", std::env::consts::ARCH)
}

/// The public halves of the keys releases are signed with, from
/// `scripts/setup-app-updates.sh`. Empty until that has been run.
#[derive(Deserialize)]
struct Keys {
    minisign: String,
    volery: String,
}

fn config() -> Option<(Keys, String)> {
    #[allow(unused_mut)]
    let (mut keys, mut endpoint) = (include_str!("../update-keys.json").to_owned(), ENDPOINT.to_owned());
    #[cfg(debug_assertions)]
    {
        if let Ok(path) = std::env::var("VOLERY_TEST_UPDATE_KEYS") {
            keys = std::fs::read_to_string(path).ok()?;
        }
        if let Ok(url) = std::env::var("VOLERY_TEST_UPDATE_ENDPOINT") {
            endpoint = url;
        }
    }
    let keys: Keys = serde_json::from_str(&keys).ok()?;
    (!keys.minisign.is_empty() && !keys.volery.is_empty()).then_some((keys, endpoint))
}

/// Whether this copy can replace itself. On Linux only the AppImage can: a
/// .deb or .rpm belongs to the package manager, and a local build to its checkout.
fn supported() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some()
}

async fn find(app: &AppHandle, keys: &Keys, endpoint: &str) -> Result<Option<Update>, String> {
    let url = endpoint.parse().map_err(|e| format!("{e}"))?;
    let updater = app.updater_builder().pubkey(keys.minisign.clone()).endpoints(vec![url]).and_then(|b| b.build()).map_err(|e| e.to_string())?;
    updater.check().await.map_err(|e| e.to_string())
}

fn verify(keys: &Keys, update: &Update, file: &[u8]) -> Result<(), String> {
    let refused = || "The update isn't signed by Volery, so it wasn't installed.".to_owned();
    let target = target();
    let signature = update.raw_json["platforms"][&target]["volery_signature"].as_str().ok_or_else(refused)?;
    let signature = Signature::from_bytes(&hex::decode(signature).map_err(|_| refused())?).map_err(|_| refused())?;
    let key = VerifyingKey::from_bytes(&hex::decode(&keys.volery).map_err(|_| refused())?).map_err(|_| refused())?;
    app_update::verify(&key, &update.version, &target, file, &signature).map_err(|_| refused())
}

#[derive(Serialize)]
pub struct Status {
    /// This copy updates itself.
    enabled: bool,
    /// The newer version there is to install.
    version: Option<String>,
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Status, String> {
    let Some((keys, endpoint)) = config().filter(|_| supported()) else { return Ok(Status { enabled: false, version: None }) };
    let found = find(&app, &keys, &endpoint).await?;
    Ok(Status { enabled: true, version: found.map(|u| u.version) })
}

/// Downloads, verifies and installs the newest release. The caller restarts.
pub async fn install(app: &AppHandle) -> Result<(), String> {
    let (keys, endpoint) = config().filter(|_| supported()).ok_or("This copy of Volery can't update itself.")?;
    let update = find(app, &keys, &endpoint).await?.ok_or("Volery is already up to date.")?;
    let file = update.download(|_, _| {}, || {}).await.map_err(|e| format!("Couldn't download the update: {e}"))?;
    verify(&keys, &update, &file)?;
    update.install(file).map_err(|e| format!("Couldn't install the update: {e}"))
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), String> {
    install(&app).await?;
    app.restart()
}
