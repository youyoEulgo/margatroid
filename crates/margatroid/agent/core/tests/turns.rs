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
fn sync_payload_is_deduplicated_but_notifications_are_transient_and_repeatable() {
    use agent_core::{AgentPublicUpdate::*, AgentUpdateContext};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    let mut world = World::new();
    let owner = world.spawn();
    let entity = world.spawn();
    let component = Agent::new(owner, owner, "driver".into(), "/project".into());
    assert_eq!(component.creator_execution_id(), None);
    world.insert_component(entity, component);
    let updates = Arc::new(Mutex::new(Vec::new()));
    let captured = updates.clone();
    world.insert_resource(AgentUpdateContext::new(
        |_, _, _| vec![],
        move |target, update| {
            assert_eq!(target, entity);
            captured.lock().unwrap().push(update);
        },
    ));
    let payload = json!({"progress": [1, 2]});
    for _ in 0..2 {
        world
            .agent_set_sync_payload(entity, Some(payload.clone()))
            .unwrap();
        world.agent_notify(entity, json!("ping")).unwrap();
    }
    assert_eq!(
        world.get_component::<Agent>(entity).unwrap().sync_payload(),
        Some(payload.clone())
    );
    world
        .agent_set_sync_payload(entity, Some(Value::Null))
        .unwrap();
    world.agent_set_sync_payload(entity, None).unwrap();
    world.agent_set_sync_payload(entity, None).unwrap();
    assert_eq!(
        world.get_component::<Agent>(entity).unwrap().sync_payload(),
        None
    );
    world.agent_begin_close(entity).unwrap();
    assert!(world.agent_notify(entity, Value::Null).is_err());
    assert!(world
        .agent_set_sync_payload(entity, Some(Value::Null))
        .is_err());
    assert!(matches!(updates.lock().unwrap().as_slice(), [
        SyncPayload(Some(s)), Notification(a), Notification(b),
        SyncPayload(Some(Value::Null)), SyncPayload(None)
    ] if *s == payload && a == "ping" && b == "ping"));
}

#[test]
fn public_json_limits_apply_before_mutation_or_publication() {
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    let mut world = World::new();
    let entity = agent(&mut world);
    let count = Arc::new(Mutex::new(0));
    let captured = count.clone();
    world.insert_resource(agent_core::AgentUpdateContext::new(
        |_, _, _| panic!("public updates must not emit Changed"),
        move |_, _| *captured.lock().unwrap() += 1,
    ));
    let nested = (0..32).fold(Value::Null, |v, _| Value::Array(vec![v]));
    world
        .agent_set_sync_payload(entity, Some(nested.clone()))
        .unwrap();
    world
        .agent_notify(entity, Value::String("\n".repeat(32767)))
        .unwrap();
    for value in [
        Value::Array(vec![nested.clone()]),
        Value::String("\n".repeat(32768)),
    ] {
        let err = world
            .agent_set_sync_payload(entity, Some(value.clone()))
            .unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::InvalidRequest);
        assert_eq!(
            world.agent_notify(entity, value).unwrap_err().kind,
            err.kind
        );
    }
    assert_eq!(
        world.get_component::<Agent>(entity).unwrap().sync_payload(),
        Some(nested)
    );
    assert_eq!(*count.lock().unwrap(), 2);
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
        agent_core::AgentPublicUpdate::Wrapper(Some("old".into())),
    );
    context.notify(
        &mut world,
        owner,
        agent_core::AgentUpdateKind::SourcesClosing,
    );
    old.update_public(
        owner,
        agent_core::AgentPublicUpdate::Wrapper(Some("stale".into())),
    );
    let current = context.scoped(owner);
    current.update_public(
        owner,
        agent_core::AgentPublicUpdate::Wrapper(Some("current".into())),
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

mod session_persistence {
    use agent_core::{Agent, AgentError, AgentErrorKind, AgentUpdateContext, WorldAgentExt};
    use core_plugin::World;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    };

    #[test]
    fn standalone_session_identity_is_independent_of_runtime_instance() {
        let mut world = World::new();
        let owner = world.spawn();
        let first = Agent::new(owner, owner, "task".into(), "/project".into());
        let second = Agent::new(owner, owner, "task".into(), "/project".into());
        assert_ne!(first.session_identity(), first.instance());
        assert_ne!(first.session_identity(), second.session_identity());
        assert!(first.session_extension().is_none());
        assert!(second.session_extension().is_none());
    }

    #[test]
    fn persistence_failure_preserves_memory_and_never_publishes() {
        let mut world = World::new();
        let owner = world.spawn();
        let entity = world.spawn();
        let fail = Arc::new(AtomicBool::new(true));
        let attempts = Arc::new(AtomicUsize::new(0));
        let committed = Arc::new(Mutex::new(Some("restored".to_owned())));
        let failure = AgentError::new(AgentErrorKind::StateRejected, "injected commit failure");
        let agent = Agent::new(owner, owner, "task".into(), "/project".into()).with_session_state(
            "stable".into(),
            Some("restored".into()),
            {
                let fail = fail.clone();
                let attempts = attempts.clone();
                let committed = committed.clone();
                let failure = failure.clone();
                Arc::new(move |value| {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    if fail.load(Ordering::SeqCst) {
                        return Err(failure.clone());
                    }
                    *committed.lock().unwrap() = value.map(str::to_owned);
                    Ok(())
                })
            },
        );
        let instance = agent.instance().to_owned();
        world.insert_component(entity, agent);
        let publications = Arc::new(AtomicUsize::new(0));
        world.insert_resource(AgentUpdateContext::new(
            {
                let committed = committed.clone();
                let publications = publications.clone();
                move |world, entity, _| {
                    let agent = world.get_component::<Agent>(entity).unwrap();
                    assert_eq!(
                        agent.session_extension(),
                        committed.lock().unwrap().as_deref()
                    );
                    publications.fetch_add(1, Ordering::SeqCst);
                    vec![]
                }
            },
            |_, _| {},
        ));
        // Restored values and rejected instances must not invoke the persistence callback.
        world
            .agent_set_session_extension(entity, &instance, Some("restored".into()))
            .unwrap();
        assert!(world
            .agent_set_session_extension(entity, "stale", Some("bad".into()))
            .is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 0);
        for value in [Some("next".to_owned()), None] {
            assert_eq!(
                world
                    .agent_set_session_extension(entity, &instance, value)
                    .unwrap_err(),
                failure
            );
            assert_eq!(
                world
                    .get_component::<Agent>(entity)
                    .unwrap()
                    .session_extension(),
                Some("restored")
            );
            assert_eq!(publications.load(Ordering::SeqCst), 0);
        }
        fail.store(false, Ordering::SeqCst);
        for value in [Some(String::new()), None] {
            world
                .agent_set_session_extension(entity, &instance, value.clone())
                .unwrap();
            assert_eq!(
                world
                    .get_component::<Agent>(entity)
                    .unwrap()
                    .session_extension(),
                value.as_deref()
            );
        }
        assert_eq!(publications.load(Ordering::SeqCst), 2);
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        world.agent_begin_close(entity).unwrap();
        assert!(world
            .agent_set_session_extension(entity, &instance, Some("late".into()))
            .is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        assert_eq!(
            world
                .get_component::<Agent>(entity)
                .unwrap()
                .session_identity(),
            "stable"
        );
    }
}
