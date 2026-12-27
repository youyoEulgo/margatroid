#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../../layout.rs"]
mod layout;
mod server;

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use server::Server;
use std::{net::SocketAddr, sync::Mutex};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

struct Session(Mutex<Option<Server>>);

fn report(error: impl std::fmt::Display) {
    eprintln!("{error}");
    MessageDialog::new()
        .set_title("Margatroid")
        .set_description(error.to_string())
        .set_level(MessageLevel::Error)
        .show();
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

// This action is deliberately local, even when the WebUI is connected to a remote daemon.
fn pick_workspace(app: &AppHandle, addr: SocketAddr) {
    let Some(path) = FileDialog::new()
        .set_title("选择本地项目目录")
        .pick_folder()
    else {
        return;
    };
    if MessageDialog::new()
        .set_title("新建本地工作区")
        .set_description(format!(
            "将以下目录添加到本机服务 {addr}？\n\n{}",
            path.display()
        ))
        .set_buttons(MessageButtons::OkCancel)
        .show()
        != MessageDialogResult::Ok
    {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || match server::create_workspace(addr, &path) {
        Ok(()) => show(&app),
        Err(e) => report(e),
    });
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let launcher = std::env::current_exe()?;
    let roots = layout::Layout::resolve(&launcher, true)?;
    let executable = if layout::Layout::packaged(&launcher, true) {
        launcher.with_file_name("bin").join("margatroid-server.exe")
    } else {
        launcher.with_file_name(format!("margatroid{}", std::env::consts::EXE_SUFFIX))
    };
    let server = Server::start(&roots, &executable)?;
    let addr = server.addr;
    let mode = if server.owned() {
        "桌面端托管"
    } else {
        "已连接独立服务"
    };
    let url: tauri::Url = format!("http://{addr}/").parse()?;
    let origin = url.origin();
    // Use the daemon's workbench directly. No native IPC permissions for web content.
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("Margatroid")
        .inner_size(1280., 820.)
        .min_inner_size(760., 520.)
        .center()
        .disable_drag_drop_handler()
        .on_navigation(move |url| url.origin() == origin)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    let open = MenuItem::with_id(app, "open", "打开工作台", true, None::<&str>)?;
    let add = MenuItem::with_id(app, "workspace", "新建本地工作区…", true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", "重新加载", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Margatroid", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &add, &reload, &quit])?;
    TrayIconBuilder::new()
        .icon(
            app.default_window_icon()
                .ok_or("Missing desktop icon")?
                .clone(),
        )
        .tooltip(format!("Margatroid · {mode} · {addr}"))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "open" => show(app),
            "workspace" => pick_workspace(app, addr),
            "reload" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.reload();
                    show(app);
                }
            }
            "quit" => app.exit(0),
            _ => (),
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    let main = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            if main.hide().is_ok() {
                api.prevent_close();
            }
        }
    });
    app.manage(Session(Mutex::new(Some(server))));
    Ok(())
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.get(1).is_some_and(|arg| arg == "--quit") {
                app.exit(0);
            } else {
                show(app);
            }
        }))
        .setup(|app| {
            if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--quit")) {
                app.handle().exit(0);
            } else if let Err(error) = setup(app) {
                report(error);
                app.handle().exit(1);
            }
            Ok(())
        })
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(session) = app.try_state::<Session>() {
                    drop(session.0.lock().unwrap().take());
                }
            }
        }),
        Err(error) => {
            report(error);
            std::process::exit(1);
        }
    }
}
