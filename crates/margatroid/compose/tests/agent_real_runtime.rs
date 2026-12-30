#[path = "unified_lua.rs"]
mod runtime_support;
use address::WorldAddressExt;
use agent_core::Agent;
use app_runtime_plugin::WorldEventExt;
use runtime_support::{DRIVER, Harness, drive, until};
use serde_json::json;
use std::sync::{Arc, Mutex};
use storage_core::{
    AgentStorage, MessageSelection, MessageSelector, StorageOperation, StorageValue,
};
use tokio::sync::oneshot;
use tool_core::{ToolExecuteRequest, ToolTasks};

fn messages(
    h: &Harness,
    agent: core_plugin::Entity,
    block: &str,
) -> Result<StorageValue, storage_core::StorageError> {
    storage_core::execute_storage(
        h.app.world().get_component::<AgentStorage>(agent).unwrap(),
        StorageOperation::ReadMessages {
            selectors: vec![MessageSelector {
                block: block.into(),
                selection: MessageSelection::All,
            }],
        },
    )
}
// Exercise the actual Markdown snippets so API migrations cannot silently strand new users.
#[test]
fn documented_drivers_handle_messages_after_restart() {
    let programs = [
        (
            "counter",
            include_str!("../../../../doc/11-lua-driver.md"),
            3,
        ),
        (
            "echo",
            include_str!(
                "../../../../resources/skills/margatroid/margatroid-guide/references/driver.md"
            ),
            1,
        ),
    ];
    for (name, doc, parts) in programs {
        let lua = doc
            .replace("\r\n", "\n")
            .split("```lua\n")
            .skip(1)
            .take(parts)
            .map(|part| part.split_once("```").unwrap().0)
            .collect::<Vec<_>>()
            .join("\n");
        let mut h = Harness::open();
        let path = h.driver(name, &lua);
        for round in 1..=2 {
            let reply = h
                .execute(h.workspace, &path, json!({"node_name":name}))
                .unwrap();
            assert!(!reply.failed, "{reply:?}");
            let startup: serde_json::Value = serde_json::from_str(&reply.content).unwrap();
            let agent = h
                .app
                .world()
                .entity_by_address(startup["address"].as_str().unwrap())
                .unwrap();
            h.task(agent)
                .send(json!({"type":"user","content":"hello"}))
                .unwrap();
            until(&mut h.app, |world| {
                let storage = world.get_component::<AgentStorage>(agent).unwrap();
                storage_core::with_pages(storage, |p| p.block_len("recent")).unwrap() == 2 * round
            });
            let StorageValue::Messages(rows) = messages(&h, agent, "recent").unwrap() else {
                panic!()
            };
            let expected = if name == "echo" {
                "Echo: hello".to_string()
            } else {
                format!("这是你发来的第 {round} 条消息。")
            };
            assert_eq!(rows.last().unwrap()["content"], expected);
            h.stop(agent);
        }
        h.close();
    }
}

#[test]
fn worker_evaluates_typed_messages_and_reports_effect_errors() {
    let mut h = Harness::open();
    runtime_support::write(
        h.root.path(),
        "messages/probe/sys/dev/message.toml",
        "[[messages]]\ntype='system'\ncontent='fixture system'\n",
    );
    let script = DRIVER.replace(
        " agent:run(exc.driver:ready())",
        r#"
 local msg = margatroid.message
 local expr = msg:expression('@message:probe/sys:dev + visits')
 local select = exc.message:eval(expr)
 local snapshot = agent:run(select)
 assert(snapshot:len() == 2)
 agent:run(exc.block:clear('visits'))
 assert(agent:run(exc.message:materialize(snapshot[-1])):content() == '1')
 local edited = agent:run(select)
 assert(edited:len() == 1 and agent:run(exc.message:materialize(edited[0])):content() == 'fixture system')
 local ok, failure = pcall(agent.run, agent, exc.message:eval(msg:expression('absent')))
 assert(not ok and failure.stage == 'eval')
 local answer = msg:assistant('done')
 assert(agent:run(exc.tools:call(answer)):empty())
 local success, reason = pcall(agent.run, agent, exc.inference:call(snapshot))
 assert(not success and reason.stage == 'inference')
 agent:run(exc.driver:ready())"#,
    );
    let driver = h.driver("typed", &script);
    let agent = h.start(h.workspace, &driver, json!({"node_name":"typed"}));
    let storage = h
        .app
        .world()
        .get_component::<AgentStorage>(agent)
        .unwrap()
        .clone();
    assert_eq!(
        messages(&h, agent, "visits").unwrap(),
        StorageValue::Messages(vec![])
    );
    h.stop(agent);
    assert!(!storage.is_open());
    h.close();
}

