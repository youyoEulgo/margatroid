//! Real per-agent storage for tool host integration fixtures.
use address::WorldAddressExt;

pub fn mount(world: &mut core_plugin::World, agent: core_plugin::Entity, root: &std::path::Path) {
    let directory = root.join(format!(
        "agent-storage-{}-{}",
        agent.index(),
        agent.generation()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let storage = storage_core::open_storage(
        &directory.join("state.sqlite"),
        &directory.join("setting.toml"),
        "[compaction]\nthreshold = 0.8\n[initialization]\ncustom=[]\n",
    )
    .unwrap();
    world.insert_component(agent, storage);
    if world.get_component::<address::Address>(agent).is_none() {
        let path = format!("/agents/task-{}-{}", agent.index(), agent.generation());
        let address = world.register_address(agent, &path).unwrap();
        world.insert_component(agent, address);
    }
}

/// Route this fixture's config actions to the mounted Agent's real storage.
#[allow(dead_code)]
pub fn config_gateway(world: &mut core_plugin::World, agent: core_plugin::Entity) {
    use execution_core::{HostAction, HostOutput, MessageFailure, ExecutionGateway};
    use storage_core::{execute_storage, AgentStorage, StorageOperation, StorageValue};

    let storage = world.get_component::<AgentStorage>(agent).unwrap().clone();
    world.insert_resource(
        ExecutionGateway::new(|_| panic!("unexpected message action")).with_host(move |call| {
            assert_eq!(call.target, agent);
            let operation = match call.action {
                HostAction::ConfigGet => StorageOperation::ReadConfig,
                HostAction::ConfigSet { path, value } => StorageOperation::SetConfig {
                    path,
                    value: serde_json::from_value(value).unwrap(),
                },
                _ => panic!("unexpected host action"),
            };
            let result = execute_storage(&storage, operation)
                .map(|value| match value {
                    StorageValue::Config(table) => {
                        HostOutput::Value(serde_json::to_value(table).unwrap())
                    }
                    StorageValue::Unit => HostOutput::Value(true.into()),
                    _ => panic!("unexpected config response"),
                })
                .map_err(|err| MessageFailure::new("StorageFailed", err.to_string()));
            let _ = call.reply.send(result);
        }),
    );
}
