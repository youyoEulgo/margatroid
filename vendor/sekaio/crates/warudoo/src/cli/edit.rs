//! Declaration and manifest edits. The shared editors own validation and disk writes.
use crate::{
    definition,
    manifest::{self, Action},
    model::Workspace,
    object,
    source::Change,
};
use serde_json::Value;

pub(super) const HELP: &str =
    "Edits require --package PKG. Preview by default; pass --apply to write.
  new-component NAME | new-event NAME | new-resource NAME
      [--fields 'x: f32, y: f32'] or repeated --field 'x: f32' (public)
  new-system NAME [--macro 'always']
  new-async-task NAME [--macro 'emits(Ping)']
  new-schedule NAME [--once | --recurring] (default: recurring)
  edit-schedule NAME --once | --recurring
  new-module NAME | new-builder NAME [--empty | --standard | --copy NAME]
  edit-fields NAME --field 'pub x: f32' [--field 'y: f32' ...] | --clear
      Replace all fields of a named struct, including visibility.
  edit-macro NAME --macro 'on(Ping), emits(Pong)' (replace all arguments)
  add-dependency MEMBER [--as ALIAS]
  remove-dependency MEMBER
  set-package-field version|edition|description VALUE";

fn member(w: &Workspace, name: &str) -> Result<usize, String> {
    w.members
        .iter()
        .position(|m| m.name == name)
        .ok_or_else(|| format!("Unknown workspace package: {name}"))
}

fn fields(mut args: &[&str]) -> Result<Vec<String>, String> {
    let mut rows = Vec::new();
    while let ["--field", row, rest @ ..] = args {
        if row.trim().is_empty() {
            return Err("Expected a nonempty field".into());
        }
        rows.push((*row).to_owned());
        args = rest;
    }
    if !args.is_empty() || rows.is_empty() {
        return Err("Expected one or more --field 'name: Type' options".into());
    }
    Ok(rows)
}

fn plan(
    w: &Workspace,
    package: &str,
    cmd: &str,
    name: &str,
    args: &[&str],
) -> Result<Change, String> {
    let owner = member(w, package)?;
    match cmd {
        "new-component" | "new-event" | "new-resource" => {
            let kind = match cmd {
                "new-component" => "Component",
                "new-event" => "Event",
                _ => "Resource",
            };
            let options = match args {
                [] => String::new(),
                ["--fields", value] => (*value).to_owned(),
                _ => fields(args)?.join(", "),
            };
            definition::create(w, package, kind, name, &options)
        }
        "new-module" if args.is_empty() => definition::create(w, package, "Module", name, ""),
        "new-builder" => {
            let options = match args {
                [] | ["--empty"] => "Empty".into(),
                ["--standard"] => "Standard".into(),
                ["--copy", builder] => format!("Copy:{builder}"),
                _ => return Err(HELP.into()),
            };
            definition::create(w, package, "Compose", name, &options)
        }
        "edit-schedule" => {
            let id = super::query::symbol(w, name, Some(package))?;
            let once = match args {
                ["--once"] => true,
                ["--recurring"] => false,
                _ => return Err("Specify --once or --recurring".into()),
            };
            crate::assembly::plan_lifetime(&w.root, &w.definitions[id], once)
        }
        "new-schedule" => {
            let once = match args {
                [] | ["--recurring"] => false,
                ["--once"] => true,
                _ => return Err("Expected --once or --recurring".into()),
            };
            definition::plan(w, package, name, once)
        }
        "new-system" | "new-async-task" => {
            let (kind, default) = if cmd == "new-system" {
                ("System", "always")
            } else {
                ("AsyncTask", "")
            };
            let options = match args {
                [] => default,
                ["--macro" | "--contract", value] => *value,
                _ => return Err("Expected --macro 'arguments'".into()),
            };
            definition::create(w, package, kind, name, options)
        }
        "edit-fields" | "edit-macro" => {
            let mut ids = w.members[owner].definitions.iter().copied().filter(|&id| {
                let d = &w.definitions[id];
                d.name == name
                    && match cmd {
                        "edit-fields" => {
                            matches!(d.kind.as_str(), "Component" | "Resource" | "Event")
                        }
                        _ => matches!(d.kind.as_str(), "System" | "AsyncTask"),
                    }
            });
            let id = ids
                .next()
                .ok_or_else(|| format!("No matching declaration for {cmd}: {package}::{name}"))?;
            if ids.next().is_some() {
                return Err(format!("Ambiguous declaration: {package}::{name}"));
            }
            let rows = match (cmd, args) {
                ("edit-fields", ["--clear"]) => Vec::new(),
                ("edit-fields", _) => fields(args)?,
                (_, ["--macro" | "--contract", value]) => vec![(*value).to_owned()],
                _ => return Err("Expected --macro 'arguments'".into()),
            };
            Ok(object::open(w, id)?.review(w, id, &rows)?.change)
        }
        "add-dependency" | "remove-dependency" | "set-package-field" => {
            let (action, input) = match (cmd, name, args) {
                ("add-dependency", _, []) => (Action::Add(member(w, name)?), name),
                ("add-dependency", _, ["--as", alias]) => (Action::Add(member(w, name)?), *alias),
                ("remove-dependency", _, []) => (Action::Remove(member(w, name)?), ""),
                ("set-package-field", "version", [v]) => (Action::Field("version"), *v),
                ("set-package-field", "edition", [v]) => (Action::Field("edition"), *v),
                ("set-package-field", "description", [v]) => (Action::Field("description"), *v),
                _ => return Err(format!("Invalid arguments for {cmd}\n{HELP}")),
            };
            let (snapshot, _) = manifest::read(w, owner)?;
            manifest::plan(w, owner, action, input, &snapshot)
        }
        _ => Err(format!("Unknown edit command: {cmd}")),
    }
}

