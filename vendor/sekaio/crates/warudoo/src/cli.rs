//! Headless front end to the same workspace and change planners used by GPUI.
mod compose;
#[cfg(unix)]
use crate::debug;
mod edit;
#[cfg(unix)]
mod profile;
mod query;
#[cfg(unix)]
mod session;

use crate::{
    model::Workspace,
    scaffold::{self, Kind},
};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "cargo warudoo [--manifest-path Cargo.toml] [COMMAND] [--json]
Omit COMMAND to open the workbench (gui feature). CLI commands do not open a window.
Select a package with --package NAME. Use --dry-run or --diff to preview;
source edits require --apply. Existing scaffold commands still write by default:
  new-{domain|application|lib|foundation|app|compose|core|plugin} NAME [--parent PATH]";
fn help() -> String {
    let sections = [
        HELP,
        query::HELP,
        edit::HELP,
        compose::HELP,
        #[cfg(unix)]
        session::HELP,
        #[cfg(unix)]
        debug::HELP,
        #[cfg(unix)]
        profile::HELP,
    ];
    sections.join("\n\n")
}

fn text(out: &mut impl Write, value: &Value, indent: usize) -> io::Result<()> {
    let pad = "  ".repeat(indent);
    match value {
        Value::Object(map) if map.contains_key("diff") && map.contains_key("applied") => {
            let label = if value["applied"] == true {
                "Applied"
            } else {
                "Preview"
            };
            writeln!(
                out,
                "{pad}{label}: {}",
                value["path"].as_str().unwrap_or("")
            )?;
            write!(out, "{}", value["diff"].as_str().unwrap_or(""))?;
        }
        Value::Object(map) if !map.is_empty() => {
            for (key, item) in map {
                write!(out, "{pad}{key}:")?;
                if item.is_array()
                    || item.is_object()
                    || item.as_str().is_some_and(|s| s.contains('\n'))
                {
                    writeln!(out)?;
                    text(out, item, indent + 1)?;
                } else {
                    write!(out, " ")?;
                    text(out, item, 0)?;
                }
            }
        }
        Value::Array(list)
            if !list.is_empty()
                && list
                    .iter()
                    .all(|v| v["selector"].is_string() && v["kind"].is_string()) =>
        {
            for item in list {
                let field = |k: &str| item[k].as_str().unwrap_or("?");
                writeln!(
                    out,
                    "{pad}{:10} {}::{}  {}:{}",
                    field("kind"),
                    field("package"),
                    field("name"),
                    field("file"),
                    item["line"]
                )?;
            }
        }
        Value::Array(list) if !list.is_empty() => {
            for item in list {
                if item.is_object() || item.is_array() {
                    writeln!(out, "{pad}-")?;
                    text(out, item, indent + 1)?;
                } else {
                    write!(out, "{pad}- ")?;
                    text(out, item, 0)?;
                }
            }
        }
        Value::String(s) => writeln!(out, "{pad}{s}")?,
        _ => writeln!(out, "{pad}{value}")?,
    }
    Ok(())
}
fn print(value: &Value, json: bool) -> Result<(), String> {
    let mut out = io::stdout().lock();
    if json {
        writeln!(out, "{value}")
    } else {
        text(&mut out, value, 0)
    }
    .and_then(|_| out.flush())
    .map_err(|e| e.to_string())
}

