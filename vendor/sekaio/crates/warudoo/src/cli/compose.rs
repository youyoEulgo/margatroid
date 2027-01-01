use crate::{
    assembly::{self, Assembly, Setup, Slot},
    entry::{self, Entry},
    model::Workspace,
    source::Change,
};
use serde_json::{Value, json};

pub(super) const HELP: &str = "\
  compose list | inspect NAME
  compose add-schedule NAME LABEL | remove-schedule NAME LABEL
  compose add-system NAME LABEL SYSTEM | remove-system NAME LABEL SYSTEM
  compose move-schedule NAME LABEL POSITION
  compose move-system NAME LABEL SYSTEM POSITION
  compose mount-schedule NAME SYMBOL | mount-system NAME LABEL SYMBOL
  compose add-resource NAME EXPR | set-resource NAME INDEX EXPR
  compose remove-resource NAME INDEX | move-resource NAME INDEX POSITION
  compose runtime NAME [--manual | --event | --fixed FPS] [--async | --no-async]
  entry list | inspect TARGET
  entry set TARGET NAME [--runtime | --tick]
  entry new TARGET --package APP
Use --package to select the Compose package or, for entry, the App package.
add- uses in-scope Rust paths. mount- resolves a declaration and plans dependencies.
Resource INDEX starts at 1. POSITION is a 1-based final position
or up/down. Entry NAME may be package::Name or the builder path from inspect.
Entry set defaults to tick. Edits are plans unless --apply is given.";

pub(super) fn run(
    w: &Workspace,
    args: &[String],
    package: Option<&str>,
    apply: bool,
) -> Result<Value, String> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["compose", rest @ ..] => compose(w, rest, package, apply),
        ["entry", rest @ ..] => entries(w, rest, package, apply),
        _ => Err(HELP.into()),
    }
}

fn unique<T>(mut items: impl Iterator<Item = T>, what: &str) -> Result<T, String> {
    let item = items.next().ok_or_else(|| format!("Not found: {what}"))?;
    if items.next().is_some() {
        return Err(format!(
            "Ambiguous {what}; qualify the name or select --package"
        ));
    }
    Ok(item)
}

pub(super) fn describe(a: &Assembly) -> Value {
    let schedules: Vec<_> = a
        .schedules
        .iter()
        .map(|s| json!({"label":s.label,"systems":s.systems}))
        .collect();
    json!({"name":a.name,"docs":a.docs,"package":a.package,"target":a.target,"file":a.file,"line":a.line,
        "error":a.error,"schedules":schedules,"resources":a.setup.resources,
        "runtime":{"driver":match a.setup.driver {None=>"manual", Some(0)=>"event", _=>"fixed"},
        "fixed":a.setup.driver.filter(|fps| *fps > 0),"executor":a.setup.executor}})
}

fn named(a: &Assembly, name: &str) -> bool {
    a.name == name || format!("{}::{}", a.package, a.name) == name
}

fn report(c: &Change, apply: bool) -> Value {
    super::change(&c.path, &c.before, &c.after, apply)
}

pub(super) fn finish(plan: crate::draft::Plan, apply: bool) -> Result<Value, String> {
    if apply {
        plan.apply()?;
    }
    let source = report(&plan.source, apply);
    Ok(match plan.manifest {
        Some(m) => json!({"changes":[source, report(&m, apply)], "applied":apply}),
        None => source,
    })
}

