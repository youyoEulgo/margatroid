use sekaio::Resource;
use sekaio_runtime_core::RuntimeEventSender;
use lua_runtime_core::*;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Holds the validated configuration for starting and running Lua VMs.
#[derive(Resource)]
pub struct InstalledRuntime {
    pub(crate) config: LuaRuntimeConfig,
}

impl InstalledRuntime {
    pub fn new(config: LuaRuntimeConfig) -> Result<Self, LuaRuntimeError> {
        config.validate()?;
        Ok(Self { config })
    }
}

pub(crate) struct RunContext {
    pub storage: Option<storage_core::AgentStorage>,
    pub execution_task: Option<tool_core::ToolTaskHandle>,
    pub workspace: sekaio::Entity,
    pub services: Option<LuaServices>,
    pub execution_gateway: Option<execution_core::ExecutionGateway>,
    pub root: std::path::PathBuf,
    pub source_address: String,
    pub instance: DriverLuaVmInstance,
    pub program: LuaProgram,
    pub environment: LuaEnvironment,
    pub wake: Arc<Mutex<DriverWakeSlot>>,
    pub ready: DriverReadySender,
    pub ended: oneshot::Sender<Result<(), LuaRuntimeError>>,
    pub cancel: CancellationToken,
    pub events: RuntimeEventSender,
    pub config: LuaRuntimeConfig,
}

pub(crate) struct StartContext {
    pub instance: DriverLuaVmInstance,
    pub ready: oneshot::Receiver<Result<(), LuaRuntimeError>>,
    pub cancel: CancellationToken,
    pub events: RuntimeEventSender,
    pub reply: StartDriverLuaVmReply,
    pub config: LuaRuntimeConfig,
}

pub(crate) struct StopContext {
    pub instance: DriverLuaVmInstance,
    pub ended: oneshot::Receiver<Result<(), LuaRuntimeError>>,
    pub reply: Option<StopDriverLuaVmReply>,
    pub thread: VmThread,
}

#[derive(Clone, Debug)]
pub(crate) struct StartOutput {
    pub instance: DriverLuaVmInstance,
    pub reply: StartDriverLuaVmReply,
}

