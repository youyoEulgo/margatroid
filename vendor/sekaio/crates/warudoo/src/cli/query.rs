//! Read-only queries over the same saved-source snapshot as the workbench.
use crate::{flow, model::Workspace};
use sekaio_discovery::Declaration;
use serde_json::{Value, json};

pub(super) const HELP: &str =
    "  workspace                 Show workspace packages and architecture mode
  check                     Report workspace-wide diagnostics
  graph [events]            Show package dependencies or declared event flow
  dependencies PACKAGE      Show direct dependencies and dependents
  list KIND                 List packages, components, resources, events, systems,
                            schedules, tasks, compositions, entries or definitions
  inspect SYMBOL            Show a declaration and its contracts
  usages SYMBOL             Find resolved contracts, registrations and initializers

Use --package PACKAGE to narrow results. For symbols use NAME, PACKAGE::NAME,
or the selector from list. Graphs include direct neighbors of the selected package.";

fn member(w: &Workspace, name: &str) -> Result<usize, String> {
    w.members
        .iter()
        .position(|m| m.name == name)
        .ok_or_else(|| {
            let names = w
                .members
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>();
            format!(
                "Unknown workspace package '{name}'. Available: {}",
                names.join(", ")
            )
        })
}

fn selector(d: &Declaration) -> String {
    format!(
        "{}::{}:{}::{}::{}@{}:{}",
        d.package, d.target_kind, d.target, d.module, d.name, d.line, d.column
    )
}

pub(super) fn symbol(w: &Workspace, query: &str, package: Option<&str>) -> Result<usize, String> {
    let mut hits = Vec::new();
    for (i, d) in w.definitions.iter().enumerate() {
        if package.is_some_and(|p| p != d.package) {
            continue;
        }
        let path = format!("{}::{}", d.module, d.name);
        if query == d.name
            || query == path
            || query == format!("{}::{}", d.package, d.name)
            || query == format!("{}::{path}", d.package)
            || query == selector(d)
        {
            hits.push(i);
        }
    }
    match hits.as_slice() {
        [id] => Ok(*id),
        [] => Err(format!(
            "No declaration matches '{query}'{}. Try 'list definitions'.",
            package.map_or(String::new(), |p| format!(" in package '{p}'"))
        )),
        _ => {
            let choices = hits
                .iter()
                .map(|&i| selector(&w.definitions[i]))
                .collect::<Vec<_>>();
            Err(format!(
                "Ambiguous symbol '{query}'. Use --package PACKAGE or a selector:\n  {}",
                choices.join("\n  ")
            ))
        }
    }
}

fn declaration(d: &Declaration) -> Value {
    json!({"selector":selector(d),"package":d.package,"target":d.target,"target_kind":d.target_kind,
        "docs":d.docs,"kind":d.kind,"name":d.name,"module":d.module,"file":d.file,"line":d.line,"column":d.column})
}

fn usages(w: &Workspace, id: usize) -> Value {
    let d = &w.definitions[id];
    let mut uses = Vec::new();
    for (i, source) in w.definitions.iter().enumerate() {
        for (key, types) in &source.relations {
            let kind = match key.as_str() {
                "on" | "emits" => "Event",
                "resources" | "resources_mut" => "Resource",
                "reads" | "writes" => "Component",
                "spawns" => "AsyncTask",
                _ => continue,
            };
            if d.kind != kind {
                continue;
            }
            for ty in types {
                if flow::resolve(w, i, kind, ty) == Some(id) {
                    uses.push(json!({"relation":key,"path":ty,"source":declaration(source)}));
                }
            }
        }
    }
    let composition = |index: usize| {
        let a = &w.assemblies[index];
        json!({"package":a.package,"composition":a.name,"target":a.target,"file":a.file,"line":a.line})
    };
    for reg in &w.usages.registrations[id] {
        let slot = &w.assemblies[reg.assembly].schedules[reg.slot];
        uses.push(
            json!({"relation":"registers","source":composition(reg.assembly),"schedule":slot.label,
            "slot":reg.slot,"system":reg.system.map(|i| &slot.systems[i])}),
        );
    }
    for &index in &w.usages.initializers[id] {
        uses.push(json!({"relation":"initializes","source":composition(index)}));
    }
    json!({"symbol":declaration(d),"usages":uses})
}