// A single contiguous hunk including unchanged interior lines. Avoid quadratic
// line comparison on large generated source files, and retain final-newline changes.
fn change(path: &Path, before: &str, after: &str, applied: bool) -> Value {
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    let first = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut diff = String::new();
    if before != after {
        let removed = &old[first..old.len() - tail];
        let added = &new[first..new.len() - tail];
        let range = |n: usize| format!("{},{n}", first + usize::from(n > 0));
        diff = format!(
            "--- {}\n+++ {}\n@@ -{} +{} @@\n",
            path.display(),
            path.display(),
            range(removed.len()),
            range(added.len())
        );
        for (prefix, lines) in [('-', removed), ('+', added)] {
            for line in lines {
                diff.push(prefix);
                diff.push_str(line);
                if !line.ends_with('\n') {
                    diff.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
    }
    json!({"path":path.display().to_string(),"changed":before!=after,"applied":applied,"diff":diff})
}

fn take(args: &mut Vec<String>, key: &str) -> Result<Option<String>, String> {
    let Some(i) = args.iter().position(|s| s == key) else {
        return Ok(None);
    };
    if args[i + 1..].iter().any(|s| s == key) {
        return Err(format!("Duplicate {key}"));
    }
    args.remove(i);
    if args
        .get(i)
        .is_none_or(|s| s.is_empty() || s.starts_with("--"))
    {
        return Err(format!("Missing value for {key}"));
    }
    Ok(Some(args.remove(i)))
}
fn flag(args: &mut Vec<String>, key: &str) -> Result<bool, String> {
    let Some(i) = args.iter().position(|s| s == key) else {
        return Ok(false);
    };
    args.remove(i);
    if args.iter().any(|s| s == key) {
        return Err(format!("Duplicate {key}"));
    }
    Ok(true)
}

fn dispatch(mut args: Vec<String>) -> Result<ExitCode, String> {
    let json = flag(&mut args, "--json")?;
    if args.iter().any(|s| matches!(s.as_str(), "--help" | "-h")) {
        print(&Value::String(help()), json)?;
        return Ok(ExitCode::SUCCESS);
    }
    let path =
        PathBuf::from(take(&mut args, "--manifest-path")?.unwrap_or_else(|| "Cargo.toml".into()));
    if args.is_empty() {
        if json {
            return Err("Choose a command for --json".into());
        }
        #[cfg(feature = "gui")]
        {
            crate::gui(path);
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(feature = "gui"))]
        return Err("This build has no GUI. Choose a command.".into());
    }
    let package = take(&mut args, "--package")?;
    let package = package.as_deref();
    #[cfg(unix)]
    if session::handles(&args) {
        session::run(&path, &args, package, json)?;
        return Ok(ExitCode::SUCCESS);
    }
    let apply = flag(&mut args, "--apply")?;
    let preview = flag(&mut args, "--dry-run")? | flag(&mut args, "--diff")?;
    if preview && apply {
        return Err("--apply conflicts with --dry-run / --diff".into());
    }
    let parent = take(&mut args, "--parent")?;
    let cmd = args.first().ok_or("Missing command")?.as_str();
    let kind = cmd.strip_prefix("new-").and_then(Kind::from_key);
    if parent.is_some() && kind.is_none() {
        return Err("--parent requires a package scaffold command".into());
    }
    if cmd == "discover" {
        if args.len() != 1 || package.is_some() || apply || preview {
            return Err("Usage: discover [--manifest-path PATH] [--json]".into());
        }
        let index = crate::discovery::discover(&crate::model::manifest(&path))
            .map_err(|e| e.to_string())?;
        print(&json!(index), json)?;
        return Ok(if index.diagnostics.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let w = Workspace::load(&path)?;
    let value = if let Some(kind) = kind {
        if args.len() != 2 || package.is_some() {
            return Err(format!("Usage: {cmd} NAME [--parent PATH]"));
        }
        let name = &args[1];
        let parent = Path::new(parent.as_deref().unwrap_or(kind.parent()));
        let files = scaffold::generate(kind, &w.root, parent, name, !preview)?;
        let names: Vec<_> = kind.packages(name).into_iter().map(|(_, n)| n).collect();
        if preview {
            json!({"packages":names,"applied":false,"changes":files.iter().map(|f|change(&f.path,&f.before,&f.after,false)).collect::<Vec<_>>()})
        } else if json {
            json!({"packages":names,"applied":true,"files":files.iter().map(|f|f.path.display().to_string()).collect::<Vec<_>>()})
        } else {
            Value::String(format!(
                "Created {} in {}",
                names.join(" and "),
                w.root.join(parent).join(name).display()
            ))
        }
    } else {
        match cmd {
            "trace" | "search" | "workspace" | "graph" | "check" | "dependencies" | "list"
            | "inspect" | "usages" => {
                if apply || preview {
                    return Err("Write flags are not valid for a query".into());
                }
                if cmd == "trace" || (cmd == "graph" && args.get(1).is_some_and(|s| s == "events"))
                {
                    query::graph(&w, &path, &args, package, json)?
                } else {
                    query::run(&w, &args, package)?
                }
            }
            "compose" | "entry" => compose::run(&w, &args, package, apply)?,
            "new-component" | "new-resource" | "new-event" | "new-system" | "new-async-task"
            | "new-schedule" | "edit-schedule" | "new-module" | "new-builder" | "edit-fields"
            | "edit-macro" | "set-package-field" | "add-dependency" | "remove-dependency" => {
                edit::run(&w, &args, package, apply)?
            }
            _ => return Err(format!("Unknown command: {cmd}")),
        }
    };
    print(&value, json)?;
    Ok(if cmd == "check" && !w.diagnostics.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

pub fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|s| s == "warudoo") {
        args.next();
    }
    let args: Vec<_> = args.collect();
    let json = args.iter().any(|arg| arg == "--json");
    let result = args
        .into_iter()
        .map(|s| {
            s.into_string()
                .map_err(|_| "Expected UTF-8 arguments".to_string())
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(dispatch);
    match result {
        Ok(code) => code,
        Err(error) => {
            if json {
                eprintln!("{}", json!({"error":error}));
            } else {
                eprintln!("{error}\nSee cargo warudoo --help");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diff_marks_eof_and_insertion() {
        let diff = change(Path::new("file"), "a\nc\n", "a\nb\nc\n", false);
        assert!(
            diff["diff"]
                .as_str()
                .unwrap()
                .ends_with("@@ -1,0 +2,1 @@\n+b\n")
        );
        assert!(
            change(Path::new("x"), "a", "a\n", false)["diff"]
                .as_str()
                .unwrap()
                .contains("No newline")
        );
    }
}
