use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const MAX_EDGES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowEdge {
    pub from_kind: &'static str,
    pub from: &'static str,
    pub to: &'static str,
    pub relation: &'static str,
    pub count: u64,
    pub last: u64,
    pub task_id: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlowSnapshot {
    pub edges: Vec<FlowEdge>,
    /// Occurrences omitted because the distinct edge limit was reached.
    pub dropped: u64,
}

#[derive(Default)]
struct Log {
    snapshot: FlowSnapshot,
    indices: HashMap<(&'static str, &'static str, &'static str, &'static str), usize>,
    sequence: u64,
}

/// An observer owns only aggregate metadata, not the world or executor.
#[derive(Clone, Default)]
pub struct FlowSource(Arc<Mutex<Log>>);

#[derive(Clone, Copy)]
struct Producer {
    kind: &'static str,
    name: &'static str,
    task_id: Option<u64>,
}

thread_local! {
    // Identity only; the scoped call keeps the allocation alive.
    static CURRENT: Cell<Option<(*const Mutex<Log>, Producer)>> = const { Cell::new(None) };
}

impl FlowSource {
    pub fn snapshot(&self) -> FlowSnapshot {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
    }

    fn scoped<T>(&self, producer: Producer, run: impl FnOnce() -> T) -> T {
        struct Restore(Option<(*const Mutex<Log>, Producer)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0);
            }
        }
        let _restore = Restore(CURRENT.replace(Some((Arc::as_ptr(&self.0), producer))));
        run()
    }

    fn producer(&self) -> Producer {
        match CURRENT.get() {
            Some((id, producer)) if id == Arc::as_ptr(&self.0) => producer,
            _ => Producer {
                kind: "External",
                name: "External",
                task_id: None,
            },
        }
    }

    pub(crate) fn system<T>(&self, name: &'static str, run: impl FnOnce() -> T) -> T {
        self.scoped(
            Producer {
                kind: "System",
                name,
                task_id: None,
            },
            run,
        )
    }

    #[doc(hidden)]
    pub fn poll_task<T>(&self, name: &'static str, id: u64, poll: impl FnOnce() -> T) -> T {
        self.scoped(
            Producer {
                kind: "AsyncTask",
                name,
                task_id: Some(id),
            },
            poll,
        )
    }

    #[doc(hidden)]
    pub fn spawned(&self, name: &'static str, child: u64) {
        let mut producer = self.producer();
        producer.task_id = Some(child);
        self.record(producer, "spawns", name, 1);
    }

    pub(crate) fn emitted(&self, event: &'static str) {
        self.record(self.producer(), "emits", event, 1);
    }

    pub(crate) fn activated(&self, event: &'static str, system: &'static str, count: u64) {
        self.record(
            Producer {
                kind: "Event",
                name: event,
                task_id: None,
            },
            "on",
            system,
            count,
        );
    }

    fn record(&self, producer: Producer, relation: &'static str, to: &'static str, count: u64) {
        let mut log = self.0.lock().unwrap_or_else(|e| e.into_inner());
        log.sequence = log.sequence.saturating_add(1);
        let last = log.sequence;
        let Producer {
            kind: from_kind,
            name: from,
            task_id,
        } = producer;
        let key = (from_kind, from, relation, to);
        if let Some(&index) = log.indices.get(&key) {
            let edge = &mut log.snapshot.edges[index];
            edge.count = edge.count.saturating_add(count);
            edge.last = last;
            edge.task_id = task_id;
        } else if log.snapshot.edges.len() == MAX_EDGES {
            log.snapshot.dropped = log.snapshot.dropped.saturating_add(count);
        } else {
            let index = log.snapshot.edges.len();
            log.indices.insert(key, index);
            log.snapshot.edges.push(FlowEdge {
                from_kind,
                from,
                to,
                relation,
                count,
                last,
                task_id,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{system, App, Event, Schedule, World};
    use std::any::type_name;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    struct Input;
    impl Event for Input {}
    struct Output;
    impl Event for Output {}

    mod first {
        use super::*;
        pub fn start_agent_system(world: &mut World) {
            assert_eq!(world.event_reader::<Input>().len(), 2);
            assert_eq!(world.event_reader::<Input>().len(), 2);
            world.emit_event(Output);
        }
    }
    mod second {
        use super::*;
        pub fn start_agent_system(world: &mut World) {
            world.event_emitter().emit_event(Output);
        }
    }

    #[test]
    fn activation_counts_occurrences_not_reads_and_preserves_system_paths() {
        let world = World::new();
        let flow = world.flow_source();
        world.emit_event(Input);
        world.event_emitter().emit_event(Input);
        let mut schedule = Schedule::new("update");
        schedule.add_system(
            system(first::start_agent_system)
                .on::<Input>()
                .on::<Output>(),
        );
        schedule.add_system(system(second::start_agent_system).on::<Input>());
        let mut app = App::from_parts(world, vec![schedule]);
        app.tick();
        assert_eq!(app.world().event_snapshot().pending_event_count, 2);
        let edges = flow.snapshot().edges;
        assert_eq!(edges.len(), 5);
        assert_eq!((edges[0].from, edges[0].count), ("External", 2));
        for (pair, name) in edges[1..].as_chunks::<2>().0.iter().zip([
            concat!(module_path!(), "::first::start_agent_system"),
            concat!(module_path!(), "::second::start_agent_system"),
        ]) {
            let on = &pair[0];
            assert_eq!(
                (on.from_kind, on.from, on.relation, on.to, on.count),
                ("Event", type_name::<Input>(), "on", name, 2)
            );
            let emit = &pair[1];
            assert_eq!(
                (emit.from_kind, emit.from, emit.relation, emit.to),
                ("System", name, "emits", type_name::<Output>())
            );
            assert!(on.last < emit.last);
        }
    }

    #[test]
    fn unwind_restores_scopes_and_foreign_sends_are_external() {
        let world = World::new();
        let other = World::new();
        let foreign = other.event_emitter();
        let flow = world.flow_source();
        let mut schedule = Schedule::new("update");
        schedule.add_system(
            system(move |world| {
                foreign.emit_event(Output);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    world.flow_source().poll_task("nested", 7, || {
                        world.emit_event(Output);
                        panic!("task");
                    })
                }));
                assert!(result.is_err());
                world.emit_event(Output);
                panic!("system");
            })
            .always(),
        );
        let mut app = App::from_parts(world, vec![schedule]);
        assert!(catch_unwind(AssertUnwindSafe(|| app.tick())).is_err());
        app.world().emit_event(Output);
        let edges = flow.snapshot().edges;
        assert_eq!(edges.len(), 3);
        assert_eq!(
            (edges[0].from_kind, edges[0].task_id),
            ("AsyncTask", Some(7))
        );
        assert_eq!(edges[1].from_kind, "System");
        assert_eq!(edges[2].from_kind, "External");
        assert_eq!(other.flow_source().snapshot().edges[0].from, "External");
    }

    #[test]
    fn capacity_keeps_existing_edges_and_latest_task_id() {
        let flow = FlowSource::default();
        flow.spawned("first", 1);
        static LABEL: [u8; MAX_EDGES] = [b'x'; MAX_EDGES];
        for i in 1..=MAX_EDGES {
            flow.spawned(std::str::from_utf8(&LABEL[..i]).unwrap(), 2);
        }
        flow.spawned("first", 3);
        let snapshot = flow.snapshot();
        assert_eq!(snapshot.edges.len(), MAX_EDGES);
        assert_eq!(snapshot.dropped, 1);
        let edge = &snapshot.edges[0];
        assert_eq!((edge.count, edge.task_id), (2, Some(3)));
        assert!(edge.last > snapshot.edges.last().unwrap().last);
    }
}