fn event_graph(w: &Workspace, package: Option<&str>) -> Value {
    let graph = flow::Flow::build(w, None);
    let mut visible: Vec<_> = graph
        .nodes
        .iter()
        .map(|n| package.is_none_or(|p| n.id.is_some_and(|i| w.definitions[i].package == p)))
        .collect();
    // Keep the original selection separate so edge ordering cannot expand the scope.
    let mut edges = Vec::new();
    let selected = visible.clone();
    for (e, evidence) in graph.edges.into_iter().zip(graph.evidence) {
        if selected[e.from] || selected[e.to] {
            visible[e.from] = true;
            visible[e.to] = true;
            edges.push(
                json!({"from":e.from,"to":e.to,"relation":e.detail,"types":evidence.declared}),
            );
        }
    }
    let nodes: Vec<_> = graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| visible[*i])
        .map(|(i, n)| {
            let mut node = match n.id {
                Some(id) => declaration(&w.definitions[id]),
                None => json!({"name":n.name,"kind":n.kind,"target":n.target}),
            };
            node["id"] = json!(i);
            node["resolved"] = json!(n.id.is_some());
            node
        })
        .collect();
    json!({"nodes":nodes,"edges":edges})
}

fn list(w: &Workspace, kind: &str, package: Option<&str>) -> Result<Value, String> {
    let selected = |p: &str| package.is_none_or(|name| name == p);
    let filter = match kind.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
        "component" | "components" => Some("Component"),
        "resource" | "resources" => Some("Resource"),
        "event" | "events" => Some("Event"),
        "system" | "systems" => Some("System"),
        "schedule" | "schedules" => Some("Schedule"),
        "task" | "tasks" | "asynctask" | "asynctasks" => Some("AsyncTask"),
        "definition" | "definitions" | "all" => None,
        "compose" | "composition" | "compositions" | "assemblies" => {
            return Ok(Value::Array(
                w.assemblies
                    .iter()
                    .filter(|a| selected(&a.package))
                    .map(super::compose::describe)
                    .collect(),
            ));
        }
        "entry" | "entries" => {
            let mut entries = Vec::new();
            for (i, m) in w
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| selected(&m.name))
            {
                for (_, t) in crate::entry::targets(w, i) {
                    entries.push(json!({"docs":crate::entry::documentation(w,i,t),"name":t.name,"package":m.name,"file":t.src_path}));
                }
            }
            return Ok(Value::Array(entries));
        }
        "package" | "packages" => {
            let items = w
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| selected(&m.name))
                .map(|(i, m)| {
                    let description =
                        crate::manifest::package(w, i).and_then(|p| p.description.as_deref());
                    let docs: Vec<_> = m
                        .target_docs
                        .iter()
                        .map(|d| json!({"kind":d.kind,"name":d.name,"file":d.file,"docs":d.docs}))
                        .collect();
                    json!({"name":m.name,"version":m.version,"role":m.role,
                        "description":description,"target_docs":docs,
                        "manifest":m.manifest,"definitions":m.definitions.len()})
                })
                .collect();
            return Ok(Value::Array(items));
        }
        _ => return Err(format!("Unknown list kind '{kind}'.\n{HELP}")),
    };
    Ok(Value::Array(
        w.definitions
            .iter()
            .filter(|d| selected(&d.package) && filter.is_none_or(|k| d.kind == k))
            .map(declaration)
            .collect(),
    ))
}

