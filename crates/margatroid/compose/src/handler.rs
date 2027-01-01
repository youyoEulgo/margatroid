use crate::Margatroid;
use crate::{ApplicationOptions, ComposeError, types::ApplicationParts};
use config_core::LogLevel;
use sekaio::{App, World};
use sekaio_runtime_core::WorldEventExt;
use std::sync::Mutex;
use tracing_subscriber::EnvFilter;

pub(crate) fn prepare(options: &ApplicationOptions) -> Result<ApplicationParts, ComposeError> {
    let resource_root = std::fs::canonicalize(&options.resource_root)
        .map_err(|e| ComposeError::new("resources", &options.resource_root, e.to_string()))?;
    if !resource_root.is_dir() {
        return Err(ComposeError::new(
            "resources",
            resource_root,
            "expected a resource directory",
        ));
    }
    let data_root = std::fs::canonicalize(&options.data_root)
        .map_err(|e| ComposeError::new("root", &options.data_root, e.to_string()))?;
    let runner_path = std::fs::canonicalize(&options.runner_path)
        .map_err(|e| ComposeError::new("runner", &options.runner_path, e.to_string()))?;
    if !runner_path.is_file() {
        return Err(ComposeError::new(
            "runner",
            runner_path,
            "runner must be an executable file",
        ));
    }
    let config_path = data_root.join("config.toml");
    let models_path = data_root.join("models.toml");
    let workspace_path = data_root.join("workspaces");
    let config = config_plugin::ConfigPlugin::open(&config_path)
        .map_err(|e| ComposeError::new("config", &config_path, e.to_string()))?;
    let tool_limits = resolve_tool_limits(config.config().tools())
        .map_err(|e| ComposeError::new("config", &config_path, e.to_string()))?;
    let inference = inference_plugin::InferencePlugin::open(&models_path)
        .map_err(|e| ComposeError::new("inference", &models_path, e.to_string()))?;
    let workspace = workspace_core::WorkspaceConfig {
        root: workspace_path,
    };
    Ok(ApplicationParts {
        options: ApplicationOptions {
            resource_root,
            data_root,
            runner_path,
        },
        config,
        tool_limits,
        inference,
        workspace,
    })
}

fn install_tracing(level: LogLevel, filter: Option<&str>) -> Result<(), String> {
    static INSTALLED: Mutex<Option<(LogLevel, Option<String>)>> = Mutex::new(None);
    let mut installed = INSTALLED
        .lock()
        .expect("tracing installation lock poisoned");
    if let Some((previous_level, previous_filter)) = installed.as_ref() {
        if *previous_level == level && previous_filter.as_deref() == filter {
            return Ok(());
        }
        return Err("conflicting process tracing configuration".into());
    }
    let directive = filter.unwrap_or(match level {
        LogLevel::Off => "off",
        LogLevel::Error => "error",
        LogLevel::Warn => "warn",
        LogLevel::Info => "info",
        LogLevel::Debug => "debug",
        LogLevel::Trace => "trace",
    });
    let env_filter =
        EnvFilter::try_new(directive).map_err(|e| format!("invalid log.filter: {e}"))?;
    tracing_subscriber::fmt()
        .compact()
        .with_writer(std::io::stderr)
        .with_env_filter(env_filter)
        .try_init()
        .map_err(|e| format!("cannot install tracing subscriber: {e}"))?;
    *installed = Some((level, filter.map(str::to_owned)));
    Ok(())
}

