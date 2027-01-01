//! Assemble the server from validated paths and configuration, then drain it on shutdown.
mod error;
mod handler;
mod types;

pub use error::ComposeError;
pub use tool_plugin::runner_main;
pub use types::ApplicationOptions;

sekaio::compose! {
    /// Server frame plan. Use `build_app` to inject validated paths and service bindings.
    pub Margatroid {
        runtime { Runtime::default(), AsyncRuntime }
        resources {
            wrapper_resource_plugin::WrapperImportConfig::default(),
            inference_plugin::input_preparation(),
            tool_plugin::ExecutionBindings::default(),
            lua_runtime_plugin::VmThreads::default(),
            workspace_core::WorkspacePendingWork::default(),
        }
        schedules {
            Startup {
                axum_plugin::start_axum_system,
                workspace_plugin::load_workspace_system,
            }
            PreUpdate {
                tool_plugin::service_system,
                tool_plugin::host_requests,
                dto_plugin::workspace_root_system,
                dto_plugin::model_routes_system,
                dto_plugin::abort_control_system,
            }
            Update {
                axum_plugin::axum_result_system,
                client_plugin::client_registration_system,
                client_plugin::client_disconnect_system,
                tool_resource_plugin::tool_resource_system,
                wrapper_resource_plugin::wrapper_resource_system,
                inference_plugin::inference_system,
                tool_plugin::tool_execute_system,
                storage_plugin::storage_system,
                lua_runtime_plugin::stop_driver_lua_vm_system,
                lua_runtime_plugin::start_driver_lua_vm_system,
                lua_runtime_plugin::driver_lua_vm_exit_system,
                lua_runtime_plugin::lookup_driver_turn_system,
                execution_plugin::execution_system,
                execution_plugin::finish_system,
                agent_plugin::agent_close_system,
                agent_plugin::stop_agent_system,
                agent_plugin::start_agent_system,
                workspace_plugin::create_workspace_system,
                workspace_plugin::start_workspace_system,
                workspace_plugin::delete_workspace_system,
                workspace_plugin::start_agent_system,
                workspace_plugin::upgrade_database_system,
                workspace_plugin::archive_agent_system,
            }
        }
    }
}

pub fn build_app(options: ApplicationOptions) -> Result<Margatroid, ComposeError> {
    handler::assemble(handler::prepare(&options)?)
}

pub async fn shutdown_app(app: &mut Margatroid) -> Result<(), ComposeError> {
    handler::shutdown_application(app).await
}

sekaio::compose! {
    /// Isolated tool runner for host integration without the HTTP server.
    pub ToolHost {
        runtime { Runtime::default(), AsyncRuntime }
        resources { tool_plugin::ExecutionBindings::default() }
        schedules {
            PreUpdate { tool_plugin::service_system, tool_plugin::host_requests }
            Update { tool_plugin::tool_execute_system }
        }
    }
}

pub fn build_tool_host(runner: std::path::PathBuf) -> Result<ToolHost, ComposeError> {
    let mut host =
        ToolHost::try_build().map_err(|e| ComposeError::new("runtime", "", e.to_string()))?;
    handler::bind_tools(
        host.world_mut(),
        tool_plugin::ToolPlugin::new().with_runner_path(runner),
    );
    Ok(host)
}
