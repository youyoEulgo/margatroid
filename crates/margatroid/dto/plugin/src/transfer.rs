//! HTTP transport for portable Agent data. Only the target supplies registration fields.
use crate::{package, types::DtoState};
use address::ResourceRoots;
use axum::{
    Json,
    body::Body,
    extract::{ConnectInfo, Path as Route, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::{self, File},
    io::Seek,
    net::SocketAddr,
    path::{Component, Path, PathBuf},
};
use tokio::io::AsyncWriteExt;
use workspace_core::{AgentCategory, WorkspaceDatabase};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    workspace: Option<String>,
    agent_id: Option<String>,
    node_name: Option<String>,
    alias: Option<String>,
    path: Option<String>,
}

fn fail(status: StatusCode, reason: impl ToString) -> Response {
    (status, Json(json!({"error":reason.to_string()}))).into_response()
}

// Spool the upload before taking a node operation. A slow or cancelled client
// must not block workspace shutdown or retain a half-created registration.
async fn upload(state: &DtoState, body: Body) -> Result<File, String> {
    let mut file = tokio::fs::File::from_std(tempfile::tempfile().map_err(text)?);
    let mut stream = body.into_data_stream();
    let mut left = package::MAX_UPLOAD;
    loop {
        let next = tokio::select! {
            _=state.lifetime.cancelled()=>return Err("server stopping".into()),
            part=stream.next()=>part,
        };
        let Some(part) = next else { break };
        let bytes = part.map_err(text)?;
        left = left
            .checked_sub(bytes.len() as u64)
            .ok_or("package exceeds upload limit")?;
        file.write_all(&bytes).await.map_err(text)?;
    }
    file.flush().await.map_err(text)?;
    Ok(file.into_std().await)
}

pub(crate) async fn handle(
    State(state): State<DtoState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Route(action): Route<String>,
    headers: HeaderMap,
    options: Result<Query<Options>, axum::extract::rejection::QueryRejection>,
    body: Body,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .map(|v| v.to_str().unwrap_or("").to_owned())
    };
    if header("x-margatroid-package").as_deref() != Some("1")
        || state
            .ingress
            .evaluate(&config_core::IngressRequest {
                peer,
                origin: header("origin"),
                host: header("host"),
            })
            .is_err()
    {
        return fail(StatusCode::FORBIDDEN, "package request not allowed");
    }
    if state.lifetime.is_cancelled() {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "server stopping");
    }
    let Ok(Query(options)) = options else {
        return fail(StatusCode::BAD_REQUEST, "invalid package parameters");
    };
    // Bind the workspace before receiving a possibly long upload. Never retarget
    // an in-flight import if the same address is deleted and recreated.
    let db = match action.as_str() {
        "export" | "import" => {
            let Some(workspace) = options.workspace.as_deref() else {
                return fail(StatusCode::BAD_REQUEST, "workspace required");
            };
            let Ok(entity) = state.addresses.resolve(workspace) else {
                return fail(StatusCode::NOT_FOUND, "workspace missing");
            };
            match state.workspaces.running_database(entity) {
                Ok(db) => Some(db),
                Err(e) => return fail(StatusCode::CONFLICT, e),
            }
        }
        "inspect" => None,
        _ => return fail(StatusCode::NOT_FOUND, "unknown package operation"),
    };
    let guard = state.lifetime.track();
    let input = match action.as_str() {
        "export" => None,
        "inspect" | "import" => match upload(&state, body).await {
            Ok(f) => Some(f),
            Err(e) => return fail(StatusCode::BAD_REQUEST, e),
        },
        _ => return fail(StatusCode::NOT_FOUND, "unknown package operation"),
    };
    match tokio::task::spawn_blocking(move || {
        let _guard = guard;
        transfer(&state, db, options, input)
    })
    .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, e),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "package worker failed"),
    }
}

fn text(e: impl ToString) -> String {
    e.to_string()
}

// SQLite NOFOLLOW checks every component. macOS commonly exposes its
// temporary root via /var -> /private/var. Resolve only the system prefix,
// before creating the private directory or reading any package paths.
fn inspection_dir(base: &Path) -> std::io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(base.canonicalize()?)
}

fn transfer(
    state: &DtoState,
    db: Option<WorkspaceDatabase>,
    options: Options,
    input: Option<File>,
) -> Result<Response, String> {
    if state.lifetime.is_cancelled() {
        return Err("server stopping".into());
    }
    let roots = state.roots.as_ref().ok_or("no resource roots configured")?;
    match (db, input) {
        (Some(db), None) => export(
            state,
            &db,
            roots,
            options.agent_id.as_deref().ok_or("agent_id required")?,
        ),
        (None, Some(mut file)) => {
            let tmp = inspection_dir(&std::env::temp_dir()).map_err(text)?;
            let (driver, _) = unpack(&mut file, tmp.path(), roots)?;
            Ok(
                Json(json!({"format":"margatroid-agent","version":1,"driver":driver}))
                    .into_response(),
            )
        }
        (Some(db), Some(mut file)) => import(state, &db, roots, options, &mut file),
        _ => Err("missing package".into()),
    }
}