#[test]
fn real_driver_reuses_persistent_blocks_but_allocates_fresh_runtime() {
    let mut h = Harness::open();
    let driver = h.driver("storage", DRIVER);
    let first = h.start(
        h.workspace,
        &driver,
        json!({"node_name":"coder","append":"first"}),
    );
    let instance = h
        .app
        .world()
        .get_component::<Agent>(first)
        .unwrap()
        .instance()
        .to_owned();
    let stored = h
        .app
        .world()
        .get_component::<AgentStorage>(first)
        .unwrap()
        .clone();
    let StorageValue::Messages(items) = messages(&h, first, "saved").unwrap() else {
        panic!("messages expected")
    };
    assert_eq!(items.len(), 1);
    let StorageValue::Messages(items) = messages(&h, first, "visits").unwrap() else {
        panic!("messages expected")
    };
    assert_eq!(items.len(), 1);
    h.stop(first);
    assert!(!stored.is_open());
    let second = h.start(h.workspace, &driver, json!({"node_name":"coder"}));
    let next_instance = h
        .app
        .world()
        .get_component::<Agent>(second)
        .unwrap()
        .instance()
        .to_owned();
    assert_ne!(instance, next_instance);
    assert_ne!(first, second);
    let StorageValue::Messages(items) = messages(&h, second, "saved").unwrap() else {
        panic!("messages expected")
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["content"], "first");
    let StorageValue::Messages(items) = messages(&h, second, "visits").unwrap() else {
        panic!("messages expected")
    };
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["content"], "1");
    assert_eq!(items[1]["content"], "2");
    h.close();
}
#[test]
fn cancellation_during_creation_handoff_waits_for_all_agent_connections() {
    let mut h = Harness::open();
    let driver = h.driver("cancel", DRIVER);
    let (tx, mut response) = oneshot::channel();
    h.app.world().send_event(ToolExecuteRequest::Path {
        initiator: h.workspace,
        path: driver,
        arguments: json!({"node_name":"cancelled"}),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    until(&mut h.app, |world| {
        !world.query_with::<Agent>().result().is_empty()
    });
    let agent = h.app.world().entity_by_address("/demo/cancelled").unwrap();
    let storage = h
        .app
        .world()
        .get_component::<AgentStorage>(agent)
        .unwrap()
        .clone();
    let task = h.task(agent);
    h.finish(task.clone());
    assert!(task.is_cleanup_complete());
    assert!(!h.app.world().is_alive(agent));
    assert!(!storage.is_open());
    assert!(
        h.app
            .world()
            .get_component::<ToolTasks>(h.workspace)
            .unwrap()
            .list()
            .is_empty()
    );
    let _ = drive(&mut h.app, &mut response);
    h.close();
}
#[test]
fn stale_task_source_cannot_execute_execution_against_a_recreated_node() {
    let mut h = Harness::open();
    let driver = h.driver("source", DRIVER);
    let first = h.start(h.workspace, &driver, json!({"node_name":"coder"}));
    let stale = h.task(first).execution_id().to_owned();
    h.stop(first);
    let second = h.start(h.workspace, &driver, json!({"node_name":"coder"}));
    let gateway = h
        .app
        .world()
        .get_resource::<execution_core::ExecutionGateway>()
        .unwrap()
        .clone();
    let source = execution_core::ExecutionSource::Entity {
        entity: h.workspace,
        address: "/demo".into(),
        instance: Some(stale),
    };
    let action = execution_core::MessageAction::Evaluate(
        execution_core::Expression::parse("saved").unwrap(),
    );
    let failure = h
        .run(async move {
            gateway
                .call(source, second, Default::default(), action)
                .await
        })
        .unwrap_err();
    assert_eq!(failure.kind, "SourceInvalid");
    h.close();
}
