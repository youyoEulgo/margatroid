use crate::projection;
use agent_core::{AgentUpdateContext, AgentUpdateKind};
use agent_driver_core::{DriverUiBundle, DriverUiState, DriverUiWatch};
use client_core::{ClientFrame, ClientPrepareError, ClientSelector, Clients, SyncContext, SyncKey};
use core_plugin::{Entity, World};
use margatroid_protocol::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};
use storage_core::AgentStorage;
use tool_core::{TaskSnapshotSource, ToolTasks};

type View<T> = Arc<Mutex<(u64, T)>>;
pub(crate) fn state_source<T: Clone + Send + 'static>(
    clients: Clients,
    targets: Arc<[ClientSelector]>,
    key: SyncKey,
    view: &View<T>,
    encode: impl Fn(T) -> Result<Arc<ClientFrame>, ClientPrepareError> + Send + Sync + 'static,
) -> SyncContext<T> {
    let weak = Arc::downgrade(view);
    SyncContext::new(
        clients,
        key,
        targets,
        move || {
            let view = weak.upgrade().ok_or(ClientPrepareError::SourceClosed)?;
            let state = view.lock().unwrap_or_else(|e| e.into_inner());
            Ok((state.0, state.1.clone()))
        },
        encode,
    )
}
pub(crate) fn encoded(message: ServerMessage) -> Result<Arc<ClientFrame>, ClientPrepareError> {
    encode_server_message(&message)
        .map(|text| Arc::new(ClientFrame::Text(text)))
        .map_err(|_| ClientPrepareError::TooLarge)
}
pub(crate) fn update<T: PartialEq + Send + 'static>(
    view: &View<T>,
    context: &SyncContext<T>,
    value: T,
) {
    let mut state = view.lock().unwrap_or_else(|e| e.into_inner());
    if state.1 == value {
        return;
    }
    state.0 += 1;
    state.1 = value;
    let revision = state.0;
    drop(state);
    context.publish(revision);
}
struct TurnView {
    view: View<AgentTurnStateDto>,
    sync: SyncContext<AgentTurnStateDto>,
    sources: AgentSources,
}
#[derive(Default)]
struct AgentSources {
    tasks: Option<TaskSnapshotSource>,
    storage: Option<AgentStorage>,
    ui: Option<DriverUiWatch>,
}
struct AgentViews {
    clients: Clients,
    targets: Arc<[ClientSelector]>,
    view: View<Vec<AgentStateDto>>,
    sync: SyncContext<Vec<AgentStateDto>>,
    turns: Mutex<BTreeMap<Entity, TurnView>>,
}
impl AgentViews {
    fn install_sources(&self, world: &World, owner: Entity) {
        let sources = AgentSources {
            tasks: world
                .get_component::<ToolTasks>(owner)
                .map(ToolTasks::snapshot_source),
            storage: world.get_component::<AgentStorage>(owner).cloned(),
            ui: world
                .get_resource::<crate::types::SyncObservations>()
                .and_then(|state| state.ui.get(&owner))
                .map(|slot| slot.watch.clone()),
        };
        if let Some(turn) = self.turns.lock().unwrap().get_mut(&owner) {
            turn.sources = sources;
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct AgentQueries(Arc<Mutex<Weak<AgentViews>>>);
impl AgentQueries {
    fn views(&self) -> Option<Arc<AgentViews>> {
        self.0.lock().unwrap().upgrade()
    }
    pub(crate) fn agents(&self) -> Vec<AgentStateDto> {
        self.views()
            .map(|state| state.view.lock().unwrap().1.clone())
            .unwrap_or_default()
    }
    pub(crate) fn contains(&self, entity: Entity) -> bool {
        self.views()
            .is_some_and(|state| state.turns.lock().unwrap().contains_key(&entity))
    }
    pub(crate) fn turn(&self, entity: Entity) -> Option<AgentTurnStateDto> {
        let state = self.views()?;
        let turns = state.turns.lock().unwrap();
        Some(turns.get(&entity)?.view.lock().unwrap().1.clone())
    }
    pub(crate) fn tasks(&self, entity: Entity) -> Option<AgentTaskStateDto> {
        let (address, snapshot) = {
            let state = self.views()?;
            let turns = state.turns.lock().unwrap();
            let turn = turns.get(&entity)?;
            let address = turn.view.lock().unwrap().1.address.clone();
            (address, turn.sources.tasks.clone()?)
        };
        let (_, tasks) = snapshot()?;
        Some(projection::tasks(address, tasks))
    }
    pub(crate) fn storage(&self, entity: Entity) -> Option<AgentStorage> {
        let state = self.views()?;
        let turns = state.turns.lock().unwrap();
        turns.get(&entity)?.sources.storage.clone()
    }
    pub(crate) fn ui(
        &self,
        entity: Entity,
    ) -> Result<Option<Arc<DriverUiBundle>>, ProtocolErrorDto> {
        let missing = || ProtocolErrorDto::new("AgentMissing", "Agent is not active");
        let state = self.views().ok_or_else(missing)?;
        let turns = state.turns.lock().unwrap();
        let turn = turns.get(&entity).ok_or_else(missing)?;
        crate::ui::agent_ui(
            turn.sources
                .ui
                .as_ref()
                .map_or(DriverUiState::Initializing, DriverUiWatch::state),
        )
    }
}
impl Drop for AgentViews {
    fn drop(&mut self) {
        self.sync.close();
        for value in self
            .turns
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            value.sync.close();
        }
    }
}

fn replace_changed<T: PartialEq>(slot: &mut T, value: T) -> bool {
    if *slot == value {
        return false;
    }
    *slot = value;
    true
}

pub fn agent_sync_context(clients: Clients) -> AgentUpdateContext {
    let targets = crate::sync_selectors();
    let view = Arc::new(Mutex::new((0, Vec::<AgentStateDto>::new())));
    let sync = state_source(
        clients.clone(),
        targets.clone(),
        SyncKey {
            topic: "agent.sync".into(),
            object: "all".into(),
        },
        &view,
        |agents| encoded(ServerMessage::AgentSync { agents }),
    );
    let state = Arc::new(AgentViews {
        clients,
        targets,
        view,
        sync,
        turns: Mutex::default(),
    });
    let public = state.clone();
    AgentUpdateContext::new(
        move |world, owner, kind| {
            if let Some(dto) = world.get_resource::<crate::types::DtoState>() {
                *dto.agents.0.lock().unwrap() = Arc::downgrade(&state);
            }
            update(&state.view, &state.sync, projection::agents(world));
            {
                let mut turns = state.turns.lock().unwrap();
                if let Some(turn) = projection::turn(world, owner) {
                    if let Some(current) = turns.get_mut(&owner) {
                        if matches!(kind, AgentUpdateKind::SourcesClosing) {
                            current.sources = AgentSources::default();
                        }
                        update(&current.view, &current.sync, turn);
                    } else {
                        let key = SyncKey {
                            topic: "agent.turn.sync".into(),
                            object: turn.address.clone(),
                        };
                        let view = Arc::new(Mutex::new((0, turn)));
                        let sync = state_source(
                            state.clients.clone(),
                            state.targets.clone(),
                            key,
                            &view,
                            |value: AgentTurnStateDto| {
                                encoded(ServerMessage::AgentTurnSync {
                                    address: value.address,
                                    turn: value.turn,
                                })
                            },
                        );
                        turns.insert(
                            owner,
                            TurnView {
                                view,
                                sync,
                                sources: AgentSources::default(),
                            },
                        );
                    }
                } else if let Some(old) = turns.remove(&owner) {
                    old.sync.close();
                }
            }
            match kind {
                AgentUpdateKind::Changed => vec![],
                AgentUpdateKind::Installed => {
                    state.install_sources(world, owner);
                    if let Some(tasks) = world.get_component::<ToolTasks>(owner)
                        && let Some(address) = crate::projection::address(world, owner)
                        && let Some(binding) = world.get_resource::<crate::TaskSyncInstaller>()
                    {
                        (binding.0)(owner, address, tasks);
                    }
                    let callback = resource_sync_bindings(
                        world
                            .get_resource::<AgentUpdateContext>()
                            .expect("Agent probes required")
                            .clone(),
                    );
                    if let Some(tools) = world.get_component_mut::<tool_resource_core::Tools>(owner)
                    {
                        let callback = callback.for_owner(owner);
                        tools.observe(move |v| callback(v));
                    }
                    vec![]
                }
                AgentUpdateKind::SourcesInstalled { ui_path } => {
                    let mut waits = crate::ui::refresh_ui_watch(world, owner, ui_path);
                    state.install_sources(world, owner);
                    waits.extend(crate::records::refresh_record_watch(world, owner));
                    waits.extend(crate::settings::refresh_settings_watch(world, owner));
                    waits
                }
                AgentUpdateKind::SourcesClosing | AgentUpdateKind::Removed => {
                    let mut waits = crate::ui::stop_ui_watch(world, owner);
                    waits.extend(crate::records::stop_record_watch(world, owner));
                    waits.extend(crate::settings::stop_settings_watch(world, owner));
                    waits
                }
            }
        },
        move |owner, value| {
            let turns = public.turns.lock().unwrap();
            let Some(turn) = turns.get(&owner) else {
                return;
            };
            let address = turn.view.lock().unwrap().1.address.clone();
            drop(turns);
            let mut view = public.view.lock().unwrap();
            let Some(row) = view.1.iter_mut().find(|row| row.address == address) else {
                return;
            };
            let notify = |message| match encoded(message) {
                Ok(frame) => public.clients.send_ordered(&public.targets, frame),
                Err(_) => tracing::warn!("failed to encode Agent notification"),
            };
            let changed = match value {
                agent_core::AgentPublicUpdate::DriverState(value) => {
                    replace_changed(&mut row.driver_state, value)
                }
                agent_core::AgentPublicUpdate::Notification(value) => {
                    drop(view);
                    return notify(ServerMessage::AgentDriverNotify { address, value });
                }
                agent_core::AgentPublicUpdate::MemoryChanged(revision) => {
                    drop(view);
                    return notify(ServerMessage::AgentBlockSync { address, revision });
                }
                agent_core::AgentPublicUpdate::Tools(tools) => replace_changed(
                    &mut row.tools,
                    tools
                        .into_iter()
                        .map(|tool| AgentToolDto {
                            alias: tool.alias,
                            description: tool.description.clone(),
                            input_schema: tool.input_schema.clone(),
                            script_path: tool.script_path.to_string_lossy().into_owned(),
                            owner_task_id: tool.owner_task_id,
                            binding: tool.binding,
                        })
                        .collect(),
                ),
                agent_core::AgentPublicUpdate::Sandboxes(values) => replace_changed(
                    &mut row.sandboxes,
                    values
                        .into_iter()
                        .map(|(alias, path)| AgentSandboxDto {
                            alias,
                            path: path.to_string_lossy().into_owned(),
                        })
                        .collect(),
                ),
                agent_core::AgentPublicUpdate::Sandbox(value) => {
                    replace_changed(&mut row.sandbox, value)
                }
                agent_core::AgentPublicUpdate::Model(value) => replace_changed(
                    &mut row.model,
                    value.map(|model| AgentModelDto {
                        id: model.id,
                        model: model.model,
                        provider: model.provider,
                        api_type: model.api_type,
                        context_window_tokens: model.context_window_tokens,
                        thinking: model.thinking,
                        reasoning_effort: model.reasoning_effort,
                    }),
                ),
            };
            if !changed {
                return;
            }
            view.0 += 1;
            let revision = view.0;
            drop(view);
            public.sync.publish(revision);
        },
    )
}
pub(crate) fn initialize_agent_sources(world: &mut World) {
    let context = world.get_resource::<AgentUpdateContext>().unwrap().clone();
    for owner in world.query_with::<agent_core::Agent>().result() {
        let waits = context.notify(world, owner, AgentUpdateKind::Installed);
        assert!(waits.is_empty());
    }
}
pub(crate) fn get_or_create_agent_context(world: &mut World) -> AgentUpdateContext {
    if let Some(context) = world.get_resource::<AgentUpdateContext>() {
        return context.clone();
    }
    let context = agent_sync_context(
        world
            .get_resource::<Clients>()
            .expect("Clients required")
            .clone(),
    );
    world.insert_resource(context.clone());
    context
}
pub type ToolChangeObserver =
    Arc<dyn Fn(Vec<(String, tool_resource_core::ToolEntry)>) + Send + Sync>;
#[derive(Clone)]
pub struct ToolObserverFactory {
    bind: Arc<dyn Fn(Entity) -> ToolChangeObserver + Send + Sync>,
}
impl ToolObserverFactory {
    pub fn for_owner(&self, owner: Entity) -> ToolChangeObserver {
        (self.bind)(owner)
    }
}
pub fn resource_sync_bindings(context: AgentUpdateContext) -> ToolObserverFactory {
    ToolObserverFactory {
        bind: Arc::new(move |owner| {
            let context = context.scoped(owner);
            Arc::new(
                move |values: Vec<(String, tool_resource_core::ToolEntry)>| {
                    context.update_public(
                        owner,
                        agent_core::AgentPublicUpdate::Tools(
                            values
                                .into_iter()
                                .map(|(alias, entry)| agent_core::PublicToolInfo {
                                    alias,
                                    description: entry.description,
                                    input_schema: entry.input_schema,
                                    script_path: entry.script_path,
                                    owner_task_id: entry.owner_task_id,
                                    binding: entry.binding,
                                })
                                .collect(),
                        ),
                    );
                },
            )
        }),
    }
}
pub fn sandbox_sync_binding(
    context: AgentUpdateContext,
) -> sandbox_resource_core::SandboxObserverFactory {
    sandbox_resource_core::SandboxObserverFactory::new(move |owner| {
        let list = context.scoped(owner);
        let selection = list.clone();
        (
            Arc::new(move |values| {
                list.update_public(owner, agent_core::AgentPublicUpdate::Sandboxes(values))
            }),
            Arc::new(move |value| {
                selection.update_public(owner, agent_core::AgentPublicUpdate::Sandbox(value))
            }),
        )
    })
}
pub fn model_sync_binding(context: AgentUpdateContext) -> inference_core::ModelObserverFactory {
    inference_core::ModelObserverFactory::new(move |owner| {
        let context = context.scoped(owner);
        Arc::new(move |value: Option<inference_core::PublicModelInfo>| {
            context.update_public(
                owner,
                agent_core::AgentPublicUpdate::Model(value.map(|model| {
                    agent_core::PublicModelInfo {
                        id: model.id,
                        model: model.model,
                        provider: model.provider,
                        api_type: model.api_type,
                        context_window_tokens: model.context_window_tokens,
                        thinking: model.thinking,
                        reasoning_effort: model.reasoning_effort,
                    }
                })),
            )
        })
    })
}
pub(crate) fn install_resource_bindings(world: &mut World, context: AgentUpdateContext) {
    if !world.contains_resource::<inference_core::ModelObserverFactory>() {
        world.insert_resource(model_sync_binding(context.clone()));
    }
    if !world.contains_resource::<sandbox_resource_core::SandboxObserverFactory>() {
        world.insert_resource(sandbox_sync_binding(context));
    }
}

#[derive(Clone, PartialEq)]
struct ModelFileSnapshot {
    content: Option<String>,
    error: Option<ProtocolErrorDto>,
}
struct ModelConfigSource {
    file: inference_core::ModelConfigFile,
    view: View<ModelFileSnapshot>,
    sync: SyncContext<ModelFileSnapshot>,
    operations: tokio::sync::Mutex<()>,
    world: app_runtime_plugin::RuntimeEventSender,
    lifetime: axum_plugin::AxumLifetime,
}
impl Drop for ModelConfigSource {
    fn drop(&mut self) {
        self.sync.close();
    }
}
#[derive(Clone)]
pub(crate) struct ModelConfigView(Arc<ModelConfigSource>);
impl core_plugin::Resource for ModelConfigView {}
impl ModelConfigView {
    async fn refresh_locked(&self) -> Result<String, ProtocolErrorDto> {
        let read = self
            .0
            .file
            .read()
            .await
            .map_err(|e| ProtocolErrorDto::new(format!("{:?}", e.kind), e.message));
        let snapshot = match &read {
            Ok(content) => ModelFileSnapshot {
                content: Some(content.clone()),
                error: None,
            },
            Err(e) => ModelFileSnapshot {
                content: None,
                error: Some(e.clone()),
            },
        };
        {
            let routes = self.0.file.load().await.unwrap_or_default();
            let (reply, rx) = async_runtime_plugin::Reply::channel();
            self.0
                .world
                .send_event(crate::types::ModelRoutesLoaded { routes, reply });
            tokio::select! {_=self.0.lifetime.cancelled()=>return Err(ProtocolErrorDto::new("Closed","model configuration service stopped")),result=rx=>{result.map_err(|_|ProtocolErrorDto::new("Closed","model configuration projection reply was lost"))?;}}
        }
        update(&self.0.view, &self.0.sync, snapshot);
        read
    }
    pub(crate) async fn read(&self) -> Result<String, ProtocolErrorDto> {
        let _gate = self.0.operations.lock().await;
        self.refresh_locked().await
    }
    pub(crate) async fn replace(&self, content: String) -> Result<(), ProtocolErrorDto> {
        let _gate = self.0.operations.lock().await;
        self.0
            .file
            .replace(content)
            .await
            .map_err(|e| ProtocolErrorDto::new(format!("{:?}", e.kind), e.message))?;
        self.refresh_locked().await.map(|_| ())
    }
}
pub(crate) fn install_model_config_monitor(world: &mut World) {
    use app_runtime_plugin::WorldEventExt;
    use async_runtime_plugin::AsyncRuntimeHandle;
    let Some(file) = world
        .get_resource::<inference_core::ModelConfigFile>()
        .cloned()
    else {
        return;
    };
    let state = world
        .get_resource::<crate::types::DtoState>()
        .unwrap()
        .clone();
    let view = Arc::new(Mutex::new((
        0,
        ModelFileSnapshot {
            content: None,
            error: None,
        },
    )));
    let targets = crate::sync_selectors();
    let sync = state_source(
        state.clients.clone(),
        targets,
        SyncKey {
            topic: "model.config.sync".into(),
            object: "file".into(),
        },
        &view,
        |snapshot| {
            encoded(ServerMessage::ModelConfigSync {
                content: snapshot.content,
                error: snapshot.error,
            })
        },
    );
    let source = ModelConfigView(Arc::new(ModelConfigSource {
        file,
        view,
        sync,
        operations: tokio::sync::Mutex::new(()),
        world: world.event_sender(),
        lifetime: state.lifetime.clone(),
    }));
    world.insert_resource(source.clone());
    let guard = state.lifetime.track();
    if let Err(error) = world
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            let _guard = guard;
            let result = tokio::spawn(watch_model_config(source)).await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(reason=%error, "model configuration monitor stopped")
                }
                Err(error) => {
                    tracing::warn!(reason=%error, "model configuration monitor stopped")
                }
            }
        })
    {
        world.remove_resource::<ModelConfigView>();
        tracing::warn!(%error, "model configuration monitor submission rejected");
    }
}
async fn watch_model_config(source: ModelConfigView) -> Result<(), String> {
    use notify::{EventKind, RecursiveMode, Watcher};
    use std::sync::atomic::{AtomicBool, Ordering};
    let dirty = Arc::new(AtomicBool::new(true));
    let notify = Arc::new(tokio::sync::Notify::new());
    let changed = dirty.clone();
    let wake = notify.clone();
    let path = source.0.file.path().to_path_buf();
    let parent = path
        .parent()
        .ok_or("model configuration parent missing")?
        .to_path_buf();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.map_or(true, |e| {
            !matches!(e.kind, EventKind::Access(_))
                && e.paths.iter().any(|candidate| candidate == &path)
        }) {
            changed.store(true, Ordering::Release);
            wake.notify_one();
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(&parent, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    loop {
        while !dirty.swap(false, Ordering::AcqRel) {
            tokio::select! {_=source.0.lifetime.cancelled()=>return Ok(()),_=notify.notified()=>{}}
        }
        if source.0.lifetime.is_cancelled() {
            return Ok(());
        }
        let _ = source.read().await;
    }
}