pub(crate) fn assemble(parts: ApplicationParts) -> Result<Margatroid, ComposeError> {
    let ApplicationParts {
        options,
        config,
        tool_limits,
        inference,
        workspace,
    } = parts;
    install_tracing(config.config().log_level(), config.config().log_filter())
        .map_err(|e| ComposeError::new("config", options.data_root.join("config.toml"), e))?;
    let mut world = World::new();
    world.insert_resource(address::ResourceRoots::new(&options.resource_root));
    let clients = client_core::Clients::default();
    let bindings = dto_plugin::sync_bindings(clients.clone());
    let task_sync = bindings.tasks;
    world.insert_resource(bindings.workspace);
    world.insert_resource(bindings.workspace_binding);
    world.insert_resource(bindings.agent);
    world.insert_resource(bindings.models);
    world.insert_resource(bindings.wrappers);
    world.insert_resource(dto_plugin::TaskSyncInstaller(task_sync.clone()));
    world.insert_resource(clients);
    let bind = config.config().server_bind();
    world.insert_resource(config.into_config());
    world.insert_resource(inference.config_file);
    world.insert_resource(inference.routes);
    world.insert_resource(workspace);
    world.insert_resource(
        lua_runtime_plugin::InstalledRuntime::new(Default::default())
            .map_err(|e| ComposeError::new("lua", "", e.to_string()))?,
    );

    // These services capture the runtime event sender, not the host or its controller.
    let mut app = Margatroid::build_with(world)
        .map_err(|e| ComposeError::new("runtime", "", e.to_string()))?;
    let world = app.world_mut();
    world.insert_resource(inference_plugin::HttpRuntime::new(world));
    bind_tools(
        world,
        tool_plugin::ToolPlugin::new()
            .with_task_observer(task_sync)
            .with_runner_path(options.runner_path)
            .with_limits(tool_limits),
    );
    world.insert_resource(execution_plugin::execution_gateway(world));
    let server = axum_core::AxumHandle::new();
    world.insert_resource(server.clone());
    let routes = dto_plugin::router(world).merge(ui_plugin::router());
    world.insert_resource(axum_plugin::AxumServer::new(bind, routes, &server));
    Ok(app)
}

pub(crate) fn bind_tools(world: &mut World, config: tool_plugin::ToolPlugin) {
    let runtime = tool_plugin::ToolRuntime::new(world.event_sender());
    world.insert_resource(runtime.lua_services());
    world.insert_resource(runtime);
    world.insert_resource(config);
}

/// Finishes workspace tasks and returns the idle database for shutdown.
#[allow(dead_code)]
#[sekaio::async_task()]
enum DrainWorkspaceTask {}

async fn drain_business(app: &mut App) -> Result<axum_core::AxumHandle, ComposeError> {
    use workspace_core::{Workspace, WorkspaceState, WorkspaceUpdateContext, WorkspaceUpdateKind};
    let server = app
        .world()
        .get_resource::<axum_core::AxumHandle>()
        .ok_or_else(|| ComposeError::new("axum", "", "Axum service missing"))?
        .clone();
    server.request_shutdown();
    type DrainReply =
        tokio::sync::oneshot::Receiver<Result<workspace_core::WorkspaceDatabase, String>>;
    let mut pending: Vec<(sekaio::Entity, std::path::PathBuf, DrainReply)> = Vec::new();
    // Run startup if necessary before checking producers and pending event batches.
    app.tick();
    loop {
        for entity in app.world().query_with::<Workspace>().result() {
            if pending.iter().any(|(current, _, _)| *current == entity) {
                continue;
            }
            let workspace = app.world().get_component::<Workspace>(entity).unwrap();
            if workspace.state == WorkspaceState::Deleting
                && !app
                    .world()
                    .contains_component::<crate::types::ApplicationDraining>(entity)
            {
                continue;
            }
            let database = workspace.database.clone();
            database.close_admission();
            let tasks = app
                .world()
                .get_component::<tool_core::ToolTasks>(entity)
                .cloned();
            if let Some(tasks) = &tasks {
                tasks.close_admission();
                for (_, task) in tasks.list() {
                    task.cancel();
                }
            }
            app.world_mut()
                .get_component_mut::<Workspace>(entity)
                .unwrap()
                .set_state(WorkspaceState::Deleting);
            app.world_mut()
                .insert_component(entity, crate::types::ApplicationDraining);
            let (tx, rx) = tokio::sync::oneshot::channel();
            let path = database.path().to_path_buf();
            app.world()
                .get_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>()
                .unwrap()
                .spawn_named("Drain workspace", async move {
                    let mut failure = None;
                    if let Some(tasks) = tasks {
                        for (_, task) in tasks.list() {
                            if let Err(e) = task.finish().await {
                                failure = Some(e.to_string());
                            }
                        }
                    }
                    if failure.is_none() {
                        database.wait_idle().await;
                    }
                    let _ = tx.send(failure.map_or(Ok(database), Err));
                })
                .map_err(|e| ComposeError::new("workspace", &path, e.to_string()))?;
            pending.push((entity, path, rx));
        }
        let mut next = Vec::new();
        for (entity, path, mut receiver) in pending {
            match receiver.try_recv() {
                Ok(Ok(database)) => {
                    if let Some(context) = app
                        .world()
                        .get_resource::<WorkspaceUpdateContext>()
                        .cloned()
                    {
                        context.notify(app.world_mut(), entity, WorkspaceUpdateKind::Closing);
                    }
                    database
                        .close()
                        .map_err(|e| ComposeError::new("workspace", &path, e.to_string()))?;
                    app.world_mut().despawn(entity);
                    if let Some(context) = app
                        .world()
                        .get_resource::<WorkspaceUpdateContext>()
                        .cloned()
                    {
                        context.notify(app.world_mut(), entity, WorkspaceUpdateKind::Removed);
                    }
                }
                Ok(Err(e)) => return Err(ComposeError::new("workspace", path, e)),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    return Err(ComposeError::new("workspace", path, "shutdown reply lost"));
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    next.push((entity, path, receiver))
                }
            }
        }
        pending = next;
        let producers_idle = app
            .world()
            .get_resource::<workspace_core::WorkspacePendingWork>()
            .is_none_or(|work| work.is_idle());
        // An empty event batch is not enough: an admitted producer may still publish work.
        if pending.is_empty()
            && app.world().query_with::<Workspace>().result().is_empty()
            && producers_idle
            && server.is_stopped()
            && app.world().event_snapshot().pending_event_count == 0
        {
            return Ok(server);
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        app.tick();
    }
}

