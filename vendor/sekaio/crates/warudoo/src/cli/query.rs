//! Read-only queries over the same saved-source snapshot as the workbench.
use crate::discovery::Declaration;
use crate::{catalog, flow, model::Workspace};
use sekaio_debug_protocol::FlowSnapshot;
use serde_json::{Value, json};

pub(super) const HELP: &str =
    "  workspace                 Show workspace packages and architecture mode
  discover                  Index source definitions with shapes and diagnostics
  check                     Report workspace-wide diagnostics
  graph [events]            Show package dependencies or declared event flow
  trace SYMBOL [--upstream N] [--downstream N]   Focus the event graph
  graph events and trace accept --mode static|live|overlay (live session on Unix)
  search TERMS              Project filters, e.g. t:System on:Increment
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

fn capture(path: &std::path::Path) -> Result<FlowSnapshot, String> {
    #[cfg(unix)]
    {
        let value = crate::bridge::call(path, &["flow".into()])?;
        if value.is_null() {
            return Err("Connected application does not provide flow evidence".into());
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("Live event graphs require Unix".into())
    }
}

pub(super) fn graph(
    w: &Workspace,
    path: &std::path::Path,
    args: &[String],
    package: Option<&str>,
    json: bool,
) -> Result<Value, String> {
    if let Some(p) = package {
        member(w, p)?;
    }
    let trace = args[0] == "trace";
    let mut rest = args[if trace { 1 } else { 2 }..].to_vec();
    let mode = super::take(&mut rest, "--mode")?.unwrap_or_else(|| "static".into());
    let view = match mode.as_str() {
        "static" => flow::Mode::Static,
        "live" => flow::Mode::Live,
        "overlay" => flow::Mode::Overlay,
        _ => return Err("Expected --mode static|live|overlay".into()),
    };
    let mut depth = |key: &str| -> Result<usize, String> {
        super::take(&mut rest, key)?.map_or(Ok(usize::MAX), |v| {
            v.parse()
                .map_err(|_| format!("Expected a nonnegative hop count for {key}"))
        })
    };
    let (focus, up, down) = if trace {
        let up = depth("--upstream")?;
        let down = depth("--downstream")?;
        let [name] = rest.as_slice() else {
            return Err(
                "Usage: trace SYMBOL [--upstream N] [--downstream N] [--mode static|live|overlay]"
                    .into(),
            );
        };
        let id = symbol(w, name, package)?;
        if !flow::supported(&w.definitions[id].kind) {
            return Err("Trace requires an Event, System or AsyncTask".into());
        }
        (Some(id), up, down)
    } else {
        if !rest.is_empty() {
            return Err("Usage: graph events [--mode static|live|overlay]".into());
        }
        (None, usize::MAX, usize::MAX)
    };
    let live = (view != flow::Mode::Static)
        .then(|| capture(path))
        .transpose()?;
    let graph = flow::Flow::bounded(w, focus, view, live.as_ref(), up, down);
    let root = focus
        .map(|id| {
            graph
                .nodes
                .iter()
                .position(|node| node.id == Some(id))
                .ok_or_else(|| {
                    format!(
                        "No matching live observation for '{}'; try --mode overlay",
                        w.definitions[id].name
                    )
                })
        })
        .transpose()?;
    if trace && !json {
        use std::fmt::Write;
        let label = |i: usize| {
            let node = &graph.nodes[i];
            node.id.map_or_else(
                || node.name.clone(),
                |id| format!("{}::{}", w.definitions[id].package, node.name),
            )
        };
        let mut out = format!("{mode} · {}", label(root.unwrap()));
        if let Some(snapshot) = &live {
            write!(out, " · dropped: {}", snapshot.dropped).unwrap();
        }
        for (edge, ev) in graph.edges.iter().zip(&graph.evidence) {
            write!(
                out,
                "\n{} --{}--> {}",
                label(edge.from),
                edge.detail,
                label(edge.to)
            )
            .unwrap();
            match view {
                flow::Mode::Static => (),
                flow::Mode::Live => write!(out, " [observed: {}]", ev.count()).unwrap(),
                flow::Mode::Overlay => write!(
                    out,
                    " [observed: {}, declared: {}]",
                    ev.count(),
                    !ev.declared.is_empty()
                )
                .unwrap(),
            }
        }
        return Ok(Value::String(out));
    }
    let mut value = event_graph(w, graph, if trace { None } else { package });
    if let Some(id) = root {
        value["focus"] = json!(id);
    }
    if trace || live.is_some() {
        value["mode"] = json!(mode);
    }
    if let Some(snapshot) = live {
        value["dropped"] = json!(snapshot.dropped);
    }
    Ok(value)
}

fn event_graph(w: &Workspace, graph: flow::Flow, package: Option<&str>) -> Value {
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
            let mut edge =
                json!({"from":e.from,"to":e.to,"relation":e.detail,"types":evidence.declared});
            if graph.mode != flow::Mode::Static {
                edge["count"] = json!(evidence.count());
                edge["last"] = json!(evidence.last());
                edge["observed"] = json!(evidence.observed);
            }
            edges.push(edge);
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
        ["search", terms @ ..]
            if !terms.is_empty() && terms.iter().all(|t| !t.starts_with("--")) =>
        {
            let scope = scope.map_or(catalog::Scope::All, catalog::Scope::Member);
            let rows = catalog::project_items(w, &scope, &terms.join(" "), None)
                .into_iter()
                .filter_map(|item| {
                    if let catalog::Item::Definition(i) = item {
                        return Some(declaration(&w.definitions[i]));
                    }
                    let d = item.details(w)?;
                    Some(json!({
                        "package": d.package, "kind": d.kind, "name": d.name,
                        "file": d.file, "line": d.line, "target": d.target,
                    }))
                })
                .collect();
            Value::Array(rows)
        }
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
        let graph = graph(
            &w,
            Path::new("."),
            &["graph".into(), "events".into()],
            None,
            true,
        )
        .unwrap();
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
                .any(|e| e["to"] == "sekaio-syntax")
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
