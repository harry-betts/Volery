//! The Volery desktop app. The UI is the web app from `ui/`, bundled into the
//! binary; it connects to the Volery server over the same encrypted WebSocket
//! as a browser. This side only does what a web page can't: native
//! notifications, saving the recovery kit, and sending links to the browser.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod update;

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

fn focus(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Shows a system notification. On Linux, clicking it opens `path` in the app.
#[tauri::command]
fn notify(app: AppHandle, title: String, body: String, path: String) {
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.appname("Volery").summary(&title).body(&body);
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon("volery-desktop").action("default", "Open");
            let Ok(shown) = n.show() else { return };
            shown.wait_for_action(|action| {
                if action != "default" {
                    return;
                }
                focus(&app);
                if let Some(w) = app.get_webview_window("main")
                    && let Ok(path) = serde_json::to_string(&path)
                {
                    let _ = w.eval(format!("window.__voleryOpen?.({path})"));
                }
            });
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            let _ = (&app, &path);
            let _ = n.show();
        }
    });
}

/// Asks where to save the recovery kit and writes it there. False if cancelled.
#[tauri::command]
async fn save_recovery_kit(app: AppHandle, text: String) -> Result<bool, String> {
    let Some(file) = app.dialog().file().set_file_name("volery-recovery-kit.txt").add_filter("Text", &["txt"]).blocking_save_file() else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    // Only the owner may read it: it opens the whole account.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&path).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Asks where to save a text file (an exported chat) and writes it there. False if cancelled.
#[tauri::command]
async fn save_text_file(app: AppHandle, name: String, text: String) -> Result<bool, String> {
    // Only a plain file name: the person picks the folder.
    let name: String = name.chars().filter(|c| !matches!(c, '/' | '\\' | '\0')).take(100).collect();
    let Some(file) = app.dialog().file().set_file_name(&name).add_filter("Markdown", &["md"]).blocking_save_file() else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Links that may be handed to the system browser.
fn open_outside(app: &AppHandle, url: &tauri::Url) {
    if matches!(url.scheme(), "https" | "http" | "mailto") {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}

fn is_app(url: &tauri::Url) -> bool {
    // tauri://localhost on Linux and macOS, http://tauri.localhost on Windows.
    matches!((url.scheme(), url.host_str()), ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost")))
}

fn main() {
    // WebKitGTK on NVIDIA under Wayland crashes on explicit sync; this keeps
    // GPU rendering on and avoids it.
    #[cfg(target_os = "linux")]
    if std::path::Path::new("/proc/driver/nvidia").exists() && std::env::var_os("__NV_DISABLE_EXPLICIT_SYNC").is_none() {
        // SAFETY: nothing else is running yet, so no thread reads the environment.
        unsafe { std::env::set_var("__NV_DISABLE_EXPLICIT_SYNC", "1") };
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| focus(app)))
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![notify, save_recovery_kit, save_text_file, update::update_check, update::update_install])
        .setup(|app| {
            // For testing updates from a terminal: install and exit, no window.
            #[cfg(debug_assertions)]
            if std::env::var_os("VOLERY_TEST_UPDATE_INSTALL").is_some() {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    match update::install(&handle).await {
                        Ok(()) => println!("installed"),
                        Err(e) => println!("refused: {e}"),
                    }
                    handle.exit(0);
                });
                return Ok(());
            }
            let nav = app.handle().clone();
            let popup = app.handle().clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Volery")
                .inner_size(1280.0, 840.0)
                .min_inner_size(420.0, 480.0)
                .zoom_hotkeys_enabled(true)
                // Files dropped on the window belong to the page, as in a browser.
                .disable_drag_drop_handler()
                .on_navigation(move |url| {
                    if is_app(url) {
                        return true;
                    }
                    open_outside(&nav, url);
                    false
                })
                .on_new_window(move |url, _| {
                    open_outside(&popup, &url);
                    NewWindowResponse::Deny
                })
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Volery couldn't start");
}
