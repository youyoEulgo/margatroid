//! Build the actual entry point. Never reuse the temporary Play host.
use super::*;
use crate::launch::release;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Dialog {
    workspace: Arc<Workspace>,
    target: (usize, usize),
    phase: Phase,
}
enum Phase {
    Review(String),
    Choosing,
    Building(Arc<AtomicBool>),
    Done(Result<PathBuf, String>),
}
impl Drop for Dialog {
    fn drop(&mut self) {
        if let Phase::Building(cancel) = &self.phase {
            cancel.store(true, Ordering::Release);
        }
    }
}
impl Workbench {
    pub(in crate::ui) fn cancel_release(&mut self) {
        self.runtime.release = None;
    }
    pub(in crate::ui) fn review_release(&mut self, cx: &mut Context<Self>) {
        self.runtime.picker = false;
        cx.notify();
        if self.loading || self.runtime.active() || !self.can_reload(cx) {
            return;
        }
        let (Some(workspace), Some(PlayTarget::Entry(i, t))) = (&self.data, self.runtime.target)
        else {
            return;
        };
        let phase = match release::describe(workspace, i, t) {
            Ok(text) => Phase::Review(text),
            Err(e) => Phase::Done(Err(e)),
        };
        self.runtime.release = Some(Dialog {
            workspace: workspace.clone(),
            target: (i, t),
            phase,
        });
    }
    fn choose_export(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.runtime.release.as_mut() else {
            return;
        };
        if !matches!(dialog.phase, Phase::Review(_)) {
            return;
        }
        let (i, t) = dialog.target;
        let name = target_name(&dialog.workspace, i, t);
        let request = cx.prompt_for_new_path(&dialog.workspace.root, Some(&name));
        dialog.phase = Phase::Choosing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let choice = request.await;
            let _ = this.update(cx, |view, cx| {
                let Some(dialog) = view.runtime.release.as_mut() else {
                    return;
                };
                if !matches!(dialog.phase, Phase::Choosing) {
                    return;
                }
                match choice {
                    Ok(Ok(Some(path))) => view.build_release(Some(path), cx),
                    Ok(Ok(None)) => view.review_release(cx),
                    _ => {
                        dialog.phase = Phase::Done(Err("Could not open the export dialog".into()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    fn build_release(&mut self, destination: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(dialog) = self.runtime.release.as_mut() else {
            return;
        };
        if !matches!(dialog.phase, Phase::Review(_) | Phase::Choosing) {
            return;
        }
        let (i, t) = dialog.target;
        let w = dialog.workspace.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        dialog.phase = Phase::Building(cancel.clone());
        let active = cancel.clone();
        let job = cx.background_spawn(async move {
            release::build(&w, i, t, destination.as_deref(), &cancel)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                if let Some(dialog) = &mut view.runtime.release
                    && matches!(&dialog.phase,Phase::Building(flag) if Arc::ptr_eq(flag,&active))
                {
                    dialog.phase = Phase::Done(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn release_panel(&self, d: &Dialog, cx: &Context<Self>) -> Div {
        let (i, t) = d.target;
        let name = target_name(&d.workspace, i, t);
        let mut content = col()
            .id("release-content")
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_2()
            .child(
                div()
                    .text_size(px(15.))
                    .child(format!("{}  /  {name}", d.workspace.members[i].name)),
            )
            .child(label(d.workspace.root.display().to_string()));
        let mut actions = row().p_3().flex_none().gap_2().bg(rgb(HEADER));
        if matches!(d.phase, Phase::Review(_) | Phase::Done(_)) {
            actions = actions.child(
                button("close-release", "Close", false)
                    .debug_selector(|| "close-release".into())
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.cancel_release();
                        cx.notify();
                    })),
            );
        }
        actions = actions.child(div().flex_1());
        match &d.phase {
            Phase::Review(mode) => {
                let output = "Build saves a verified copy in target/warudoo-release/verified. Export writes a new file at a location you choose.";
                let trust = "Only build trusted projects. Cargo may run build scripts and procedural macros.";
                content = content
                    .child(div().bg(rgb(BASE)).p_2().child(mode.clone()))
                    .child(output)
                    .child(label(trust).text_color(rgb(ACCENT)));
                actions = actions
                    .child(
                        button("build-release", "Build", false)
                            .debug_selector(|| "build-release".into())
                            .on_click(cx.listener(|v, _, _, cx| v.build_release(None, cx))),
                    )
                    .child(
                        button("export-release", "Build & Export…", true)
                            .debug_selector(|| "export-release".into())
                            .on_click(cx.listener(|v, _, _, cx| v.choose_export(cx))),
                    );
            }
            Phase::Choosing => content = content.child("Choose a new destination file…"),
            Phase::Building(flag) => {
                content = content.child("Building and checking the native release binary…");
                let flag = flag.clone();
                actions = actions.child(if flag.load(Ordering::Acquire) {
                    label("Cancelling…").into_any_element()
                } else {
                    button("cancel-release", "Cancel build", false)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            flag.store(true, Ordering::Release);
                            cx.notify();
                        }))
                        .into_any_element()
                });
            }
            Phase::Done(Err(e)) => {
                content = content.child(div().text_color(rgb(BAD)).child(e.clone()))
            }
            Phase::Done(Ok(path)) => {
                content = content
                    .child(label("Release executable ready").text_color(rgb(MINT)))
                    .child(path.display().to_string());
                let path = path.clone();
                actions = actions.child(
                    button("reveal-release", "Show in folder", true)
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                );
            }
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x08090bad))
            .flex()
            .items_center()
            .justify_center()
            .child(
                col()
                    .w(px(510.))
                    .max_h(px(440.))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .bg(rgb(PANEL))
                    .shadow_lg()
                    .child(
                        strip()
                            .px_3()
                            .gap_2()
                            .child(icon(Icon::Cube, MINT))
                            .child("Build Release"),
                    )
                    .child(content)
                    .child(actions),
            )
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[gpui::test]
    fn release_review_does_not_build_or_start_an_app(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(
            &manifest,
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        crate::scaffold::create(
            crate::scaffold::Kind::Application,
            dir.path(),
            std::path::Path::new("apps"),
            "sample",
        )
        .unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        for selector in ["runtime-target", "review-release", "close-release"] {
            let p = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"))
                .center();
            if selector == "close-release" {
                assert!(cx.debug_bounds("export-release").is_some());
                assert!(cx.debug_bounds("build-release").is_some());
            }
            cx.simulate_click(p, Modifiers::default());
        }
        cx.read(|cx| {
            let r = &view.read(cx).runtime;
            assert!(r.release.is_none() && !r.active());
        });
        assert!(!dir.path().join("target").exists());
    }
}
