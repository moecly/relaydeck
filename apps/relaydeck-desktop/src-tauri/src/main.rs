#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    configure_linux_webview();
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("failed to run RelayDeck desktop shell");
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