pub(super) fn run(
    w: &Workspace,
    args: &[String],
    package: Option<&str>,
    apply: bool,
) -> Result<Value, String> {
    let package = package.ok_or("Expected --package PKG")?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let [cmd, name, rest @ ..] = args.as_slice() else {
        return Err(HELP.into());
    };
    let change = plan(w, package, cmd, name, rest)?;
    if *cmd == "new-builder" {
        return super::compose::finish(crate::draft::Plan::new_builder(w, package, change)?, apply);
    }
    if apply {
        change.commit()?;
    }
    Ok(super::change(
        &change.path,
        &change.before,
        &change.after,
        apply,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace() -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['data','logic','sekaio']\nresolver='3'\n",
        )
        .unwrap();
        for (name, role) in [("data", "core"), ("logic", "plugin"), ("sekaio", "core")] {
            let dir = root.join(name);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(dir.join("src/lib.rs"), "// keep\n").unwrap();
            let deps = if name == "sekaio" {
                ""
            } else {
                "[dependencies]\nsekaio={path='../sekaio'}\n"
            };
            fs::write(dir.join("Cargo.toml"), format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='{role}'\n{deps}")).unwrap();
        }
        (tmp, Workspace::load(&root).unwrap())
    }

    fn args<const N: usize>(items: [&str; N]) -> [String; N] {
        items.map(str::to_owned)
    }

    #[test]
    fn preview_then_apply_and_edit() {
        let (_tmp, w) = workspace();
        let path = w.root.join("data/src/lib.rs");
        let create = args(["new-component", "Point", "--fields", "x: f32, y: f32"]);
        assert!(run(&w, &create, None, true).is_err());
        assert!(run(&w, &create, Some("logic"), true).is_err());
        run(&w, &create, Some("data"), false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "// keep\n");
        run(&w, &create, Some("data"), true).unwrap();
        assert!(run(&w, &create, Some("data"), true).is_err());
        run(&w, &args(["new-system", "tick"]), Some("logic"), true).unwrap();
        let w = Workspace::load(&w.root).unwrap();
        assert!(run(&w, &args(["edit-fields", "Point"]), Some("data"), true).is_err());
        run(
            &w,
            &args(["edit-fields", "Point", "--field", "pub xy: (f32, f32)"]),
            Some("data"),
            true,
        )
        .unwrap();
        let src = fs::read_to_string(path).unwrap();
        assert!(
            src.starts_with("// keep\n")
                && src.contains("pub xy: (f32, f32)")
                && !src.contains("pub x:")
        );
        run(
            &w,
            &args(["edit-macro", "tick", "--macro", "on(Ping)"]),
            Some("logic"),
            true,
        )
        .unwrap();
        assert!(
            fs::read_to_string(w.root.join("logic/src/lib.rs"))
                .unwrap()
                .contains("system(on(Ping))")
        );
    }

    #[test]
    fn defaults_and_manifest_guards() {
        let (_tmp, w) = workspace();
        for (pkg, cmd, name, expected) in [
            ("data", "new-event", "Ping", "::Event"),
            ("data", "new-resource", "Store", "::Resource"),
            ("data", "new-schedule", "Phase", "recurring"),
            ("logic", "new-async-task", "job", "async fn job"),
        ] {
            assert!(
                plan(&w, pkg, cmd, name, &[])
                    .unwrap()
                    .after
                    .contains(expected)
            );
        }
        assert!(
            plan(
                &w,
                "data",
                "new-schedule",
                "Phase",
                &["--once", "--recurring"]
            )
            .is_err()
        );
        assert!(plan(&w, "data", "add-dependency", "logic", &[]).is_err());
        let add = args(["add-dependency", "data", "--as", "model"]);
        run(&w, &add, Some("logic"), true).unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let remove = plan(&w, "logic", "remove-dependency", "data", &[]).unwrap();
        assert!(remove.before.contains("model") && !remove.after.contains("model"));
    }
}
