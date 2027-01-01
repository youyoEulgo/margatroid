use super::{print, profile};
use crate::{
    bridge::{self, Bridge},
    launch,
    model::Workspace,
};
use sekaio_debug_protocol::{Batch, Endpoint};
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const HELP: &str = "Runtime (Unix; use the same manifest in both terminals):
  build TARGET --release [--package APP] [--export NEW_FILE] [--trusted]
      Preview by default. --trusted builds the native binary without running it.
  run TARGET [--package APP] [--trusted]   Preview mode; --trusted builds and runs offline
  launches                               List workspace launch profiles
  run --launch ID [--trusted]            Preview or prepare and run a profile
  listen | attach                        Wait up to 60 s for a trusted external app
  stop                                   End session; kill only an owned child
Run and listen stay in the foreground. Use another terminal for commands.
Set WARUDOO_CLI=1 when opening the GUI to expose its session to these commands.";

pub(super) fn handles(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some(
            "build"
                | "run"
                | "launches"
                | "listen"
                | "attach"
                | "stop"
                | "pause"
                | "resume"
                | "step"
                | "status"
                | "frame"
                | "flow"
                | "tasks"
                | "entities"
                | "entity"
                | "resources"
                | "resource"
                | "stats"
                | "watch"
                | "profile"
        )
    )
}

pub(super) fn poll(path: &Path, after: u64) -> Result<Batch, String> {
    serde_json::from_value(bridge::call(path, &["poll".into(), after.to_string()])?)
        .map_err(|e| e.to_string())
}
fn cancelled() -> Result<Arc<AtomicBool>, String> {
    let flag = Arc::new(AtomicBool::new(false));
    for sig in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(sig, flag.clone()).map_err(|e| e.to_string())?;
    }
    Ok(flag)
}
fn entry(
    w: &Workspace,
    target: &str,
    package: Option<&str>,
    binary_only: bool,
) -> Result<(usize, usize), String> {
    let mut entries = w.entries.iter().copied().filter(|&(i, t)| {
        package.is_none_or(|p| w.members[i].name == p)
            && crate::manifest::package(w, i).is_some_and(|p| {
                p.targets[t].name == target && (!binary_only || p.targets[t].is_bin())
            })
    });
    let (i, t) = entries.next().ok_or("Unknown App target; use entry list")?;
    if entries.next().is_some() {
        return Err("Ambiguous target; specify --package".into());
    }
    Ok((i, t))
}

