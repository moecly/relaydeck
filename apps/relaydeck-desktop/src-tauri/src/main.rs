#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, Runtime, WindowEvent};

#[derive(Default)]
struct TrayState {
    available: AtomicBool,
    language: AtomicU8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Language {
    #[default]
    English,
    Chinese,
}

impl Language {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" | "english" => Some(Self::English),
            "zh" | "zh-cn" | "zh-hans" | "chinese" | "中文" => Some(Self::Chinese),
            _ => None,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Chinese => "zh-CN",
        }
    }

    fn text(self, english: &'static str, chinese: &'static str) -> &'static str {
        match self {
            Self::English => english,
            Self::Chinese => chinese,
        }
    }

    fn from_u8(value: u8) -> Self {
        if value == 1 {
            Self::Chinese
        } else {
            Self::English
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::English => 0,
            Self::Chinese => 1,
        }
    }
}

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
        .on_page_load(|webview, payload| {
            if webview.label() == "main" && payload.event() == PageLoadEvent::Finished {
                let app = webview.app_handle();
                let language = current_language(app);
                apply_language_to_webview(app, language, false);
            }
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window
                    .app_handle()
                    .state::<TrayState>()
                    .available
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
    let language = configured_language();
    app.state::<TrayState>()
        .language
        .store(language.as_u8(), Ordering::Relaxed);
    let menu = tray_menu(app, language)?;
    let mut builder = TrayIconBuilder::with_id("relaydeck")
        .menu(&menu)
        .tooltip("RelayDeck")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_window(app),
            "hide" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            "web" => open_webui(),
            "autostart" => match toggle_autostart() {
                Ok(_) => rebuild_tray_menu(app),
                Err(error) => eprintln!("relaydeck: failed to update autostart: {error}"),
            },
            "lang-en" => switch_language(app, Language::English),
            "lang-zh" => switch_language(app, Language::Chinese),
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
    app.state::<TrayState>()
        .available
        .store(true, Ordering::Relaxed);
    Ok(())
}

fn tray_menu<R: Runtime>(app: &AppHandle<R>, language: Language) -> tauri::Result<Menu<R>> {
    let show = MenuItem::with_id(
        app,
        "show",
        language.text("Show window", "显示窗口"),
        true,
        None::<&str>,
    )?;
    let hide = MenuItem::with_id(
        app,
        "hide",
        language.text("Hide window", "隐藏窗口"),
        true,
        None::<&str>,
    )?;
    let web = MenuItem::with_id(
        app,
        "web",
        language.text("Open WebUI", "打开 WebUI"),
        true,
        None::<&str>,
    )?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        language.text("Launch at login", "开机自启"),
        true,
        autostart_enabled(),
        None::<&str>,
    )?;
    let language_label = MenuItem::with_id(
        app,
        "language-label",
        language.text("Language", "语言"),
        false,
        None::<&str>,
    )?;
    let english = CheckMenuItem::with_id(
        app,
        "lang-en",
        "English",
        true,
        language == Language::English,
        None::<&str>,
    )?;
    let chinese = CheckMenuItem::with_id(
        app,
        "lang-zh",
        "中文",
        true,
        language == Language::Chinese,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        language.text("Quit", "退出"),
        true,
        None::<&str>,
    )?;
    let separator_one = PredefinedMenuItem::separator(app)?;
    let separator_two = PredefinedMenuItem::separator(app)?;
    let separator_three = PredefinedMenuItem::separator(app)?;
    Menu::with_items(
        app,
        &[
            &show,
            &hide,
            &web,
            &separator_one,
            &autostart,
            &separator_two,
            &language_label,
            &english,
            &chinese,
            &separator_three,
            &quit,
        ],
    )
}

fn current_language<R: Runtime>(app: &AppHandle<R>) -> Language {
    Language::from_u8(
        app.state::<TrayState>()
            .language
            .load(Ordering::Relaxed),
    )
}

fn rebuild_tray_menu<R: Runtime>(app: &AppHandle<R>) {
    let Some(tray) = app.tray_by_id("relaydeck") else {
        return;
    };
    let language = current_language(app);
    match tray_menu(app, language) {
        Ok(menu) => {
            if let Err(error) = tray.set_menu(Some(menu)) {
                eprintln!("relaydeck: failed to update tray menu: {error}");
            }
        }
        Err(error) => eprintln!("relaydeck: failed to build tray menu: {error}"),
    }
}

fn switch_language<R: Runtime>(app: &AppHandle<R>, language: Language) {
    app.state::<TrayState>()
        .language
        .store(language.as_u8(), Ordering::Relaxed);
    if let Err(error) = save_language(language) {
        eprintln!("relaydeck: failed to persist tray language: {error}");
    }
    rebuild_tray_menu(app);
    apply_language_to_webview(app, language, true);
}

fn apply_language_to_webview<R: Runtime>(
    app: &AppHandle<R>,
    language: Language,
    force: bool,
) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let code = language.code();
    let script = if force {
        format!(
            "try{{localStorage.setItem('relaydeck.lang','{code}');location.reload();}}catch(_){{}}"
        )
    } else {
        format!(
            "try{{if(!localStorage.getItem('relaydeck.lang')){{localStorage.setItem('relaydeck.lang','{code}');location.reload();}}}}catch(_){{}}"
        )
    };
    let _ = window.eval(script);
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
    Some(config_base()?.join("autostart/relaydeck.desktop"))
}

fn language_path() -> Option<PathBuf> {
    Some(config_base()?.join("relaydeck/desktop-language"))
}

fn config_base() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })
}

fn configured_language() -> Language {
    if let Some(language) = std::env::var("RELAYDECK_LANG")
        .ok()
        .as_deref()
        .and_then(Language::parse)
    {
        return language;
    }
    language_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|value| Language::parse(&value))
        .unwrap_or_default()
}

fn save_language(language: Language) -> std::io::Result<()> {
    let path = language_path()
        .ok_or_else(|| std::io::Error::other("neither XDG_CONFIG_HOME nor HOME is available"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, language.code())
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