fn compose(
    w: &Workspace,
    args: &[&str],
    package: Option<&str>,
    apply: bool,
) -> Result<Value, String> {
    let items = w
        .assemblies
        .iter()
        .filter(|a| package.is_none_or(|p| p == a.package));
    if args == ["list"] {
        return Ok(Value::Array(items.map(describe).collect()));
    }
    let &[op, name, ref rest @ ..] = args else {
        return Err(HELP.into());
    };
    let a = unique(
        items.filter(|a| named(a, name)),
        &format!("composition {name}"),
    )?;
    if op == "inspect" && rest.is_empty() {
        return Ok(describe(a));
    }
    if let Some(error) = &a.error {
        return Err(error.clone());
    }
    if let ("mount-schedule", [symbol]) | ("mount-system", [_, symbol]) = (op, rest) {
        let id = super::query::symbol(w, symbol, None)?;
        let (kind, slot) = if op == "mount-system" {
            ("System", Some(schedule(&a.schedules, rest[0])?))
        } else {
            ("Schedule", None)
        };
        if w.definitions[id].kind != kind {
            return Err(format!("Expected a {kind}"));
        }
        let mut draft = crate::draft::Draft::new(a);
        draft.add(
            crate::bindings::resolve(w, &a.package, &a.file, id)?,
            id,
            slot,
        )?;
        let plan = draft.plan(w, a)?;
        if apply {
            plan.apply()?;
        }
        let mut changes = vec![report(&plan.source, apply)];
        if let Some(c) = plan.manifest {
            changes.push(report(&c, apply));
        }
        return Ok(json!({"changes":changes,"applied":apply}));
    }
    let mut draft = crate::draft::Draft::new(a);
    let slots = &mut draft.slots;
    let setup = &mut draft.setup;
    match (op, rest) {
        ("add-resource", [expr]) => {
            assembly::validate_resource(expr)?;
            setup.resources.push(expr.to_string());
        }
        ("remove-resource", [index]) | ("set-resource" | "move-resource", [index, _]) => {
            let i = index
                .parse::<usize>()
                .ok()
                .and_then(|v| v.checked_sub(1))
                .filter(|&i| i < setup.resources.len())
                .ok_or("Expected a 1-based resource index")?;
            match op {
                "remove-resource" => {
                    setup.resources.remove(i);
                }
                "set-resource" => {
                    assembly::validate_resource(rest[1])?;
                    setup.resources[i] = rest[1].to_owned();
                }
                _ => reorder(&mut setup.resources, i, rest[1])?,
            }
        }
        ("runtime", options) => runtime(setup, options)?,
        ("add-schedule", [label]) => slots.push(Slot {
            label: (*label).into(),
            systems: vec![],
        }),
        ("remove-schedule", [label]) => {
            let i = schedule(slots, label)?;
            if !slots[i].systems.is_empty() {
                return Err("Remove the systems before removing their schedule".into());
            }
            slots.remove(i);
        }
        ("move-schedule" | "reorder-schedule", [label, position]) => {
            let i = schedule(slots, label)?;
            reorder(slots, i, position)?;
        }
        ("add-system", [label, system]) => {
            let i = schedule(slots, label)?;
            slots[i].systems.push((*system).into());
        }
        ("remove-system", [label, system])
        | ("move-system" | "reorder-system", [label, system, _]) => {
            let i = schedule(slots, label)?;
            let systems = &mut slots[i].systems;
            let j = systems
                .iter()
                .position(|s| s == *system)
                .ok_or_else(|| format!("No system {system} in {label}"))?;
            if let [_, _, pos] = rest {
                reorder(systems, j, pos)?;
            } else {
                systems.remove(j);
            }
        }
        _ => return Err(HELP.into()),
    }
    let plan = draft.plan(w, a)?;
    if plan.source.before == plan.source.after && plan.manifest.is_none() {
        return Err("Composition already matches this selection".into());
    }
    finish(plan, apply)
}

fn schedule(slots: &[Slot], label: &str) -> Result<usize, String> {
    slots
        .iter()
        .position(|s| s.label == label)
        .ok_or_else(|| format!("No schedule {label}"))
}

fn reorder<T>(items: &mut Vec<T>, from: usize, position: &str) -> Result<(), String> {
    let to = match position {
        "up" => from.checked_sub(1),
        "down" => Some(from + 1),
        _ => position
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1)),
    }
    .filter(|&i| i < items.len())
    .ok_or_else(|| {
        format!(
            "Expected position 1..={} or up/down within bounds",
            items.len()
        )
    })?;
    let item = items.remove(from);
    items.insert(to, item);
    Ok(())
}

fn runtime(setup: &mut Setup, options: &[&str]) -> Result<(), String> {
    let mut driver = None;
    let mut executor = None;
    let mut args = options.iter().copied();
    while let Some(option) = args.next() {
        match option {
            "--manual" if driver.is_none() => driver = Some(None),
            "--event" | "--default" if driver.is_none() => driver = Some(Some(0)),
            "--fixed" if driver.is_none() => {
                let fps = args
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--fixed requires a positive integer FPS")?;
                driver = Some(Some(fps));
            }
            "--async" | "--no-async" if executor.is_none() => executor = Some(option == "--async"),
            _ => return Err(format!("Unknown or conflicting runtime option: {option}")),
        }
    }
    if options.is_empty() {
        return Err(HELP.into());
    }
    setup.driver = driver.unwrap_or(setup.driver);
    setup.executor = executor.unwrap_or(setup.executor);
    Ok(())
}

