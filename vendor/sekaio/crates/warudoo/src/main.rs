use warudoo_core::*;
mod cli;
#[cfg(feature = "gui")]
mod ui;
#[cfg(feature = "gui")]
use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
#[cfg(feature = "gui")]
use std::path::PathBuf;

fn main() -> std::process::ExitCode {
    cli::main()
}

#[cfg(feature = "gui")]
fn gui(path: PathBuf) {
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1260.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(920.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Warudoo".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| ui::Workbench::new(path, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
