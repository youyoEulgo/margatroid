#![allow(dead_code)]
use address::{Address, WorldAddressExt};
use agent_core::{Agent, StopAgent};
use sekaio_runtime_core::WorldEventExt;
use compose::{ApplicationOptions, Margatroid as App, build_app};
use sekaio::{Entity, World};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use storage_core::{AgentStorage, StorageOperation, StorageValue};
use tokio::sync::oneshot;
use tool_core::{ToolExecuteRequest, ToolExecuteResponse, ToolTaskHandle, ToolTasks};
use workspace_core::{CreateWorkspace, Workspace};

pub const DRIVER: &str = r#"
function configure() return {timeout_ms=0} end
function execute(args)
 local context=margatroid.context
 assert(context.temp_dir==nil and context.data_dir==nil)
 assert(not pcall(function()margatroid:create_agent({owner='forged',node_name='invalid'})end))
 local agent=margatroid:create_agent({node_name=args.node_name,alias=args.alias,project_root=context.project_root,config_path=args.config_path or context.resource_dir..'/setting.toml',ui_path=args.ui_path or context.resource_dir..'/ui'})
 local function user(content)
  return margatroid.message:user(content)
 end
 assert(type(margatroid.agent:data_dir(agent.address))=='string')
 assert(not pcall(function()margatroid.agent:data_dir()end))
 local exc=margatroid.execution
 agent:run(exc.block:create('saved'))
 assert(not pcall(function() exc.block:create('invalid',{temporary=true}) end))
 agent:run(exc.block:create('visits'))
 local previous=agent:run(exc.message:eval(margatroid.message:expression('visits')))
 agent:run(exc.block:append('visits',user(tostring(previous:len()+1))))
 agent:run(exc.driver:ready())
 if args.append then agent:run(exc.block:append('saved',user(args.append))) end
 if args.model then
  agent:run(exc.inference:set_model({model='offline'}))
  local model=margatroid.agent:info(agent.address).model
  assert(model.id=='offline' and model.context_window_tokens==128000)
 end
 margatroid.task:return_result(agent.address)
 margatroid.task:receive()
end
"#;

