use super::*;
use crate::scaffold::{self, Kind};
fn appearance(kind: Kind) -> (&'static str, Icon, u32, &'static str, &'static str) {
    match kind {
        Kind::Domain => (
            "Domain",
            Icon::Folder,
            ACCENT,
            "player_stats",
            "A core library for contracts and a plugin exporting systems.",
        ),
        Kind::Application => (
            "Application",
            Icon::Folder,
            MINT,
            "game_client",
            "App + Compose. The entry point calls the assembly library.",
        ),
        Kind::Foundation => (
            "Foundation",
            Icon::Code,
            MUTED,
            "shared_types",
            "Shared Rust library without a role tag or Sekaio dependency.",
        ),
        Kind::App => (
            "App",
            Icon::Graph,
            MINT,
            "game_client",
            "Executable with a blank entry point.",
        ),
        Kind::Compose => (
            "Compose",
            Icon::Layers,
            0xc3a6ed,
            "client_compose",
            "Assembly library with a public build_app() function.",
        ),
        Kind::Core => (
            "Core",
            Icon::Cube,
            ACCENT,
            "combat",
            "Standalone library with request and completion events.",
        ),
        Kind::Plugin => (
            "Plugin",
            Icon::Plugin,
            BLUE,
            "inventory",
            "Behavior library exporting a system for explicit registration.",
        ),
    }
}

