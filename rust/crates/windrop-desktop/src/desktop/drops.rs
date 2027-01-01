use super::*;
use windrop_win_shell::{
    contract::{DropHitTarget, ShellEvent, WebViewWindowKind as Kind},
    ole_drop::attach_webview_drop_target,
};
pub(super) fn attach(window: &WebviewWindow) -> Result<(), String> {
    let kind = match window.label() {
        "main" => Kind::Main,
        "finder" => Kind::Finder,
        "send" => Kind::Send,
        "settings" => Kind::Settings,
        _ => return Ok(()),
    };
    let hwnd = window.hwnd().map_err(err)?.0 as isize;
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    window
        .run_on_main_thread(move || {
            attach_webview_drop_target(hwnd, kind, tx);
        })
        .map_err(err)?;
    tauri::async_runtime::spawn(async move {
        while let Some(event) = rx.recv().await {
            let (x, y, items) = match event {
                ShellEvent::WebViewDropQuery {
                    x_client,
                    y_client,
                    reply,
                    ..
                } => {
                    // OLE calls on the STA; do not block its pump on a WebView callback.
                    let _ = reply.send(DropHitTarget {
                        accepted: true,
                        device_id: None,
                    });
                    (x_client, y_client, None)
                }
                ShellEvent::WebViewDropped {
                    x_client,
                    y_client,
                    items,
                    ..
                } => (x_client, y_client, Some(items)),
                ShellEvent::WebViewDragLeft { .. } => {
                    let _ = app.emit_to(
                        label.as_str(),
                        "nd://drop-hover",
                        json!({"active":false,"x":0,"y":0}),
                    );
                    continue;
                }
                _ => continue,
            };
            let Some(w) = app.get_webview_window(&label) else {
                break;
            };
            let scale = w.scale_factor().unwrap_or(1.);
            let x = x as f64 / scale;
            let y = y as f64 / scale;
            if label == "main" {
                *app.state::<Desktop>().last_drag.lock().unwrap() = Some(std::time::Instant::now());
            }
            if let Some(items) = items {
                let _ = w.emit("nd://drop", json!({"x":x,"y":y,"items":items}));
                if label == "main" {
                    let _ = w.set_focus();
                }
            } else {
                let _ = w.emit("nd://drop-hover", json!({"active":true,"x":x,"y":y}));
            }
        }
    });
    Ok(())
}