fn resource(roots: &ResourceRoots, kind: &str, locator: &str) -> Result<PathBuf, String> {
    if address::ParsedAddress::parse(locator).map_err(text)?.kind != kind {
        return Err(format!("expected {kind} locator"));
    }
    address::resolve_file(roots.root(kind).map_err(text)?, locator)
        .map_err(|_| format!("missing local resource: {locator}"))
}

// Whitelist portable settings in both directions. Never copy web credentials,
// custom startup calls or the source machine's execution policy.
fn portable(dir: &Path) -> Result<toml::Table, String> {
    let path = dir.join("setting.toml");
    if !path.symlink_metadata().map_err(text)?.is_file() {
        return Err("invalid Agent settings file".into());
    }
    let raw = agent_driver_core::read_initial_settings(&path, 1024 * 1024).map_err(text)?;
    let mut table = raw.parse::<toml::Table>().map_err(|_| "invalid settings")?;
    table.retain(|name, _| {
        matches!(
            name,
            "blocks" | "tools" | "wrappers" | "messages" | "compaction" | "inference"
        )
    });
    for (name, keys) in [
        (
            "inference",
            &["model", "top_p", "temperature", "max_output_tokens", "stop"][..],
        ),
        ("compaction", &["threshold", "keep_messages"][..]),
    ] {
        if let Some(section) = table.get_mut(name) {
            section
                .as_table_mut()
                .ok_or("invalid settings section")?
                .retain(|k, _| keys.contains(&k));
        }
    }
    for (section, kind) in [
        ("messages", "message"),
        ("tools", "tool"),
        ("wrappers", "wrapper"),
    ] {
        if let Some(v) = table.get(section) {
            for locator in v.as_table().ok_or("invalid resource table")?.values() {
                if address::ParsedAddress::parse(locator.as_str().ok_or("invalid locator")?)
                    .map_err(text)?
                    .kind
                    != kind
                {
                    return Err(format!("expected {kind} locator"));
                }
            }
        }
    }
    Ok(table)
}

fn export(
    state: &DtoState,
    db: &WorkspaceDatabase,
    roots: &ResourceRoots,
    id: &str,
) -> Result<Response, String> {
    let record = db.agent_by_id(id).map_err(text)?;
    if record.category != AgentCategory::Normal {
        return Err("only ordinary Agents can be exported".into());
    }
    let _operation = db.try_operation(&record.runtime_name).map_err(text)?;
    db.ensure_startable(id).map_err(text)?;
    if state.addresses.resolve(&record.address()).is_ok() {
        return Err("stop the Agent before exporting".into());
    }
    let dir = db.agent_directory(&record).map_err(text)?;
    let query = address::ResourceQuery {
        resource_type: Some("driver".into()),
        ..Default::default()
    };
    let path = record.tool_path.canonicalize().map_err(text)?;
    let driver = address::query_resources(roots, &query)
        .map_err(text)?
        .into_iter()
        .find(|d| d.path == path)
        .ok_or("install the Driver as a named resource before exporting")?
        .address
        .to_string();
    for suffix in ["-journal", "-wal", "-shm"] {
        if dir
            .join(format!("state.sqlite{suffix}"))
            .try_exists()
            .map_err(text)?
        {
            return Err("close and recover the Agent database before exporting".into());
        }
    }
    let settings = toml::to_string(&portable(&dir)?).map_err(text)?;
    storage_core::validate_package_storage(&dir)?;
    let mut file = tempfile::tempfile().map_err(text)?;
    package::encode(&dir, &driver, &settings, &mut file)?;
    let length = file.metadata().map_err(text)?.len();
    file.rewind().map_err(text)?;
    let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file));
    Response::builder()
        .header("content-type", "application/octet-stream")
        .header("content-length", length)
        .header("cache-control", "no-store")
        .header("content-disposition", "attachment; filename=agent.mga")
        .body(Body::from_stream(stream))
        .map_err(text)
}