pub(super) struct Wizard {
    kind: Kind,
    selected_parent: bool,
    name: Entity<search::Search>,
    parent: Entity<search::Search>,
    error: Option<String>,
    saving: bool,
}
impl Workbench {
    pub(super) fn new_scaffold(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.loading || self.wizard.is_some() || !self.can_reload(cx) {
            return;
        }
        let Some(w) = self.data.as_ref() else { return };
        let selected = match &self.browser.scope {
            Scope::Directory(dir) => dir.strip_prefix(&w.root).ok().and_then(|p| p.to_str()),
            _ => None,
        };
        let folder = selected.unwrap_or(kind.parent());
        let example = if cfg!(feature = "preview") && std::env::var_os("WARUDOO_PREVIEW").is_some()
        {
            appearance(kind).3
        } else {
            ""
        };
        let name = cx.new(|cx| search::Search::field(cx, "package-name", example));
        let parent = cx.new(|cx| search::Search::field(cx, "Parent folder", folder));
        for field in [&name, &parent] {
            cx.observe(field, |v, _, cx| {
                if let Some(dialog) = &mut v.wizard {
                    dialog.error = None;
                }
                cx.notify();
            })
            .detach();
        }
        self.wizard = Some(Wizard {
            kind,
            selected_parent: selected.is_some(),
            name,
            parent,
            error: None,
            saving: false,
        });
        cx.notify();
    }
    fn switch_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.wizard else {
            return;
        };
        if dialog.saving {
            return;
        }
        if !dialog.selected_parent && dialog.parent.read(cx).text() == dialog.kind.parent() {
            dialog
                .parent
                .update(cx, |p, cx| p.set_text(kind.parent(), cx));
        }
        dialog.kind = kind;
        dialog.error = None;
        cx.notify();
    }
    fn submit_scaffold(&mut self, cx: &mut Context<Self>) {
        let (Some(dialog), Some(w)) = (&mut self.wizard, &self.data) else {
            return;
        };
        if dialog.saving || self.loading {
            return;
        }
        let name = dialog.name.read(cx).text().to_owned();
        let parent = PathBuf::from(dialog.parent.read(cx).text());
        let root = w.root.clone();
        dialog.saving = true;
        let path = root.join(&parent).join(&name);
        let kind = dialog.kind;
        let job = cx.background_spawn(async move { scaffold::create(kind, &root, &parent, &name) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.wizard = None;
                        view.created = Some(path);
                        view.load(view.path.clone(), cx);
                    }
                    Err(e) => {
                        if let Some(dialog) = &mut view.wizard {
                            dialog.saving = false;
                            dialog.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn create_dialog(&self, dialog: &Wizard, cx: &Context<Self>) -> Div {
        let name = dialog.name.read(cx).text();
        let parent = dialog.parent.read(cx).text();
        let kind = dialog.kind;
        let (title, icon_kind, color, sample, description) = appearance(kind);
        let validation = kind.validate(name);
        let valid = validation.is_ok() && !parent.is_empty();
        let example = if valid { name } else { sample };
        let mut choices = col()
            .bg(rgb(BASE))
            .w(px(158.))
            .p_2()
            .gap_1()
            .flex_none()
            .child(label("TEMPLATES").mb_1().px_2());
        for template in Kind::ALL {
            let (text, glyph, tint, _, _) = appearance(template);
            choices = choices.child(
                row()
                    .id(template.key())
                    .debug_selector(|| format!("template-{}", template.key()))
                    .h(px(31.))
                    .px_2()
                    .gap_2()
                    .cursor_pointer()
                    .rounded(px(3.))
                    .when(template == kind, |s| s.bg(rgb(SELECT)))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(icon(glyph, tint))
                    .child(text)
                    .on_click(cx.listener(move |v, _, _, cx| v.switch_kind(template, cx))),
            );
        }
        let mut panel = col()
            .w(px(640.))
            .bg(rgb(PANEL))
            .rounded(px(5.))
            .shadow_lg()
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .child(heading(Icon::Folder, "Create workspace member"));
        let mut content = col()
            .flex_1()
            .min_w_0()
            .p_4()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(icon(icon_kind, color))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title)),
            )
            .child(description)
            .child(label("Workspace"))
            .child(
                div().truncate().child(
                    self.path
                        .parent()
                        .unwrap_or(&self.path)
                        .display()
                        .to_string(),
                ),
            );
        for (key, field) in [
            (
                match kind {
                    Kind::Domain => "Domain name",
                    Kind::Application => "Application",
                    _ => "Package name",
                },
                &dialog.name,
            ),
            ("Parent folder", &dialog.parent),
        ] {
            content = content.child(
                row()
                    .gap_2()
                    .child(div().w(px(96.)).child(key))
                    .child(div().h(px(23.)).flex_1().child(field.clone())),
            );
        }
        let mut preview = col().gap_1().p_3().bg(rgb(BASE)).child(
            row()
                .gap_2()
                .child(icon(Icon::Folder, ACCENT))
                .child(div().truncate().child(format!("{parent}/{example}/"))),
        );
        for (sub, package) in kind.packages(example) {
            let path = match kind {
                Kind::App => "src/main.rs",
                Kind::Domain | Kind::Application => sub,
                _ => "src/lib.rs",
            };
            let tint = match sub {
                "core" => ACCENT,
                "plugin" => BLUE,
                "app" => MINT,
                "compose" => role(Some(Role::Compose)).1,
                _ => color,
            };
            preview = preview.child(
                row()
                    .pl_4()
                    .gap_2()
                    .child(icon(Icon::Cube, tint))
                    .child(div().truncate().child(format!("{path}    ·    {package}"))),
            );
        }
        content = content
            .child(label(if matches!(kind, Kind::Domain | Kind::Application) {
                "Use snake_case and a workspace-relative folder."
            } else {
                "Use snake_case or kebab-case and a workspace-relative folder."
            }))
            .child(preview)
            .child("Updates workspace members in Cargo.toml.");
        if let Some(error) = dialog.error.clone().or_else(|| {
            if name.is_empty() {
                None
            } else {
                validation.err()
            }
        }) {
            content = content.child(
                div()
                    .id("creation-error")
                    .max_h(px(76.))
                    .overflow_y_scroll()
                    .text_color(rgb(BAD))
                    .child(error),
            );
        }
        let buttons = row()
            .justify_end()
            .gap_2()
            .when(!dialog.saving, |s| {
                s.child(
                    button("cancel-create", "Cancel", false)
                        .debug_selector(|| "cancel-create".into())
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.wizard = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                button(
                    "create-member",
                    if dialog.saving {
                        "Creating…"
                    } else {
                        "Create"
                    },
                    true,
                )
                .debug_selector(|| "create-member".into())
                .when(valid && !dialog.saving, |s| {
                    s.on_click(cx.listener(|v, _, _, cx| v.submit_scaffold(cx)))
                })
                .when(!valid || dialog.saving, |s| s.opacity(0.5).cursor_default()),
            );
        panel = panel.child(
            row()
                .items_stretch()
                .child(choices)
                .child(content.child(buttons)),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x08090bb0))
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[gpui::test]
    fn switch_template_and_reveal_new_app(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().canonicalize().unwrap().join("Cargo.toml");
        std::fs::write(
            &manifest,
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, name: &'static str| {
            let p = cx.debug_bounds(name).unwrap().center();
            cx.simulate_click(p, Modifiers::default());
        };
        click(cx, "project-create");
        click(cx, "project-scaffold");
        for template in [
            "template-application",
            "template-foundation",
            "template-compose",
            "template-plugin",
            "template-core",
            "template-app",
        ] {
            click(cx, template);
        }
        cx.read(|cx| {
            assert_eq!(
                view.read(cx)
                    .wizard
                    .as_ref()
                    .unwrap()
                    .parent
                    .read(cx)
                    .text(),
                "apps"
            )
        });
        click(cx, "package-name");
        cx.simulate_input("game-client");
        cx.run_until_parked();
        click(cx, "create-member");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.wizard.is_none());
            assert_eq!(v.browser.scope, Scope::Member(0));
            let m = &v.data.as_ref().unwrap().members[0];
            assert_eq!(m.role, Some(Role::App));
            assert_eq!(m.name, "game-client");
            assert!(m.manifest.ends_with("apps/game-client/Cargo.toml"));
        });
        let binary = dir.path().join("apps/game-client/src/bin/server.rs");
        click(cx, "project-create");
        click(cx, "add-Entry");
        click(cx, "snake_case name");
        cx.simulate_input("server");
        cx.run_until_parked();
        click(cx, "review-label");
        cx.run_until_parked();
        assert!(!binary.exists());
        click(cx, "create-label");
        cx.run_until_parked();
        assert!(
            binary.is_file(),
            "{:?}",
            cx.read(|cx| view.read(cx).error.clone())
        );
    }
    #[gpui::test]
    fn domain_to_event_graph(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest,"[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n[workspace.metadata.sekaio]\narchitecture='strict'\n").unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, name: &'static str| {
            let p = cx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .center();
            cx.simulate_click(p, Modifiers::default());
        };
        click(cx, "project-create");
        click(cx, "project-scaffold");
        click(cx, "package-name");
        cx.simulate_input("player_stats");
        cx.run_until_parked();
        click(cx, "create-member");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.wizard.is_none());
            let w = v.data.as_ref().unwrap();
            assert_eq!(w.members.len(), 2);
            assert!(w.diagnostics.is_empty());
            assert!(
                matches!(&v.browser.scope,Scope::Directory(p) if p.ends_with("crates/player_stats"))
            );
            assert_eq!(w.definitions[2].kind, "System");
        });
        let from = cx.debug_bounds("definition-2").unwrap().center();
        let to = cx.debug_bounds("graph-canvas").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.read(|cx| {
            let v = view.read(cx);
            let f = v.flow.as_ref().expect("dropped system");
            assert_eq!(f.nodes.len(), 3);
            assert!(f.nodes.iter().all(|n| n.id.is_some()));
            assert_eq!(f.edges.len(), 2);
        });
        click(cx, "node-0");
        cx.read(|cx| assert!(matches!(view.read(cx).selection, Selection::Definition(0))));
        click(cx, "architecture");
        cx.read(|cx| assert!(view.read(cx).flow.is_none()));
    }
}