pub(super) fn run(w: &Workspace, args: &[String], package: Option<&str>) -> Result<Value, String> {
    let scope = package.map(|p| member(w, p)).transpose()?;
    let edge = |e: &crate::model::Edge| json!({"from":w.members[e.from].name,"to":w.members[e.to].name,"detail":e.detail,"invalid":e.invalid});
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    Ok(match args.as_slice() {
        ["workspace"] => {
            json!({"root":w.root,"mode":w.mode,"packages":list(w,"packages",package)?})
        }
        ["check"] if package.is_none() => {
            json!({"mode":w.mode,"ok":w.diagnostics.is_empty(),"diagnostics":w.diagnostics})
        }
        ["check"] => return Err("check is workspace-wide; omit --package".into()),
        ["graph", "events"] => event_graph(w, package),
        ["graph"] => {
            let mut visible = vec![scope.is_none(); w.members.len()];
            if let Some(i) = scope {
                visible[i] = true;
            }
            let mut edges = Vec::new();
            for e in &w.edges {
                if scope.is_none_or(|i| e.from == i || e.to == i) {
                    visible[e.from] = true;
                    visible[e.to] = true;
                    edges.push(edge(e));
                }
            }
            let nodes: Vec<_> = w
                .members
                .iter()
                .enumerate()
                .filter(|(i, _)| visible[*i])
                .map(|(_, m)| json!({"name":m.name,"role":m.role}))
                .collect();
            json!({"nodes":nodes,"edges":edges})
        }
        ["dependencies", name] => {
            let id = member(w, name)?;
            if scope.is_some_and(|i| i != id) {
                return Err(format!("Package '{name}' conflicts with --package"));
            }
            let dependencies: Vec<_> = w.edges.iter().filter(|e| e.from == id).map(edge).collect();
            let dependents: Vec<_> = w.edges.iter().filter(|e| e.to == id).map(edge).collect();
            json!({"package":name,"dependencies":dependencies,"dependents":dependents})
        }
        ["list", kind] => list(w, kind, package)?,
        ["inspect", name] => {
            let d = &w.definitions[symbol(w, name, package)?];
            let mut value = json!(d);
            value["selector"] = json!(selector(d));
            value
        }
        ["usages", name] => usages(w, symbol(w, name, package)?),
        _ => return Err(format!("Expected a workspace query:\n{HELP}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn counter_queries_keep_target_identity() {
        let w = Workspace::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        // The counter and inspector examples now live in different packages.
        let query = |cmd: &str, arg: &str| run(&w, &[cmd.into(), arg.into()], None);
        let systems = query("list", "systems").unwrap();
        let inc = systems
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "increment" && s["target"] == "counter")
            .unwrap();
        let error = query("inspect", "increment").unwrap_err();
        assert!(error.contains("Ambiguous") && error.contains(inc["selector"].as_str().unwrap()));
        let info = query("inspect", inc["selector"].as_str().unwrap()).unwrap();
        assert_eq!(info["relations"]["on"][0], "Increment");
        let references = query("usages", "counter::Increment").unwrap();
        assert!(
            references["usages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["source"] == *inc && u["relation"] == "on")
        );
        let graph = query("graph", "events").unwrap();
        assert!(
            graph["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["relation"] == "emits")
        );
    }

    #[test]
    fn validates_arguments_and_dependency_scope() {
        let w = Workspace::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let args = ["dependencies".into(), "cargo-warudoo".into()];
        let result = run(&w, &args, None).unwrap();
        assert!(
            result["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["to"] == "sekaio-discovery")
        );
        assert!(run(&w, &args, Some("sekaio")).is_err());
        assert!(run(&w, &args[..1], None).is_err());
        assert!(
            run(&w, &["workspace".into()], Some("missing-package"))
                .unwrap_err()
                .contains("Available")
        );
        assert_eq!(
            run(&w, &["check".into()], None).unwrap()["diagnostics"],
            json!(w.diagnostics)
        );
    }
}
