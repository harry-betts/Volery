//! The Volery iPhone and iPad app. The UI is the web app from `ui/`, bundled
//! into the app; it connects to the Volery server over the same encrypted
//! WebSocket as a browser. This side tells the UI it's on iOS (the phone
//! layout is in the UI, see ui/src/lib/ios.ts) and sends links to Safari.

use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

/// Links that may be handed to the system.
fn open_outside(app: &AppHandle, url: &tauri::Url) {
    if matches!(url.scheme(), "https" | "http" | "mailto") {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}

#[tauri::command]
fn open_link(app: AppHandle, url: String) {
    if let Ok(url) = tauri::Url::parse(&url) {
        open_outside(&app, &url);
    }
}

fn is_app(url: &tauri::Url) -> bool {
    matches!((url.scheme(), url.host_str()), ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost")))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .invoke_handler(tauri::generate_handler![open_link])
        .setup(|app| {
            let nav = app.handle().clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .initialization_script("window.__VOLERY_IOS__ = true;")
                .on_navigation(move |url| {
                    if is_app(url) {
                        return true;
                    }
                    open_outside(&nav, url);
                    false
                })
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Volery couldn't start");
}