fn release(path: &Path, args: &[String], package: Option<&str>, json: bool) -> Result<(), String> {
    let mut args = args[1..].to_vec();
    let export = super::take(&mut args, "--export")?;
    let trusted = super::flag(&mut args, "--trusted")?;
    if !super::flag(&mut args, "--release")? || args.len() != 1 || args[0].starts_with('-') {
        return Err(HELP.into());
    }
    let w = Workspace::load(path)?;
    let (i, t) = entry(&w, &args[0], package, true)?;
    let mode = launch::release::describe(&w, i, t)?;
    let mut details = json!({"workspace":w.root,"package":w.members[i].name,"target":args[0],"profile":"release","mode":mode,"export":export,"built":false});
    if trusted {
        let cancel = cancelled()?;
        let artifact = launch::release::build(&w, i, t, export.as_deref().map(Path::new), &cancel)?;
        details["built"] = json!(true);
        details["artifact"] = json!(artifact);
    } else {
        details["next"] = json!(
            "Preview only. Pass --trusted to build. Cargo can run build scripts and procedural macros."
        );
    }
    print(&details, json)
}
enum Selection {
    Entry(usize, usize),
    Launch(usize),
}
fn host(
    path: &Path,
    target: Option<(&str, Option<&str>, bool)>,
    profile: bool,
    json: bool,
) -> Result<(), String> {
    let cancel = cancelled()?;
    let stopped = || cancel.load(Ordering::Acquire);
    let mut plan = None;
    if let Some((target, package, trusted)) = target {
        let w = Workspace::load(path)?;
        let (selection, mode, details) = if profile {
            let n = w
                .profiles
                .iter()
                .position(|p| p.id == target)
                .ok_or_else(|| format!("Unknown launch profile {target}; use launches or check"))?;
            let p = &w.profiles[n];
            let mode = p.describe();
            (
                Selection::Launch(n),
                mode.clone(),
                json!({"workspace":w.root,"launch":target,"name":p.name,"mode":mode,"trusted":trusted}),
            )
        } else {
            let (i, t) = entry(&w, target, package, false)?;
            let mode = launch::mode(&w, i, t)?;
            (
                Selection::Entry(i, t),
                mode.clone(),
                json!({"workspace":w.root,"package":w.members[i].name,"target":target,"mode":mode,"trusted":trusted}),
            )
        };
        if !trusted {
            print(&details, json)?;
            eprintln!(
                "Preview only. Add --trusted to allow trusted workspace commands and the application to execute code."
            );
            return Ok(());
        }
        eprintln!("{mode}");
        plan = Some((w, selection));
    }
    let bridge = Bridge::reserve(path).map_err(|e| e.to_string())?;
    let launch = plan
        .map(|(w, selection)| match selection {
            Selection::Entry(i, t) => launch::build(&w, i, t, &cancel),
            Selection::Launch(n) => launch::build_profile(&w, &w.profiles[n], &cancel),
        })
        .transpose()?;
    if stopped() {
        return Ok(());
    }
    let endpoint = Endpoint::bind().map_err(|e| e.to_string())?;
    let owned = if let Some(launch) = launch {
        Some(launch.start_cli(endpoint.path())?)
    } else {
        print(&json!({"state":"listening","socket":endpoint.path()}), json)?;
        None
    };
    let child = std::cell::RefCell::new(owned);
    let exited = || {
        child
            .borrow_mut()
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
    };
    let mut client = match endpoint.accept_until(Duration::from_secs(60), || stopped() || exited())
    {
        Ok(c) => c,
        Err(_) if stopped() => return Ok(()),
        Err(_) if exited() => {
            return Err(
                "Target exited before connecting; check SEKAIO_DEBUG_SOCKET and debug-ipc".into(),
            );
        }
        Err(e) => return Err(e.to_string()),
    };
    let bridge = bridge.listen().map_err(|e| e.to_string())?;
    let state = client.poll(u64::MAX).map_err(|e| e.to_string())?;
    print(
        &json!({"state":"connected","paused":state.paused,"owned":child.borrow().is_some()}),
        json,
    )?;
    let mut last = Instant::now();
    while !stopped()
        && !exited()
        && bridge::serve(&bridge, &mut client).map_err(|e| e.to_string())?
    {
        if last.elapsed() >= Duration::from_secs(1) {
            client
                .poll(u64::MAX)
                .map_err(|e| format!("Application disconnected: {e}"))?;
            last = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

pub(super) fn run(
    path: &Path,
    args: &[String],
    package: Option<&str>,
    json: bool,
) -> Result<(), String> {
    if args[0] == "build" {
        return release(path, args, package, json);
    }
    if package.is_some() && args[0] != "run" {
        return Err("--package applies to run, not a connected session".into());
    }
    if args[0] == "launches" && args.len() == 1 {
        let w = Workspace::load(path)?;
        return print(
            &json!(
                w.profiles
                    .iter()
                    .map(|p| json!({"id":p.id,"name":p.name,"mode":p.describe()}))
                    .collect::<Vec<_>>()
            ),
            json,
        );
    }
    if args[0] == "run" && args.iter().any(|s| s == "--launch") {
        let mut args = args[1..].to_vec();
        let trusted = super::flag(&mut args, "--trusted")?;
        let id = super::take(&mut args, "--launch")?.ok_or(HELP)?;
        if package.is_some() || !args.is_empty() {
            return Err(HELP.into());
        }
        return host(path, Some((&id, None, trusted)), true, json);
    }
    let parts: Vec<_> = args.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["run", target] => host(path, Some((target, package, false)), false, json),
        ["run", target, "--trusted"] | ["run", "--trusted", target] => {
            host(path, Some((target, package, true)), false, json)
        }
        ["listen" | "attach"] => host(path, None, false, json),
        ["run" | "launches" | "listen" | "attach", ..] => Err(HELP.into()),
        ["watch" | "profile", ..] => profile::run(path, args, json),
        _ => print(&bridge::call(path, args)?, json),
    }
}
