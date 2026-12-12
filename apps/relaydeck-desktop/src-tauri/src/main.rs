#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};

#[derive(Default)]
struct TrayState(AtomicBool);

fn main() {
    configure_linux_webview();
    tauri::Builder::default()
        .manage(TrayState::default())
        .setup(|app| {
            let handle = app.handle().clone();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                setup_tray(&handle)
            }));
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("relaydeck: tray unavailable: {error}"),
                Err(_) => eprintln!("relaydeck: tray backend is unavailable on this desktop"),
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window
                    .app_handle()
                    .state::<TrayState>()
                    .0
                    .load(Ordering::Relaxed)
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("failed to run RelayDeck desktop shell");
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "显示窗口", true, None::<&str>)?;
    let hide = MenuItem::with_id(app, "hide", "隐藏窗口", true, None::<&str>)?;
    let web = MenuItem::with_id(app, "web", "打开 WebUI", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "开机自启",
        true,
        autostart_enabled(),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let separator_one = PredefinedMenuItem::separator(app)?;
    let separator_two = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &hide,
            &web,
            &separator_one,
            &autostart,
            &separator_two,
            &quit,
        ],
    )?;
    let autostart_item = autostart.clone();
    let mut builder = TrayIconBuilder::with_id("relaydeck")
        .menu(&menu)
        .tooltip("RelayDeck")
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => show_window(app),
            "hide" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            "web" => open_webui(),
            "autostart" => match toggle_autostart() {
                Ok(enabled) => {
                    let _ = autostart_item.set_checked(enabled);
                }
                Err(error) => eprintln!("relaydeck: failed to update autostart: {error}"),
            },
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let tray = builder.build(app)?;
    if !app.manage(tray) {
        eprintln!("relaydeck: tray handle was already managed");
    }
    app.state::<TrayState>().0.store(true, Ordering::Relaxed);
    Ok(())
}

fn toggle_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else {
        show_window(app);
    }
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn open_webui() {
    let url =
        std::env::var("RELAYDECK_WEB_URL").unwrap_or_else(|_| "http://127.0.0.1:6170".into());
    if let Err(error) = std::process::Command::new("xdg-open").arg(url).spawn() {
        eprintln!("relaydeck: failed to open WebUI: {error}");
    }
}

fn autostart_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("autostart/relaydeck.desktop"))
}

fn autostart_enabled() -> bool {
    autostart_path().is_some_and(|path| path.is_file())
}

fn toggle_autostart() -> std::io::Result<bool> {
    let path = autostart_path().ok_or_else(|| {
        std::io::Error::other("neither XDG_CONFIG_HOME nor HOME is available")
    })?;
    if path.is_file() {
        fs::remove_file(path)?;
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let executable = std::env::current_exe()?;
    let executable = desktop_exec_escape(&executable.display().to_string());
    fs::write(
        path,
        format!(
            "[Desktop Entry]\nType=Application\nName=RelayDeck\nComment=RelayDeck desktop shell\nExec={executable}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        ),
    )?;
    Ok(true)
}

fn desktop_exec_escape(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

#[cfg(target_os = "linux")]
fn configure_linux_webview() {
    use std::env;

    let is_wayland = env::var_os("WAYLAND_DISPLAY").is_some()
        || env::var("XDG_SESSION_TYPE").is_ok_and(|value| value.eq_ignore_ascii_case("wayland"));
    if !is_wayland {
        return;
    }

    if env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        unsafe {
            env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
    if env::var_os("GDK_BACKEND").is_none() && env::var_os("DISPLAY").is_some() {
        unsafe {
            env::set_var("GDK_BACKEND", "x11");
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_webview() {}