#[derive(Clone, Debug)]
pub(crate) struct StartError {
    pub instance: Option<DriverLuaVmInstance>,
    pub reply: Option<StartDriverLuaVmReply>,
    pub error: LuaRuntimeError,
    pub cleanup_completed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct StopOutput {
    pub instance: DriverLuaVmInstance,
    pub reply: Option<StopDriverLuaVmReply>,
}

#[derive(Clone, Debug)]
pub(crate) struct StopError {
    pub instance: Option<DriverLuaVmInstance>,
    pub reply: Option<StopDriverLuaVmReply>,
    pub error: LuaRuntimeError,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Indexes VM thread handles and lifecycle flags by start ID.
#[derive(Default, Resource)]
pub struct VmThreads {
    pub(crate) entries: std::collections::BTreeMap<String, VmThread>,
}

#[derive(Clone)]
pub(crate) struct VmThread {
    pub drain_stop: Arc<Mutex<Option<oneshot::Sender<StopContext>>>>,
    joined: tokio::sync::watch::Receiver<Option<Result<(), LuaRuntimeError>>>,
    pub start_settled: Arc<std::sync::atomic::AtomicBool>,
    pub exited: Arc<std::sync::atomic::AtomicBool>,
}
impl VmThread {
    pub fn spawn(
        context: RunContext,
        runtime: &sekaio_async_runtime_core::AsyncRuntimeHandle,
    ) -> Result<Self, LuaRuntimeError> {
        let (finished, mut done) = tokio::sync::watch::channel(false);
        let (complete, joined) = tokio::sync::watch::channel(None);
        let (drain_stop, rejected) = oneshot::channel::<StopContext>();
        let (handoff, handle) = oneshot::channel::<std::thread::JoinHandle<()>>();
        let events = context.events.clone();
        // Reserve supervision before Lua can execute or request anything from the World.
        runtime
            .spawn_named("Lua VM supervisor", async move {
                let Ok(join) = handle.await else { return };
                while !*done.borrow_and_update() {
                    if done.changed().await.is_err() {
                        break;
                    }
                }
                let result = tokio::task::spawn_blocking(move || join.join())
                    .await
                    .map_err(|error| {
                        LuaRuntimeError::new(LuaRuntimeErrorKind::CleanupFailed, error.to_string())
                    })
                    .and_then(|result| {
                        result.map_err(|_| {
                            LuaRuntimeError::new(
                                LuaRuntimeErrorKind::CleanupFailed,
                                "Lua VM thread panicked",
                            )
                        })
                    });
                complete.send_replace(Some(result));
                if let Ok(context) = rejected.await {
                    events.send_event(DriverVmStopResult(crate::handler::stop_vm(context).await));
                }
            })
            .map_err(|error| {
                LuaRuntimeError::new(LuaRuntimeErrorKind::Closed, error.to_string())
            })?;
        let (release, gate) = oneshot::channel();
        let join = std::thread::Builder::new()
            .name(format!("lua-{}", context.instance.start_id))
            .spawn(move || {
                let _finished = ThreadDone(finished);
                if gate.blocking_recv().is_err() {
                    return;
                }
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => tokio::task::LocalSet::new()
                        .block_on(&runtime, crate::handler::run_driver(context)),
                    Err(error) => {
                        let failure = LuaRuntimeError::new(
                            LuaRuntimeErrorKind::EnvironmentFailed,
                            error.to_string(),
                        );
                        if let Some(reply) = lock(&context.ready).take() {
                            let _ = reply.send(Err(failure.clone()));
                        }
                        let _ = context.ended.send(Err(failure.clone()));
                        context.events.send_event(DriverLuaVmExited {
                            instance: context.instance,
                            result: Err(failure),
                        });
                    }
                }
            })
            .map_err(|error| {
                LuaRuntimeError::new(LuaRuntimeErrorKind::EnvironmentFailed, error.to_string())
            })?;
        if let Err(join) = handoff.send(join) {
            // The gated thread cannot have started Lua or requested a World reply.
            drop(release);
            let _ = join.join();
            return Err(LuaRuntimeError::new(
                LuaRuntimeErrorKind::CleanupFailed,
                "VM join supervision lost",
            ));
        }
        release.send(()).map_err(|_| {
            LuaRuntimeError::new(
                LuaRuntimeErrorKind::EnvironmentFailed,
                "VM thread exited before startup",
            )
        })?;
        Ok(Self {
            drain_stop: Arc::new(Mutex::new(Some(drain_stop))),
            joined,
            start_settled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            exited: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }
    pub async fn wait_finished(&self) -> Result<(), LuaRuntimeError> {
        let mut joined = self.joined.clone();
        loop {
            if let Some(result) = joined.borrow_and_update().clone() {
                return result;
            }
            joined.changed().await.map_err(|_| {
                LuaRuntimeError::new(
                    LuaRuntimeErrorKind::CleanupFailed,
                    "VM join supervision lost",
                )
            })?;
        }
    }
}
struct ThreadDone(tokio::sync::watch::Sender<bool>);
impl Drop for ThreadDone {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

/// Returns the VM readiness outcome to the World to settle the start request.
#[derive(Clone, Debug, sekaio::Event)]
pub(crate) struct DriverVmStartResult(pub Result<StartOutput, StartError>);

/// Reports the VM shutdown outcome so the World can finalize cleanup and reply.
#[derive(Clone, Debug, sekaio::Event)]
pub(crate) struct DriverVmStopResult(pub Result<StopOutput, StopError>);

/// Asks the World for the current turn of the Agent that owns the driver VM.
#[derive(Clone, sekaio::Event)]
pub(crate) struct LookupDriverTurn {
    pub instance: DriverLuaVmInstance,
    pub reply: sekaio_async_runtime_core::Reply<Option<String>>,
}