pub(crate) async fn shutdown_application(app: &mut Margatroid) -> Result<(), ComposeError> {
    let server = drain_business(app).await?;
    app.begin_drain();
    loop {
        let joined = app
            .try_join()
            .map_err(|e| ComposeError::new("runtime", "", e.to_string()))?;
        if app.world().event_snapshot().pending_event_count != 0 {
            app.tick();
        } else if joined {
            break;
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }
    server
        .result()
        .unwrap_or(Ok(()))
        .map_err(|e| ComposeError::new("axum", "", e.to_string()))
}

fn resolve_tool_limits(
    config: &config_core::FileToolConfig,
) -> Result<tool_core::ToolExecutionLimits, config_core::ConfigError> {
    config.validate()?;
    let defaults = tool_core::ToolExecutionLimits::default();
    let limits = tool_core::ToolExecutionLimits {
        lua_vm_memory_bytes: config
            .lua_vm_memory_limit
            .unwrap_or(defaults.lua_vm_memory_bytes),
        cache_bytes: config
            .task_output_buffer_window
            .unwrap_or(defaults.cache_bytes),
    };
    limits
        .validate()
        .map_err(|error| config_core::ConfigError::InvalidToolLimit {
            field: "tools",
            reason: error.to_string(),
        })?;
    Ok(limits)
}

#[cfg(test)]
#[test]
fn tracing_reuses_only_matching_configuration_and_honors_filter() {
    assert!(install_tracing(LogLevel::Info, Some("compose=invalid_level")).is_err());
    for _ in 0..2 {
        install_tracing(LogLevel::Off, Some("off,compose=debug")).unwrap();
    }
    assert!(tracing::enabled!(target: "compose", tracing::Level::DEBUG));
    assert!(!tracing::enabled!(target: "compose", tracing::Level::TRACE));
    assert!(!tracing::enabled!(target: "other", tracing::Level::ERROR));
    assert!(install_tracing(LogLevel::Info, Some("off,compose=debug")).is_err());
    assert!(install_tracing(LogLevel::Off, None).is_err());
}

#[cfg(test)]
mod tool_limit_tests {
    use super::*;

    #[test]
    fn omitted_tool_limits_use_runtime_defaults() {
        assert_eq!(
            resolve_tool_limits(&config_core::FileToolConfig::default()).unwrap(),
            tool_core::ToolExecutionLimits::default()
        );
    }

    #[test]
    fn partial_tool_configuration_overrides_only_the_selected_limit() {
        let defaults = tool_core::ToolExecutionLimits::default();
        for (config, expected) in [
            (
                config_core::FileToolConfig {
                    lua_vm_memory_limit: Some(19),
                    ..Default::default()
                },
                tool_core::ToolExecutionLimits {
                    lua_vm_memory_bytes: 19,
                    ..defaults
                },
            ),
            (
                config_core::FileToolConfig {
                    task_output_buffer_window: Some(23),
                    ..Default::default()
                },
                tool_core::ToolExecutionLimits {
                    cache_bytes: 23,
                    ..defaults
                },
            ),
        ] {
            assert_eq!(resolve_tool_limits(&config).unwrap(), expected);
        }
    }

    #[test]
    fn file_budget_overrides_reach_effective_tool_limits() {
        let root = tempfile::tempdir().unwrap();
        let source = "[server]\nbind = '127.0.0.1:0'\n[tools]\nlua_vm_memory_limit = '106B'\ntask_output_buffer_window = '108B'\n";
        let path = root.path().join("config.toml");
        std::fs::write(&path, source).unwrap();
        let config = config_plugin::ConfigPlugin::open(path).unwrap();
        let effective = resolve_tool_limits(config.config().tools()).unwrap();
        assert_eq!(effective.lua_vm_memory_bytes, 106);
        assert_eq!(effective.cache_bytes, 108);
    }

    #[test]
    fn zero_budget_is_configuration_error_before_app_installation() {
        for field in ["lua_vm_memory_limit", "task_output_buffer_window"] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("config.toml");
            std::fs::write(
                &path,
                format!("[server]\nbind = '127.0.0.1:0'\n[tools]\n{field} = '0'\n"),
            )
            .unwrap();
            let error = crate::build_app(ApplicationOptions {
                resource_root: root.path().to_owned(),
                data_root: root.path().to_owned(),
                runner_path: std::env::current_exe().unwrap(),
            })
            .err()
            .expect("must reject invalid budget before creating app");
            assert_eq!(error.domain, "config");
            assert_eq!(error.path, path.canonicalize().unwrap());
        }
    }

    #[test]
    fn programmatic_zero_budget_reports_the_configuration_field() {
        for (config, field) in [
            (
                config_core::FileToolConfig {
                    lua_vm_memory_limit: Some(0),
                    ..Default::default()
                },
                "tools.lua_vm_memory_limit",
            ),
            (
                config_core::FileToolConfig {
                    task_output_buffer_window: Some(0),
                    ..Default::default()
                },
                "tools.task_output_buffer_window",
            ),
        ] {
            assert!(
                matches!(resolve_tool_limits(&config), Err(config_core::ConfigError::InvalidToolLimit { field: actual, .. }) if actual == field)
            );
        }
    }
}