fn entries(
    w: &Workspace,
    args: &[&str],
    package: Option<&str>,
    apply: bool,
) -> Result<Value, String> {
    if let ["new" | "create", name] = args {
        let c = entry::new_binary(w, package.ok_or("entry new requires --package APP")?, name)?;
        if apply {
            entry::create_binary(&c)?;
        }
        return Ok(report(&c, apply));
    }
    let targets = w.entries.iter().filter_map(|&(i, t)| {
        let owner = &w.members[i].name;
        if package.is_some_and(|p| p != owner) {
            return None;
        }
        let (_, target) = entry::targets(w, i).find(|&(n, _)| n == t)?;
        Some((i, t, owner, target))
    });
    if args == ["list"] {
        return Ok(Value::Array(targets.map(|(i, _, owner, t)| json!({"docs":entry::documentation(w,i,t),"package":owner,"target":t.name,"file":t.src_path.as_str(),"example":t.is_example()})).collect()));
    }
    let &[op, target, ref rest @ ..] = args else {
        return Err(HELP.into());
    };
    let (i, t, owner, selected) = unique(
        targets.filter(|(_, _, _, item)| item.name == target),
        &format!("entry {target}"),
    )?;
    let e = Entry::inspect(w, i, t)?;
    if op == "inspect" && rest.is_empty() {
        let builders: Vec<_> = e.builders.iter().map(|b| {
            let a = &w.assemblies[b.index];
            json!({"package":a.package,"name":a.name,"path":b.path,"runtime":b.runtime,"current":e.current == Some(b.index)})
        }).collect();
        return Ok(
            json!({"docs":entry::documentation(w,i,selected),"package":owner,"target":target,"file":e.file,"runtime":e.runtime,"builders":builders}),
        );
    }
    let (name, runtime) = match (op, rest) {
        ("set" | "configure", [name]) | ("set" | "configure", [name, "--tick"]) => (*name, false),
        ("set" | "configure", [name, "--runtime"]) => (*name, true),
        _ => return Err(HELP.into()),
    };
    let b = unique(
        e.builders
            .iter()
            .filter(|b| b.path == name || named(&w.assemblies[b.index], name)),
        &format!("builder {name} for {target}"),
    )?;
    let c = e.plan(&w.root, b.index, runtime)?;
    if apply {
        entry::apply(w, i, t, b.index, runtime, &c)?;
    }
    Ok(report(&c, apply))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn runtime_options_are_independent_and_reject_conflicts() {
        let mut setup = Setup::default();
        runtime(&mut setup, &["--fixed", "60", "--async"]).unwrap();
        assert_eq!(setup.driver, Some(60));
        runtime(&mut setup, &["--manual"]).unwrap();
        assert!(setup.executor);
        assert_eq!(setup.driver, None);
        assert!(runtime(&mut setup, &["--fixed", "0"]).is_err());
        assert!(runtime(&mut setup, &["--manual", "--event"]).is_err());
        assert!(runtime(&mut setup, &["--async", "--no-async"]).is_err());
    }

    #[test]
    fn reorder_uses_final_positions_and_rejects_overflow() {
        let mut v = vec![1, 2, 3];
        reorder(&mut v, 0, "3").unwrap();
        assert_eq!(v, [2, 3, 1]);
        assert!(reorder(&mut v, 0, "0").is_err());
        assert!(reorder(&mut v, 2, "down").is_err());
        reorder(&mut v, 1, "up").unwrap();
        assert_eq!(v, [3, 2, 1]);
    }

    fn fixture() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['app','game']\nresolver='3'\n",
        )
        .unwrap();
        for (name, role, deps) in [
            ("app", "app", "[dependencies]\ngame={path='../game'}"),
            (
                "game",
                "compose",
                "[dependencies]\nsekaio='1'\nsekaio-runtime='1'",
            ),
        ] {
            fs::create_dir_all(root.join(name).join("src")).unwrap();
            fs::write(root.join(name).join("Cargo.toml"), format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='{role}'\n{deps}\n")).unwrap();
        }
        fs::write(root.join("app/src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(
            root.join("game/src/lib.rs"),
            "sekaio::compose! { pub Game { schedules { Update {} } } }\n",
        )
        .unwrap();
        let w = Workspace::load(root).unwrap();
        (dir, w)
    }

    #[test]
    fn compose_plans_then_commits_and_rejects_stale_snapshot() {
        let (_dir, w) = fixture();
        let path = w.root.join("game/src/lib.rs");
        let before = fs::read_to_string(&path).unwrap();
        let args = ["compose", "add-system", "Game", "Update", "logic::step"].map(String::from);
        run(&w, &args, Some("game"), false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        run(&w, &args, None, true).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("logic::step"));
        assert!(run(&w, &args, None, true).is_err());
        let fresh = Workspace::load(&w.root).unwrap();
        assert!(compose(&fresh, &["remove-schedule", "Game", "Update"], None, true).is_err());
    }

    #[test]
    fn entry_uses_available_builder_and_respects_apply() {
        let (_dir, w) = fixture();
        let path = w.root.join("app/src/main.rs");
        let args = ["entry", "set", "app", "Game"].map(String::from);
        run(&w, &args, Some("app"), false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "fn main() {}\n");
        run(&w, &args, Some("app"), true).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("game::Game::build()")
        );
    }
}