pub fn write(root: &Path, name: impl AsRef<Path>, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
#[path = "common/runner.rs"]
mod runner_path;
use runner_path::runner;
pub fn drive<T>(app: &mut App, rx: &mut oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        app.tick();
        match rx.try_recv() {
            Ok(value) => return value,
            Err(oneshot::error::TryRecvError::Empty) => {}
            Err(e) => panic!("reply closed: {e}"),
        };
        assert!(Instant::now() < deadline, "operation timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub fn until(app: &mut App, predicate: impl Fn(&World) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !predicate(app.world()) {
        app.tick();
        assert!(Instant::now() < deadline, "lifecycle timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub struct Harness {
    pub app: App,
    pub root: tempfile::TempDir,
    pub workspace: Entity,
}
impl Harness {
    pub fn open() -> Self {
        Self::with_runner(runner())
    }
    pub fn with_runner(runner_path: PathBuf) -> Self {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "config.toml", "[server]\nbind='127.0.0.1:0'\n");
        write(
            root.path(),
            "models.toml",
            "[[models]]\nid='offline'\nmodel='unused'\nprovider='openai'\napi_type='chat_completions'\nbase_url='http://127.0.0.1:1/v1'\napi_key='unused'\ncontext_window='128k'\n",
        );
        for directory in [
            "project",
            "workspaces",
            "tools",
            "prompts",
            "wrappers",
            "skills",
        ] {
            std::fs::create_dir_all(root.path().join(directory)).unwrap();
        }
        let mut app = build_app(ApplicationOptions {
            resource_root: root.path().into(),
            data_root: root.path().into(),
            runner_path,
        })
        .unwrap();
        let (tx, mut rx) = oneshot::channel();
        app.world().send_event(CreateWorkspace {
            address: "/demo".into(),
            alias: "Demo".into(),
            project_root: root.path().join("project"),
            reply: Arc::new(Mutex::new(Some(tx))),
        });
        let workspace = drive(&mut app, &mut rx).unwrap();
        Self {
            app,
            root,
            workspace,
        }
    }
    pub fn driver(&self, name: &str, program: &str) -> PathBuf {
        let folder = PathBuf::from(format!("tools/probe/{name}/dev"));
        write(
            self.root.path(),
            folder.join("description.md"),
            "Agent lifecycle driver",
        );
        write(
            self.root.path(),
            folder.join("input.schema.json"),
            "{\"type\":\"object\"}",
        );
        write(self.root.path(), folder.join("main.lua"), program);
        write(
            self.root.path(),
            folder.join("setting.toml"),
            "label='initial'\n",
        );
        write(
            self.root.path(),
            folder.join("ui/index.html"),
            "<main>driver-ui</main>",
        );
        self.root.path().join(folder).join("main.lua")
    }
    pub fn execute(
        &mut self,
        parent: Entity,
        path: &Path,
        arguments: Value,
    ) -> Result<ToolExecuteResponse, tool_core::ToolError> {
        let (tx, mut rx) = oneshot::channel();
        self.app.world().send_event(ToolExecuteRequest::Path {
            initiator: parent,
            path: path.into(),
            arguments,
            reply: Arc::new(Mutex::new(Some(tx))),
        });
        drive(&mut self.app, &mut rx)
    }
    pub fn start(&mut self, parent: Entity, path: &Path, arguments: Value) -> Entity {
        let response = self.execute(parent, path, arguments).unwrap();
        assert!(!response.failed, "{response:?}");
        let address = response.content;
        let entity = self.app.world().entity_by_address(&address).unwrap();
        until(&mut self.app, |world| {
            world
                .get_component::<Agent>(entity)
                .is_some_and(|a| a.state() == agent_core::AgentState::Running)
        });
        entity
    }
    pub fn task(&self, agent: Entity) -> ToolTaskHandle {
        let agent = self.app.world().get_component::<Agent>(agent).unwrap();
        self.app
            .world()
            .get_component::<ToolTasks>(agent.parent())
            .unwrap()
            .get(agent.task_id())
            .unwrap()
    }
    pub fn stop(&mut self, agent: Entity) {
        let (tx, mut rx) = oneshot::channel();
        self.app.world().send_event(StopAgent {
            entity: agent,
            reply: Arc::new(Mutex::new(Some(tx))),
        });
        drive(&mut self.app, &mut rx).unwrap();
    }
    pub fn finish(&mut self, task: ToolTaskHandle) {
        self.run(async move { task.finish().await }).unwrap();
    }
    pub fn run<T: Send + 'static>(
        &mut self,
        request: impl Future<Output = T> + Send + 'static,
    ) -> T {
        let (tx, mut rx) = oneshot::channel();
        self.app
            .world()
            .get_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>()
            .unwrap()
            .spawn(async move {
                let _ = tx.send(request.await);
            })
            .unwrap();
        drive(&mut self.app, &mut rx)
    }
    pub fn config(&self, agent: Entity) -> toml::Table {
        let storage = self
            .app
            .world()
            .get_component::<AgentStorage>(agent)
            .unwrap();
        let StorageValue::Config(value) =
            storage_core::execute_storage(storage, StorageOperation::ReadConfig).unwrap()
        else {
            panic!("unexpected storage reply")
        };
        value
    }
    pub fn close(mut self) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(compose::shutdown_app(&mut self.app)).unwrap();
    }
}
fn nested_creators_own_actual_task_identity_and_close_descendants(runner: PathBuf) {
    let mut h = Harness::with_runner(runner);
    let path = h.driver(
        "shared",
        &DRIVER.replace(
            "agent:run(exc.driver:ready())",
            "agent:run(exc.driver:ready())\n margatroid:log('warn',agent.address,{attempt=2,total=5})",
        ),
    );
    let parent = h.start(
        h.workspace,
        &path,
        json!({"node_name":"parent","append":"parent-data","model":true}),
    );
    let child = h.start(
        parent,
        &path,
        json!({"node_name":"child","append":"child-data"}),
    );
    let parent_agent = h.app.world().get_component::<Agent>(parent).unwrap();
    assert_eq!(parent_agent.parent(), h.workspace);
    let child_agent = h.app.world().get_component::<Agent>(child).unwrap();
    assert_eq!(child_agent.parent(), parent);
    let task = child_agent.task_id().to_owned();
    for (entity, address) in [(parent, "/demo/parent"), (child, "/demo/parent/child")] {
        let storage = h.app.world().get_component::<AgentStorage>(entity).unwrap();
        let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
        let own: Vec<_> = logs
            .iter()
            .filter(|r| r.record.message.starts_with("/demo/"))
            .collect();
        assert_eq!(own.len(), 1);
        let record = &own[0].record;
        assert_eq!(record.message, address);
        assert_eq!(record.level, storage_core::AgentLogLevel::Warn);
        assert_eq!(record.source, storage_core::AgentLogSource::Driver);
        assert_eq!(record.context_json.as_ref().unwrap()["agent"], address);
        assert_eq!(record.details_json.as_ref().unwrap()["attempt"], 2);
    }
    assert!(
        h.app
            .world()
            .get_component::<ToolTasks>(parent)
            .unwrap()
            .get(&task)
            .is_ok()
    );
    assert_eq!(
        h.app
            .world()
            .get_component::<Address>(child)
            .unwrap()
            .as_str(),
        "/demo/parent/child"
    );
    let database = h
        .app
        .world()
        .get_component::<Workspace>(h.workspace)
        .unwrap()
        .database
        .clone();
    assert_eq!(
        database.agent_by_node("child").unwrap().parent_node,
        "/demo/parent"
    );
    let parent_task = h.task(parent);
    let child_task = h.task(child);
    h.stop(parent);
    assert!(!h.app.world().is_alive(child));
    assert!(parent_task.is_cleanup_complete());
    assert!(child_task.is_cleanup_complete());
    assert!(database.agent_by_node("parent").is_ok());
    assert!(database.agent_by_node("child").is_ok());
    h.close();
}
fn same_task_closes_all_created_agents(runner: PathBuf) {
    let mut h = Harness::with_runner(runner);
    let path=h.driver("siblings",r#"
function configure()return{api_version=42,timeout_ms=0}end
function execute(args)
 local context=margatroid.context
 local addresses={}
 for _,name in ipairs({'alpha','beta'})do
  local a=margatroid:create_agent({node_name=name,project_root=context.project_root,config_path=context.resource_dir..'/setting.toml',ui_path=context.resource_dir..'/ui'})
  local ready,err=pcall(a.run,a,margatroid.execution.driver:ready())
  if name=='alpha' then assert(ready and err==true)
  else assert(not ready and err.kind=='Unavailable') end
  addresses[#addresses+1]=a.address
 end
 margatroid:log('error','shared diagnostic')
 margatroid.task:return_result(addresses)
 margatroid.task:receive()
end
"#);
    let reply = h.execute(h.workspace, &path, json!({})).unwrap();
    assert!(!reply.failed);
    let addresses: Vec<String> = serde_json::from_str(&reply.content).unwrap();
    assert_eq!(addresses.len(), 2);
    let alpha = h.app.world().entity_by_address(&addresses[0]).unwrap();
    let beta = h.app.world().entity_by_address(&addresses[1]).unwrap();
    // The shared Lua task cannot select between two bindings. Address beta explicitly.
    assert_eq!(
        h.app.world().get_component::<Agent>(beta).unwrap().state(),
        agent_core::AgentState::Starting
    );
    let gateway = h
        .app
        .world()
        .get_resource::<execution_core::ExecutionGateway>()
        .unwrap()
        .clone();
    let source = execution_core::ExecutionSource::Entity {
        entity: h.workspace,
        address: "/demo".into(),
        instance: Some(h.task(beta).execution_id().to_owned()),
    };
    h.run(async move {
        gateway
            .host(
                source,
                beta,
                Default::default(),
                execution_core::HostAction::Ready,
            )
            .await
    })
    .unwrap();
    for entity in [alpha, beta] {
        assert_eq!(
            h.app
                .world()
                .get_component::<Agent>(entity)
                .unwrap()
                .state(),
            agent_core::AgentState::Running
        );
        let storage = h.app.world().get_component::<AgentStorage>(entity).unwrap();
        let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
        assert_eq!(
            logs.iter().filter(|entry| {
                let warning = &entry.record;
                warning.level == storage_core::AgentLogLevel::Warn
                    && warning.source == storage_core::AgentLogSource::Driver
                    && warning.stage == "configure"
                    && warning.message.contains("api_version = 42")
            }).count(),
            1
        );
        assert_eq!(
            logs.iter()
                .filter(|r| r.record.message == "shared diagnostic"
                    && r.record.source == storage_core::AgentLogSource::Driver)
                .count(),
            1
        );
    }
    assert_eq!(
        h.app
            .world()
            .get_component::<Agent>(alpha)
            .unwrap()
            .task_id(),
        h.app
            .world()
            .get_component::<Agent>(beta)
            .unwrap()
            .task_id()
    );
    h.stop(alpha);
    assert!(!h.app.world().is_alive(beta));
    h.close();
}
fn block_transactions_are_lazy_and_atomic(runner: PathBuf) {
    let mut h = Harness::with_runner(runner);
    let path = h.driver(
        "atomic",
        r#"
function configure() return {timeout_ms=0} end
function execute(args)
    local c = margatroid.context
    local agent = margatroid:create_agent({node_name=args.node_name, project_root=c.project_root,
        config_path=c.resource_dir..'/setting.toml', ui_path=c.resource_dir..'/ui'})
    local exc, msg = margatroid.execution, margatroid.message
    local recent = msg:expression('recent')
    local row=msg:user('original')
    local single=msg:sequence({row})
    assert(single:len()==1 and single[-1]:content()=='original')
    assert(single:to_table()[1].content==row:to_table().content)
    assert(not pcall(function() single:content() end) and not pcall(function() row:len() end))
    assert((msg:system('s') + single + row):slice(1,2):len()==1)
    assert(msg:sequence({}):empty() and (row+row):len()==2)
    assert(not pcall(function() msg:sequence({row,foo=row}) end))
    local function read(name)
        local refs=agent:run(exc.message:eval(msg:expression(name)))
        return agent:run(exc.message:materialize(refs)):to_table()
    end
    agent:run(exc.block:create({'recent','history'}))
    local tx = exc.block:transaction()
        :set('recent',row)
        :append('history',recent)
        :clear('recent')
    assert(#read('history')==0 and #read('recent')==0)
    agent:run(tx)
    assert(read('history')[1].content=='original' and #read('recent')==0)
    agent:run(exc.snapshot:create())
    local ok,err=pcall(agent.run,agent,exc.block:transaction()
        :clear('history'):clear('missing'))
    assert(not ok and err.kind=='BlockMissing' and tostring(err):find('operation 2'))
    assert(read('history')[1].content=='original')
    assert(not pcall(function() tx:transaction() end))
    assert(not pcall(function() tx:set('recent',tx) end))
    assert(not pcall(function() tx:set('recent',msg:expression('@message:local/test:dev')) end))
    assert(not pcall(agent.run,agent,exc.block:transaction()))
    local select=exc.message:eval(msg:expression('history'))
    local refs=agent:run(select)
    local first=agent:run(exc.message:eval(msg:expression('history[0]')))
    assert(not pcall(function() refs[0]:content() end))
    assert(not pcall(function() first:len() end))
    agent:run(exc.block:clear('history'))
    assert(agent:run(select):empty() and refs:len()==1)
    local joined=first + refs + refs[-1]
    assert(joined:len()==3 and joined:slice(2,1):empty())
    assert(agent:run(exc.message:materialize(joined:slice(1,nil))):len()==2)
    assert(agent:run(exc.message:materialize(joined[-1])):content()=='original')
    assert(agent:run(exc.message:materialize(first)):content()=='original')
    assert(agent:run(exc.message:materialize(refs:slice(-1,nil))):len()==1)
    agent:run(exc.block:set('recent',refs[-1]))
    assert(read('recent')[1].content=='original')
    assert(not pcall(function() tx:call(recent) end))
    assert(margatroid.mcl==nil and not pcall(function() recent:eval() end))
    local taken=agent:run(exc.block:take('recent'))
    assert(agent:run(exc.message:materialize(taken[0])):content()=='original')
    assert(agent:run(exc.block:take('recent')):empty())
    local assistant=msg:assistant('nothing to call')
    assert(not pcall(function() exc.tools:call(msg:sequence({assistant})) end))
    assert(not pcall(function() exc.tools:call(recent) end))
    assert(not pcall(function() exc.message:eval(assistant) end))
    assert(not pcall(function() exc.inference:call(row,{turn=123}) end))
    assert(not pcall(function() exc.tools:call(assistant,{tag={bad=true}}) end))
    local call=exc.tools:call(assistant)
    assert(agent:run(call):empty())
    agent:run(exc.block:set('recent',assistant))
    assert(agent:run(exc.tools:call(recent[-1])):empty())
    local ref=agent:run(exc.message:eval(recent[-1]))
    assert(agent:run(exc.tools:call(ref)):empty())
    local ok,err=pcall(agent.run,agent,exc.inference:call(msg:expression('missing')))
    assert(not ok and err.kind=='StorageFailed',tostring(err))
    agent:run(exc.driver:ready())
    margatroid.task:return_result(agent.address)
    margatroid.task:receive()
end
"#,
    );
    let agent = h.start(h.workspace, &path, json!({"node_name":"atomic"}));
    let inspect = h.driver(
        "inspect",
        r#"
function configure() return {timeout_ms=0} end
function execute()
    local current = margatroid:current_agent()
    assert(current.address == '/demo/atomic')
    assert(not pcall(function() margatroid:current_agent('/demo/other') end))
    local exc = margatroid.execution
    local last = current:run(exc.message:eval(margatroid.message:expression('recent[len-1]')))
    margatroid.task:return_result(current:run(exc.message:materialize(last)):content())
end
"#,
    );
    let result = h.execute(agent, &inspect, json!({})).unwrap();
    assert_eq!(result.content, "nothing to call");
    h.stop(agent);
    h.close();
}
fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|arg| arg.starts_with("--margatroid-tool-"))
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        std::process::exit(rt.block_on(tool_plugin::runner_main()));
    }
    let runner = std::env::var_os("MARGATROID_TEST_RUNNER")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_exe().unwrap());
    nested_creators_own_actual_task_identity_and_close_descendants(runner.clone());
    block_transactions_are_lazy_and_atomic(runner.clone());
    same_task_closes_all_created_agents(runner);
}
