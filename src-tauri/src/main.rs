#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use tauri::Manager;
struct Backend {
    state: pqs_core::state::State,
}

#[tauri::command]
async fn api(
    backend: tauri::State<'_, Backend>,
    path: String,
    method: String,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // IPC stays inside the desktop process; no unauthenticated local management port.
    let method = method
        .parse::<reqwest::Method>()
        .map_err(|e| e.to_string())?;
    pqs_core::api::dispatch(
        backend.state.clone(),
        &path,
        &method,
        body.unwrap_or_else(|| serde_json::json!({})),
    )
    .await
    .map_err(|e| format!("{e:#}"))
}
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let state = pqs_core::state::Inner::open(pqs_core::state::default_root(), false)?;
            let scheduler = state.clone();
            tauri::async_runtime::spawn(async move {
                pqs_core::jobs::start_scheduler(scheduler);
            });
            app.manage(Backend { state });
            let show =
                tauri::menu::MenuItem::with_id(app, "show", "打开工作台", true, None::<&str>)?;
            let quit = tauri::menu::MenuItem::with_id(
                app,
                "quit",
                "退出 PHP Quick Start",
                true,
                None::<&str>,
            )?;
            let menu = tauri::menu::Menu::with_items(app, &[&show, &quit])?;
            let mut tray = tauri::tray::TrayIconBuilder::with_id("main-tray")
                .tooltip("PHP Quick Start")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            if let Some(window) = app.get_webview_window("main") {
                window.show()?;
                window.set_focus()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![api])
        .build(tauri::generate_context!())
        .expect("无法创建 PHP Quick Start")
        .run(|handle, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = &event {
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            if let tauri::RunEvent::Exit = event {
                let state = handle.state::<Backend>().state.clone();
                tauri::async_runtime::block_on(pqs_core::projects::stop_all(&state));
            }
        });
}