#[cfg(test)]
mod drain_tests {
    use super::*;
    use sekaio::{Schedule, system};
    use std::sync::Arc;
    use std::time::Duration;
    struct Started;
    impl sekaio::Event for Started {}
    struct FollowUp;
    impl sekaio::Event for FollowUp {}

    #[tokio::test]
    async fn shutdown_drains_startup_events_and_next_tick_follow_up() {
        let mut startup = Schedule::new(sekaio_runtime_core::Startup);
        let mut update = Schedule::new(sekaio_runtime_core::Update);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let trace = seen.clone();
        startup.add_system(
            system(move |world: &mut World| {
                trace.lock().unwrap().push("startup");
                world.emit_event(Started);
            })
            .always(),
        );
        startup.add_system(
            system(|_: &mut World| panic!("started event reached startup")).on::<Started>(),
        );
        let trace = seen.clone();
        update.add_system(
            system(move |world: &mut World| {
                trace.lock().unwrap().push("started");
                world.emit_event(FollowUp);
            })
            .on::<Started>(),
        );
        let trace = seen.clone();
        update.add_system(
            system(move |_: &mut World| trace.lock().unwrap().push("follow-up")).on::<FollowUp>(),
        );
        let mut world = World::new();
        let server = axum_core::AxumHandle::new();
        server.complete(Ok(()));
        world.insert_resource(server);
        let mut app = App::from_parts(world, vec![startup, update]);
        tokio::time::timeout(Duration::from_secs(3), drain_business(&mut app))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), ["startup", "started", "follow-up"]);
        assert_eq!(app.world().event_snapshot().pending_event_count, 0);
    }
}