fn unpack(file: &mut File, dir: &Path, roots: &ResourceRoots) -> Result<(String, PathBuf), String> {
    let driver = package::decode(file, dir)?;
    let path = resource(roots, "driver", &driver)?;
    tool_resource_core::read_tool(&path).map_err(text)?;
    storage_core::validate_package_storage(dir)?;
    let mut settings = portable(dir)?;
    let defaults =
        agent_driver_core::read_initial_settings(&path.with_file_name("setting.toml"), 1024 * 1024)
            .map_err(text)?;
    let local = defaults
        .parse::<toml::Table>()
        .map_err(|_| "invalid local Driver settings")?;
    for (key, value) in local {
        if key == "initialization" {
            continue;
        }
        if key == "wrappers" {
            settings
                .entry(key)
                .or_insert_with(|| toml::Value::Table(Default::default()))
                .as_table_mut()
                .ok_or("invalid wrappers")?
                .extend(value.as_table().ok_or("invalid local wrappers")?.clone());
        } else {
            settings.entry(key).or_insert(value);
        }
    }
    settings.insert(
        "initialization".into(),
        toml::Value::Table(toml::Table::from_iter([(
            "custom".into(),
            toml::Value::Array(vec![]),
        )])),
    );
    let mut missing = Vec::new();
    for (key, kind) in [
        ("tools", "tool"),
        ("messages", "message"),
        ("wrappers", "wrapper"),
    ] {
        if let Some(section) = settings.get(key) {
            for locator in section.as_table().ok_or("invalid resource table")?.values() {
                let locator = locator.as_str().ok_or("invalid locator")?;
                if resource(roots, kind, locator).is_err() {
                    missing.push(locator)
                }
            }
        }
    }
    if !missing.is_empty() {
        return Err(format!("missing local resources: {}", missing.join(", ")));
    }
    let settings = toml::to_string(&settings).map_err(text)?;
    if settings.len() > 1024 * 1024 {
        return Err("settings too large".into());
    }
    fs::write(dir.join("setting.toml"), settings).map_err(text)?;
    Ok((driver, path))
}

fn import(
    state: &DtoState,
    db: &WorkspaceDatabase,
    roots: &ResourceRoots,
    opts: Options,
    file: &mut File,
) -> Result<Response, String> {
    let node = opts.node_name.ok_or("node_name required")?;
    let relative = opts.path.unwrap_or_else(|| ".".into());
    let meta = db.metadata().map_err(text)?;
    if relative.is_empty()
        || relative.contains('\\')
        || Path::new(&relative)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("invalid subdirectory".into());
    }
    let project = meta.project_root.canonicalize().map_err(text)?;
    let cwd = project.join(&relative).canonicalize().map_err(text)?;
    if !cwd.is_dir() || !cwd.starts_with(&project) {
        return Err("choose a directory inside the workspace".into());
    }
    let operation = db.try_operation(&node).map_err(text)?;
    if db
        .list_agents()
        .map_err(text)?
        .iter()
        .any(|r| r.node_name.as_ref() == Some(&node))
    {
        return Err("node already registered".into());
    }
    let tmp = tempfile::tempdir_in(db.managed_directory()).map_err(text)?;
    let (_, driver) = unpack(file, tmp.path(), roots)?;
    let mut args = json!({"node_name":node,"path":relative});
    if let Some(alias) = &opts.alias {
        args["alias"] = json!(alias)
    }
    let record = db
        .prepare_agent(
            &operation,
            meta.address,
            Some(node.clone()),
            opts.alias,
            driver,
            args,
        )
        .map_err(text)?;
    let dest = db.agent_directory(&record).map_err(text)?;
    if state.lifetime.is_cancelled() || !db.is_accepting() {
        return Err("workspace closing".into());
    }
    fs::rename(tmp.path(), &dest).map_err(text)?;
    let _ = tmp.keep();
    let id = record.id.clone();
    let saved = db.commit_agent(&operation, record).map_err(|e| {
        // An I/O error at commit may leave the outcome uncertain. Only roll
        // back our new directory when the database confirms no registration.
        if !matches!(db.agent_by_id(&id),Err(err) if err.kind==workspace_core::WorkspaceErrorKind::Missing) {
            return format!("import outcome uncertain; check the registration before retrying: {e}");
        }
        if let Err(cleanup) = fs::remove_dir_all(&dest) {
            return format!("{e}; import cleanup failed: {cleanup}");
        }
        text(e)
    })?;
    Ok(Json(json!({"agent_id":saved.id,"node_name":node})).into_response())
}

#[cfg(all(test, unix))]
#[test]
fn inspect_through_macos_style_temp_root_keeps_sqlite_nofollow() {
    let root = tempfile::tempdir().unwrap();
    let physical = root.path().join("private/var/folders/example/T");
    fs::create_dir_all(&physical).unwrap();
    std::os::unix::fs::symlink("private/var", root.path().join("var")).unwrap();
    let tmp = inspection_dir(&root.path().join("var/folders/example/T")).unwrap();
    assert_eq!(tmp.path(), tmp.path().canonicalize().unwrap());
    let storage = storage_core::open_storage(
        &tmp.path().join("state.sqlite"),
        &tmp.path().join("setting.toml"),
        "",
    )
    .unwrap();
    storage_core::close_storage(&storage).unwrap();
    storage_core::validate_package_storage(tmp.path()).unwrap();
}
