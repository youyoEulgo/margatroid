#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod ime;
#[cfg_attr(feature = "warudoo", allow(dead_code))]
#[path = "../../layout.rs"]
mod layout;
mod links;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod package_save;
mod server;
#[cfg(feature = "warudoo")]
mod warudoo;

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use server::Server;
use std::{net::SocketAddr, sync::Mutex};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder,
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

fn allow_navigation(url: &tauri::Url, local: &tauri::Url) -> bool {
    // WKWebView and WebKitGTK report iframe srcdoc loads as navigations too. The Driver
    // document is inline, so its URL does not carry the workbench origin.
    (cfg!(any(target_os = "linux", target_os = "macos")) && url.as_str() == "about:srcdoc")
        || url.origin() == local.origin()
}

fn setup(
    app: &mut tauri::App,
    #[cfg(feature = "warudoo")] profile: warudoo::Profile,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let launcher = std::env::current_exe()?;
    #[cfg(not(feature = "warudoo"))]
    let (roots, server, label) = {
        let roots = layout::Layout::resolve(&launcher, true)?;
        let executable = if let Some(install) = layout::Layout::install_dir(&launcher, true)? {
            install
                .join("bin")
                .join(format!("margatroid-server{}", std::env::consts::EXE_SUFFIX))
        } else {
            launcher.with_file_name(format!("margatroid{}", std::env::consts::EXE_SUFFIX))
        };
        let server = Server::start(&roots, &executable)?;
        let label = if layout::Layout::packaged(&launcher, true) {
            "Margatroid Nightly"
        } else {
            "Margatroid Nightly · 源码版"
        };
        (roots, server, label)
    };
    #[cfg(feature = "warudoo")]
    let (roots, server, label) = {
        warudoo::watch_parent(app.handle().clone())?;
        let executable =
            launcher.with_file_name(format!("margatroid{}", std::env::consts::EXE_SUFFIX));
        let server = Server::start(&profile.roots, &executable, profile.socket)?;
        (profile.roots, server, warudoo::TITLE)
    };
    let addr = server.addr;
    let logs = server.logs.clone();
    let owned = server.owned();
    let mode = if server.owned() {
        "桌面端托管"
    } else {
        "已连接独立服务"
    };
    let url: tauri::Url = format!("http://{addr}/").parse()?;
    // Only the local main page receives a picker. The request never navigates or
    // grants general filesystem IPC to the workbench or its Driver frames.
    let app_handle = app.handle().clone();
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| "Could not initialize folder picker")?;
    let picker = url.join(&format!(
        "/__desktop/pick/{:032x}",
        u128::from_le_bytes(nonce)
    ))?;
    getrandom::fill(&mut nonce).map_err(|_| "Could not initialize browser bridge")?;
    let browser = url.join(&format!(
        "/__desktop/browse/{:032x}",
        u128::from_le_bytes(nonce)
    ))?;
    let link_script = include_str!("links.js")
        .replace("__ORIGIN__", &url.origin().ascii_serialization())
        .replace("__BROWSER__", browser.as_str());
    let picker_script = format!(
        r#"
        if (window === window.top && location.origin === '{origin}' && location.pathname === '/') {{
          let pending;
          window.margatroidPickFolder = () => {{
            if (pending || !navigator.userActivation.isActive) return Promise.resolve(null);
            return new Promise(resolve => {{
              pending = resolve;
              window.open('{picker}', '_blank');
            }});
          }};
          window.margatroidFolderSelected = path => {{ pending?.(path); pending = null; }};
        }}
    "#,
        origin = url.origin().ascii_serialization()
    );
    #[cfg(target_os = "linux")]
    let picker_script = picker_script + include_str!("ime.js");
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.clone()));
    #[cfg(feature = "warudoo")]
    let window = window
        .visible(true)
        .incognito(true)
        .data_directory(roots.data.join("webview"));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let window = {
        let saves = package_save::Saves::default();
        let origin = url.clone();
        window.on_download(move |_, event| {
            saves
                .handle(event, &origin, |name| {
                    FileDialog::new()
                        .add_filter("Margatroid Agent", &["mga"])
                        .set_file_name(name)
                        .save_file()
                })
                .unwrap_or_else(|error| {
                    report(format!("无法保存 .mga 文件：{error}"));
                    false
                })
        })
    };
    let window = window
        .title(label)
        .inner_size(1280., 820.)
        .min_inner_size(760., 520.)
        .center()
        .disable_drag_drop_handler()
        .on_navigation(move |requested| allow_navigation(requested, &url))
        .initialization_script(picker_script)
        .initialization_script(link_script)
        .on_new_window(move |requested, _| {
            if requested == picker {
                let app = app_handle.clone();
                let expected = picker.origin();
                std::thread::spawn(move || {
                    let selected = FileDialog::new()
                        .set_title("选择本地项目目录")
                        .pick_folder();
                    if let Some(window) = app.get_webview_window("main") {
                        if window
                            .url()
                            .is_ok_and(|url| url.origin() == expected && url.path() == "/")
                        {
                            if let Ok(value) = serde_json::to_string(&selected) {
                                let _ = window
                                    .eval(format!("window.margatroidFolderSelected?.({value})"));
                            }
                        }
                    }
                });
            } else if let Some(target) = links::destination(&requested, &browser) {
                std::thread::spawn(move || {
                    if let Err(error) = links::open(&target) {
                        report(format!("无法打开默认浏览器：{error}"));
                    }
                });
            }
            NewWindowResponse::Deny
        })
        .build()?;
    #[cfg(target_os = "linux")]
    window.with_webview(|webview| ime::attach(webview.inner()))?;
    let open = MenuItem::with_id(app, "open", "打开工作台", true, None::<&str>)?;
    let add = MenuItem::with_id(app, "workspace", "新建本地工作区…", true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", "重新加载", true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "本机服务状态与日志", true, None::<&str>)?;
    let about = MenuItem::with_id(app, "about", "关于 Margatroid", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Margatroid", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &add, &reload, &status, &about, &quit])?;
    // AppKit uses the template alpha mask to contrast with the menu bar.
    #[cfg(target_os = "macos")]
    let tray = TrayIconBuilder::new().icon_templated(tauri::include_image!("icons/tray-macos.png"));
    #[cfg(not(target_os = "macos"))]
    let tray = TrayIconBuilder::new().icon(tauri::include_image!("icons/tray.png"));
    tray.tooltip(format!("{label} · {mode} · {addr}"))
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
            "status" => {
                let logs = logs.clone();
                let data = roots.data.clone();
                std::thread::spawn(move || {
                    let state = if server::online(addr) {
                        "已连接"
                    } else {
                        "无法连接，请检查服务是否仍在运行"
                    };
                    let detail = if owned {
                        format!(
                            "数据目录：{}\n\n最近的服务日志：\n{}",
                            data.display(),
                            logs.text()
                        )
                    } else {
                        "这是独立启动的服务，请在启动它的终端中查看日志。".into()
                    };
                    MessageDialog::new()
                        .set_title("本机服务状态")
                        .set_description(format!("{state} · {mode}\nhttp://{addr}/\n{detail}"))
                        .show();
                });
            }
            "about" => {
                MessageDialog::new()
                    .set_title("关于 Margatroid")
                    .set_description(format!("{label}\n{mode} · {addr}"))
                    .show();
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
    #[cfg(not(feature = "warudoo"))]
    {
        let main = window.clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if main.hide().is_ok() {
                    api.prevent_close();
                }
            }
        });
    }
    #[cfg(feature = "warudoo")]
    {
        let handle = app.handle().clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                handle.exit(0);
            }
        });
    }
    app.manage(Session(Mutex::new(Some(server))));
    Ok(())
}

