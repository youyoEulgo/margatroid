use std::sync::Mutex;

use core_plugin::{Event, System, World};

/// A normal event carrying a one-shot closure that runs with the World borrow.
pub struct ClosureEvent {
    closure: Mutex<Option<Box<dyn FnOnce(&mut World) + Send + 'static>>>,
}

impl ClosureEvent {
    pub fn new<Closure>(closure: Closure) -> Self
    where
        Closure: FnOnce(&mut World) + Send + 'static,
    {
        Self {
            closure: Mutex::new(Some(Box::new(closure))),
        }
    }

    fn take(&self) -> Option<Box<dyn FnOnce(&mut World) + Send + 'static>> {
        self.closure
            .lock()
            .expect("closure event lock poisoned")
            .take()
    }
}

impl Event for ClosureEvent {}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClosureSystem;

impl System for ClosureSystem {
    fn input(&self, input: &mut core_plugin::SystemInput) {
        input.on::<ClosureEvent>();
    }

    fn run(&mut self, world: &mut World) {
        let closures = world
            .event_reader::<ClosureEvent>()
            .into_iter()
            .filter_map(ClosureEvent::take)
            .collect::<Vec<_>>();
        for closure in closures {
            closure(world);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClosureEvent, ClosureSystem};
    use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
    use core_plugin::{App, Resource};
    use std::sync::{Arc, Mutex};

    fn app() -> App {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_system(RuntimePlugin::UPDATE, ClosureSystem);
        app
    }

    #[test]
    fn closure_event_runs_as_a_normal_event_with_world_access() {
        struct Value(u32);
        impl Resource for Value {}
        let mut app = app();
        app.world_mut().insert_resource(Value(1));
        app.world().send_event(ClosureEvent::new(|world| {
            world.get_resource_mut::<Value>().unwrap().0 = 2;
        }));
        app.tick();
        assert_eq!(app.world().get_resource::<Value>().unwrap().0, 2);
    }

    #[test]
    fn closure_system_runs_at_its_registered_schedule_and_consumes_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_schedule("custom".into())
            .add_system("custom", ClosureSystem);
        let closure_calls = Arc::clone(&calls);
        app.world().send_event(ClosureEvent::new(move |_world| {
            closure_calls.lock().unwrap().push("custom");
        }));
        app.tick();
        assert_eq!(*calls.lock().unwrap(), ["custom"]);
    }
}
