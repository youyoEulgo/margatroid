use agent_core::{Agent, AgentErrorKind, AgentState, WorldAgentExt};
use core_plugin::World;

fn agent(world: &mut World) -> core_plugin::Entity {
    let workspace = world.spawn();
    let entity = world.spawn();
    world.insert_component(
        entity,
        Agent::new(workspace, workspace, "task-1".into(), "/project".into()),
    );
    world.agent_ready(entity).unwrap();
    entity
}

#[test]
fn turn_admission_changes_state_synchronously_and_never_overwrites() {
    let mut world = World::new();
    let entity = agent(&mut world);
    let turn = world.agent_start_turn(entity).unwrap();
    world.agent_ready(entity).unwrap();
    assert_eq!(*world.agent_state(entity).unwrap(), AgentState::Running);
    assert_eq!(world.agent_start_turn(entity).unwrap(), turn);
    assert_eq!(
        world
            .get_component::<Agent>(entity)
            .unwrap()
            .turn()
            .as_ref(),
        Some(&turn)
    );
    assert!(world.agent_finish_turn(entity, "stale").is_err());
    world.agent_finish_turn(entity, &turn).unwrap();
    assert_eq!(*world.agent_state(entity).unwrap(), AgentState::Running);
    world.agent_finish_turn(entity, &turn).unwrap();
}

#[test]
fn abort_clears_turn_but_keeps_working_until_driver_finishes() {
    let mut world = World::new();
    let entity = agent(&mut world);
    let turn = world.agent_start_turn(entity).unwrap();
    world.agent_abort_turn(entity, &turn).unwrap();
    assert_eq!(*world.agent_state(entity).unwrap(), AgentState::Running);
    assert!(world
        .get_component::<Agent>(entity)
        .unwrap()
        .turn()
        .is_none());
    assert!(world.agent_abort_turn(entity, &turn).is_err());
    world.agent_finish_turn(entity, &turn).unwrap();
    assert_eq!(*world.agent_state(entity).unwrap(), AgentState::Running);
}

#[test]
fn lifecycle_states_reject_turn_operations_and_old_entities_do_not_resolve() {
    let mut world = World::new();
    let entity = agent(&mut world);
    world.agent_begin_close(entity).unwrap();
    assert!(world.agent_start_turn(entity).is_err());
    assert!(world.agent_abort_turn(entity, "turn").is_err());
    assert!(world.agent_finish_turn(entity, "turn").is_err());
    assert_eq!(*world.agent_state(entity).unwrap(), AgentState::Closing);
    world.despawn(entity);
    let replacement = agent(&mut world);
    assert_ne!(entity, replacement);
    assert_eq!(
        world.agent_state(entity).unwrap_err().kind,
        AgentErrorKind::AgentMissing
    );
}

#[test]
fn resource_probe_scope_is_retired_when_actual_agent_runtime_stops() {
    use std::sync::{Arc, Mutex};
    let mut world = World::new();
    let owner = world.spawn();
    let values = Arc::new(Mutex::new(Vec::new()));
    let recorded = values.clone();
    let context = agent_core::AgentUpdateContext::new(
        |_, _, _| Vec::new(),
        move |_, update| recorded.lock().unwrap().push(update),
    );
    let old = context.scoped(owner);
    old.update_public(
        owner,
        agent_core::AgentPublicUpdate::Sandbox(Some("old".into())),
    );
    context.notify(
        &mut world,
        owner,
        agent_core::AgentUpdateKind::SourcesClosing,
    );
    old.update_public(
        owner,
        agent_core::AgentPublicUpdate::Sandbox(Some("stale".into())),
    );
    let current = context.scoped(owner);
    current.update_public(
        owner,
        agent_core::AgentPublicUpdate::Sandbox(Some("current".into())),
    );
    assert_eq!(values.lock().unwrap().len(), 2);
}

#[test]
fn session_extensions_are_instance_bound_and_publish_only_actual_changes() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let mut world = World::new();
    let entity = agent(&mut world);
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    world.insert_resource(agent_core::AgentUpdateContext::new(
        move |_, _, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            vec![]
        },
        |_, _| {},
    ));
    let instance = world
        .get_component::<Agent>(entity)
        .unwrap()
        .instance()
        .to_owned();
    assert!(world
        .get_component::<Agent>(entity)
        .unwrap()
        .session_extension()
        .is_none());
    world
        .agent_set_session_extension(entity, &instance, Some("opaque-session".into()))
        .unwrap();
    world
        .agent_set_session_extension(entity, &instance, Some("opaque-session".into()))
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        world
            .get_component::<Agent>(entity)
            .unwrap()
            .session_extension(),
        Some("opaque-session")
    );
    assert_eq!(
        world
            .agent_set_session_extension(entity, "stale", Some("bad".into()))
            .unwrap_err()
            .kind,
        AgentErrorKind::StateRejected
    );
    assert_eq!(
        world
            .get_component::<Agent>(entity)
            .unwrap()
            .session_extension(),
        Some("opaque-session")
    );
    world
        .agent_set_session_extension(entity, &instance, None)
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
    world.agent_begin_close(entity).unwrap();
    assert_eq!(
        world
            .agent_set_session_extension(entity, &instance, Some("late".into()))
            .unwrap_err()
            .kind,
        AgentErrorKind::StateRejected
    );
    assert!(world
        .get_component::<Agent>(entity)
        .unwrap()
        .session_extension()
        .is_none());
    world.despawn(entity);
    let next = agent(&mut world);
    assert!(world
        .get_component::<Agent>(next)
        .unwrap()
        .session_extension()
        .is_none());
}