fn main() {
    #[cfg(feature = "warudoo")]
    let profile = warudoo::Profile::take().unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(1);
    });
    let mut context = tauri::generate_context!();
    // The installed and source clients must not send each other focus or quit events.
    #[cfg(feature = "warudoo")]
    context.config_mut().identifier.push_str(".warudoo");
    #[cfg(not(feature = "warudoo"))]
    if !std::env::current_exe().is_ok_and(|path| layout::Layout::packaged(&path, true)) {
        context.config_mut().identifier.push_str(".dev");
    }
    let builder = tauri::Builder::default();
    #[cfg(not(feature = "warudoo"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
        if args.get(1).is_some_and(|arg| arg == "--quit") {
            app.exit(0);
        } else {
            show(app);
        }
    }));
    let builder = builder.setup(move |app| {
        if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--quit")) {
            app.handle().exit(0);
            return Ok(());
        }
        #[cfg(not(feature = "warudoo"))]
        if let Err(error) = setup(app) {
            report(error);
            app.handle().exit(1);
        }
        #[cfg(feature = "warudoo")]
        if let Err(error) = setup(app, profile) {
            if !warudoo::stopping() {
                eprintln!("{error}");
                app.handle().exit(1);
            }
        }
        Ok(())
    });
    let app = builder.build(context);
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

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[test]
fn webkit_allows_inline_driver_but_not_external_navigation() {
    let local = tauri::Url::parse("http://127.0.0.1:3939/").unwrap();
    let allowed = |url: &str| allow_navigation(&tauri::Url::parse(url).unwrap(), &local);
    assert!(allowed("http://127.0.0.1:3939/workbench"));
    assert!(allowed("about:srcdoc"));
    for other in [
        "about:blank",
        "about:srcdoc?other",
        "data:text/html,test",
        "file:///tmp/test",
        "https://example.org/",
        "http://127.0.0.1:3940/",
    ] {
        assert!(!allowed(other), "unexpected navigation: {other}");
    }
}
