//! Edit one launch profile at a time. Saving never runs the profile.
use super::*;
use crate::launch::{Profile, ProfileStore};
use search::Search;
use std::collections::BTreeMap;

type Field = Entity<Search>;
fn field(hint: &'static str, value: &str, cx: &mut Context<Workbench>) -> Field {
    cx.new(|cx| Search::field(cx, hint, value))
}
fn text(f: &Field, cx: &App) -> String {
    f.read(cx).text().to_owned()
}
fn list(values: &[String]) -> String {
    if values.is_empty() {
        String::new()
    } else {
        serde_json::to_string(values).unwrap()
    }
}
fn parse_list(f: &Field, name: &str, cx: &App) -> Result<Vec<String>, String> {
    let value = f.read(cx).text().trim();
    if value.is_empty() {
        return Ok(vec![]);
    }
    serde_json::from_str(value)
        .map_err(|_| format!("{name}: enter a JSON string array, e.g. [\"--port\", \"8080\"]."))
}
struct Form {
    index: Option<usize>,
    id: Field,
    name: Field,
    entry: Field,
    prepare: Field,
    args: Field,
    env: Vec<(Field, Field)>,
    default: bool,
}
impl Form {
    fn new(index: Option<usize>, p: &Profile, cx: &mut Context<Workbench>) -> Self {
        Self {
            index,
            id: field("profile-id", &p.id, cx),
            name: field("Display name", &p.name, cx),
            entry: field("Workspace-relative executable", &p.entry, cx),
            prepare: field("Optional command array", &list(&p.prepare), cx),
            args: field("Optional argument array", &list(&p.args), cx),
            env: p
                .env
                .iter()
                .map(|(k, v)| (field("Key", k, cx), field("Value", v, cx)))
                .collect(),
            default: index == Some(0),
        }
    }
    fn profile(&self, cx: &App) -> Result<Profile, String> {
        let mut env = BTreeMap::new();
        for (k, v) in &self.env {
            let key = text(k, cx);
            if key.is_empty() {
                return Err("Enter an environment key or remove the empty row.".into());
            }
            if env.insert(key.clone(), text(v, cx)).is_some() {
                return Err(format!("Duplicate environment key: {key}"));
            }
        }
        let id = text(&self.id, cx);
        if id.is_empty() {
            return Err("Enter a profile ID.".into());
        }
        let name = text(&self.name, cx);
        if text(&self.entry, cx).is_empty() {
            return Err("Enter a workspace-relative executable path.".into());
        }
        Ok(Profile {
            name: if name.is_empty() { id.clone() } else { name },
            id,
            entry: text(&self.entry, cx),
            prepare: parse_list(&self.prepare, "Prepare", cx)?,
            args: parse_list(&self.args, "Arguments", cx)?,
            env,
        })
    }
}
#[derive(Clone, Copy)]
enum Action {
    Select(Option<usize>),
    Duplicate,
    Default,
    Add,
    Remove(usize),
    Delete,
    Back,
    Cancel,
    Apply(bool),
    ConfirmDelete,
    Browse,
}
pub(super) struct Dialog {
    store: ProfileStore,
    form: Form,
    confirm: bool,
    error: Option<String>,
}
impl Runtime {
    pub(in crate::ui) fn select_saved_profile(&mut self, w: &Workspace, id: &str, review: bool) {
        if let Some(n) = w.profiles.iter().position(|p| p.id == id) {
            self.select_play_target(PlayTarget::Profile(n));
            if review {
                self.picker = true;
                self.confirmation = Some(Ok(w.profiles[n].describe()));
            }
        }
    }
}
impl Workbench {
    pub(in crate::ui) fn manage_profiles(&mut self, new: bool, cx: &mut Context<Self>) {
        self.runtime.picker = false;
        self.runtime.confirmation = None;
        cx.notify();
        if self.loading || self.runtime.active() || !self.can_reload(cx) {
            return;
        }
        let Some(w) = self.data.as_ref() else { return };
        let store = match ProfileStore::load(&w.root) {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(format!("Warudoo.toml: {e}"));
                return;
            }
        };
        let index = if new || store.profiles.is_empty() {
            None
        } else {
            Some(match self.runtime.target {
                Some(PlayTarget::Profile(n)) => store
                    .profiles
                    .iter()
                    .position(|p| p.id == w.profiles[n].id)
                    .unwrap_or(0),
                _ => 0,
            })
        };
        let form = Form::new(
            index,
            &index.map(|n| store.profiles[n].clone()).unwrap_or_default(),
            cx,
        );
        self.runtime.profiles = Some(Dialog {
            store,
            form,
            confirm: false,
            error: None,
        });
    }
    fn profile_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(d) = self.runtime.profiles.as_mut() else {
            return;
        };
        cx.notify();
        d.error = None;
        let profiles = &d.store.profiles;
        let f = &mut d.form;
        match action {
            Action::Cancel => self.runtime.profiles = None,
            Action::Back => d.confirm = false,
            Action::Delete => d.confirm = f.index.is_some(),
            Action::Default => f.default = !f.default,
            Action::Add => f.env.push((field("Key", "", cx), field("Value", "", cx))),
            Action::Remove(i) => {
                f.env.remove(i);
            }
            Action::Select(index) => {
                if f.index == index {
                    return;
                }
                let clean = match f.index {
                    Some(n) => f.profile(cx).as_ref() == Ok(&profiles[n]) && f.default == (n == 0),
                    None => {
                        [&f.id, &f.name, &f.entry, &f.prepare, &f.args]
                            .iter()
                            .all(|v| v.read(cx).text().is_empty())
                            && f.env.is_empty()
                            && !f.default
                    }
                };
                if !clean {
                    d.error =
                        Some("Apply or cancel your changes before switching profiles.".into());
                    return;
                }
                *f = Form::new(
                    index,
                    &index.map(|n| profiles[n].clone()).unwrap_or_default(),
                    cx,
                );
            }
            Action::Duplicate => {
                let Ok(mut p) = f.profile(cx) else {
                    d.error = Some("Complete the profile before duplicating it.".into());
                    return;
                };
                p.name.push_str(" Copy");
                p.id.push_str("_copy");
                while profiles.iter().any(|x| x.id == p.id) {
                    p.id.push_str("_copy")
                }
                *f = Form::new(None, &p, cx);
            }
            Action::Browse => {
                let entry = f.entry.clone();
                let root = self.data.as_ref().unwrap().root.clone();
                let request = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Choose executable".into()),
                });
                cx.spawn(async move |this, cx| {
                    let choice = request.await;
                    let _ = this.update(cx, |v, cx| {
                        let Some(d) = v
                            .runtime
                            .profiles
                            .as_mut()
                            .filter(|d| d.form.entry == entry)
                        else {
                            return;
                        };
                        match choice {
                            Ok(Ok(Some(paths))) => {
                                if let Some(path) = paths.first() {
                                    let root = root.canonicalize().unwrap_or(root);
                                    if let Some(rel) =
                                        path.strip_prefix(&root).ok().and_then(|p| p.to_str())
                                    {
                                        entry.update(cx, |s, cx| s.set_text(rel, cx));
                                    } else {
                                        d.error =
                                            Some("Choose a file inside the workspace.".into());
                                    }
                                }
                            }
                            Ok(Ok(None)) => (),
                            _ => d.error = Some("Cannot open file picker.".into()),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Action::Apply(_) | Action::ConfirmDelete => {
                let original = f.index.map(|i| profiles[i].id.as_str());
                let result = match action {
                    Action::Apply(review) if !d.confirm => f.profile(cx).and_then(|p| {
                        d.store
                            .save(original, &p, f.default && f.index != Some(0))
                            .map(|_| Some((p.id, review)))
                    }),
                    Action::ConfirmDelete if d.confirm => {
                        d.store.delete(original.unwrap()).map(|_| None)
                    }
                    _ => return,
                };
                match result {
                    Err(e) => d.error = Some(e),
                    Ok(after) => {
                        self.runtime.profiles = None;
                        self.load_workspace(self.path.clone(), after, cx);
                    }
                }
            }
        }
    }
}

fn control(
    id: &'static str,
    title: &'static str,
    action: Action,
    active: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    button(id, title, active)
        .debug_selector(move || id.into())
        .on_click(cx.listener(move |v, _, _, cx| v.profile_action(action, cx)))
}
fn editor(f: &Field) -> Div {
    div().min_w_0().flex_1().h(px(25.)).child(f.clone())
}
fn line(name: &'static str, f: &Field) -> Div {
    row()
        .flex_none()
        .gap_2()
        .child(label(name).w(px(86.)))
        .child(editor(f))
}
impl Workbench {
    pub(super) fn profile_panel(&self, d: &Dialog, cx: &Context<Self>) -> Div {
        let f = &d.form;
        let profiles = &d.store.profiles;
        let mut side = col().w(px(202.)).flex_none().bg(rgb(BASE)).p_2().gap_2();
        let mut list = col()
            .id("profile-list")
            .flex_1()
            .overflow_y_scroll()
            .gap_1();
        for (i, p) in profiles.iter().enumerate() {
            list = list.child(
                col()
                    .flex_none()
                    .id(("profile", i))
                    .debug_selector(move || format!("profile-{i}"))
                    .cursor_pointer()
                    .p_2()
                    .gap_1()
                    .rounded(px(3.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .when(f.index == Some(i), |s| s.bg(rgb(SELECT)))
                    .child(
                        row()
                            .gap_1()
                            .child(div().truncate().flex_1().child(p.name.clone()))
                            .when(i == 0, |s| s.child(label("Default").text_color(rgb(MINT)))),
                    )
                    .child(label(p.id.clone()).truncate())
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.profile_action(Action::Select(Some(i)), cx)
                    })),
            );
        }
        side = side.child(list).child(control(
            "profile-new",
            "+ New Profile",
            Action::Select(None),
            f.index.is_none(),
            cx,
        ));
        let mut form = col()
            .id("profile-form")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .p_4()
            .gap_2()
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .child(icon(Icon::Play, BLUE))
                    .child(if f.index.is_some() {
                        "Edit profile"
                    } else {
                        "New profile"
                    })
                    .child(div().flex_1())
                    .when(f.index.is_some(), |s| {
                        s.child(control(
                            "profile-copy",
                            "Duplicate",
                            Action::Duplicate,
                            false,
                            cx,
                        ))
                        .child(
                            control("profile-delete", "Delete…", Action::Delete, false, cx)
                                .text_color(rgb(BAD)),
                        )
                    }),
            )
            .child(line("ID", &f.id))
            .child(line("Name", &f.name))
            .child(line("Executable", &f.entry).child(control(
                "profile-browse",
                "Browse…",
                Action::Browse,
                false,
                cx,
            )))
            .child(line("Prepare", &f.prepare))
            .child(line("Arguments", &f.args))
            .child(
                label("Use JSON string arrays, e.g. [\"cargo\", \"build\"]. Leave blank for none.")
                    .flex_none(),
            )
            .child(
                row()
                    .flex_none()
                    .mt_2()
                    .child(label("ENVIRONMENT"))
                    .child(div().flex_1())
                    .child(control(
                        "profile-add",
                        "+ Add Variable",
                        Action::Add,
                        false,
                        cx,
                    )),
            );
        for (i, (key, value)) in f.env.iter().enumerate() {
            form = form.child(
                row()
                    .id(("env", i))
                    .gap_2()
                    .flex_none()
                    .child(div().w(px(166.)).h(px(25.)).child(key.clone()))
                    .child(editor(value))
                    .child(
                        button(("remove-env", i), "−", false)
                            .debug_selector(move || format!("remove-env-{i}"))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.profile_action(Action::Remove(i), cx)
                            })),
                    ),
            );
        }
        form = form
            .child(label("{workspace} expands in values. Do not store secrets here.").flex_none());
        let mut footer = row().flex_none().gap_2().px_3().h(px(44.)).bg(rgb(HEADER));
        let body = if d.confirm {
            let id = &profiles[f.index.unwrap()].id;
            footer = footer
                .child(div().flex_1())
                .child(control("profile-back", "Cancel", Action::Back, false, cx))
                .child(
                    control(
                        "profile-confirm",
                        "Delete Profile",
                        Action::ConfirmDelete,
                        false,
                        cx,
                    )
                    .bg(rgb(0x963f42)),
                );
            col().flex_1().p_4().gap_3().justify_center().child(icon(Icon::Alert,ACCENT)).child(format!("Delete launch profile ‘{id}’ from Warudoo.toml?"))
                .child(label("This removes the saved configuration and discards this draft. Executables and data are not deleted."))
        } else {
            footer = if f.index == Some(0) || profiles.is_empty() {
                footer.child(label("Default profile").text_color(rgb(MINT)))
            } else {
                footer.child(control(
                    "profile-default",
                    if f.default {
                        "✓ Make default"
                    } else {
                        "Make default"
                    },
                    Action::Default,
                    f.default,
                    cx,
                ))
            };
            footer = footer
                .child(div().flex_1())
                .child(control(
                    "profile-cancel",
                    "Cancel",
                    Action::Cancel,
                    false,
                    cx,
                ))
                .child(control(
                    "profile-apply",
                    "Apply",
                    Action::Apply(false),
                    true,
                    cx,
                ))
                .child(control(
                    "profile-review",
                    "Apply & Review Run…",
                    Action::Apply(true),
                    false,
                    cx,
                ));
            div().flex().flex_1().min_h_0().child(side).child(form)
        };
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
                    .w(px(820.))
                    .h(px(if d.confirm { 226. } else { 492. }))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(rgb(PANEL))
                    .shadow_lg()
                    .child(
                        heading(Icon::Sliders, "Launch Profiles")
                            .child(div().flex_1())
                            .child(label("Warudoo.toml")),
                    )
                    .child(body)
                    .when_some(d.error.clone(), |s, e| {
                        s.child(div().px_3().py_1().text_color(rgb(BAD)).child(e))
                    })
                    .child(footer),
            )
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[gpui::test]
    fn edit_duplicate_review_and_delete_without_running(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let manifest = root.join("Cargo.toml");
        std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, name: &'static str| {
            let p = cx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("Missing {name}"))
                .center();
            cx.simulate_click(p, Modifiers::default());
            cx.run_until_parked();
        };
        let input = |cx: &mut VisualTestContext, name: &'static str, value: &str| {
            click(cx, name);
            cx.simulate_input(value);
            cx.run_until_parked();
        };
        let saved = || ProfileStore::load(root).unwrap().profiles;
        click(cx, "runtime-target");
        click(cx, "new-profile");
        click(cx, "profile-apply");
        assert!(!root.join("Warudoo.toml").exists());
        input(cx, "profile-id", "demo");
        input(cx, "Workspace-relative executable", "bin/demo");
        input(cx, "Optional command array", r#"["touch", "ran"]"#);
        input(cx, "Optional argument array", r#"["two words"]"#);
        click(cx, "profile-add");
        input(cx, "Key", "MODE");
        input(cx, "Value", "test");
        click(cx, "profile-apply");
        let first = saved();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].args, ["two words"]);
        assert_eq!(first[0].env["MODE"], "test");
        click(cx, "runtime-target");
        click(cx, "manage-profiles");
        click(cx, "profile-copy");
        click(cx, "remove-env-0");
        click(cx, "profile-default");
        click(cx, "profile-review");
        assert!(cx.debug_bounds("confirm-play").is_some());
        assert!(!root.join("ran").exists());
        let both = saved();
        assert_eq!(both[0].id, "demo_copy");
        assert!(both[0].env.is_empty());
        assert_eq!(both[1], first[0]);
        click(cx, "close-target");
        click(cx, "runtime-target");
        click(cx, "manage-profiles");
        view.update(cx, |v, cx| {
            v.runtime
                .profiles
                .as_ref()
                .unwrap()
                .form
                .id
                .update(cx, |s, cx| s.set_text("renamed", cx))
        });
        click(cx, "profile-apply");
        assert_eq!(saved()[0].id, "renamed");
        click(cx, "runtime-target");
        click(cx, "manage-profiles");
        click(cx, "profile-delete");
        click(cx, "profile-back");
        assert_eq!(saved().len(), 2);
        click(cx, "profile-delete");
        click(cx, "profile-confirm");
        assert_eq!(saved(), first);
        click(cx, "runtime-target");
        click(cx, "manage-profiles");
        click(cx, "profile-delete");
        click(cx, "profile-confirm");
        assert!(saved().is_empty());
        assert!(!root.join("ran").exists());
        cx.read(|cx| assert!(view.read(cx).runtime.target.is_none()));
    }
}
