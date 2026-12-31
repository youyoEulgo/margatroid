use crate::schedule::SchedulePlan;
use crate::{CoreError, Event, ScheduleSnapshot, System, World};

pub struct App {
    world: World,
    schedules: SchedulePlan,
    #[cfg(feature = "inspector")]
    assembly: crate::Assembly,
}

impl App {
    pub fn new() -> Self {
        Self {
            world: World::new(),
            schedules: SchedulePlan::new(),
            #[cfg(feature = "inspector")]
            assembly: Default::default(),
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Guard setup operations that must finish before the first tick.
    pub fn assert_configurable(&self) {
        if self.schedules.is_started() {
            CoreError::AppAlreadyStarted.panic();
        }
    }

    #[cfg(feature = "inspector")]
    pub fn assembly(&self) -> &crate::Assembly {
        &self.assembly
    }

    pub fn add_schedule(&mut self, label: impl crate::ScheduleLabel) -> &mut Self {
        self.register_schedule(label.name(), label.once());
        #[cfg(feature = "inspector")]
        {
            self.assembly.schedules.last_mut().unwrap().definition = label.definition_info();
        }
        self
    }

    pub fn add_once_schedule(&mut self, name: String) -> &mut Self {
        self.register_schedule(&name, true)
    }

    fn register_schedule(&mut self, name: &str, once: bool) -> &mut Self {
        self.assert_configurable();
        let added = if once {
            self.schedules.add_once_schedule(name.into())
        } else {
            self.schedules.add_schedule(name.into())
        };
        if !added {
            CoreError::ScheduleAlreadyExists { name: name.into() }.panic();
        }
        #[cfg(feature = "inspector")]
        self.assembly.schedules.push(crate::ScheduleInfo {
            definition: None,
            name: name.into(),
            once,
            systems: Vec::new(),
        });
        self
    }

    pub fn contains_schedule(&self, label: impl crate::ScheduleLabel) -> bool {
        self.schedules.contains(label.name())
    }

    pub fn add_system<S: System>(
        &mut self,
        label: impl crate::ScheduleLabel,
        system: S,
    ) -> &mut Self {
        self.assert_configurable();
        let name = label.name();
        let schedule = self
            .schedules
            .schedule_mut(name)
            .unwrap_or_else(|| CoreError::ScheduleNotFound { name: name.into() }.panic());
        let mut input = crate::SystemInput::default();
        system.input(&mut input);
        #[cfg(feature = "inspector")]
        let info = crate::SystemInfo {
            name: system.debug_name(),
            definition: system.definition_info(),
            always: input.events.is_empty(),
            inputs: input.names.clone(),
        };
        schedule.register(system, input);
        #[cfg(feature = "inspector")]
        self.assembly
            .schedules
            .iter_mut()
            .find(|s| s.name == name)
            .unwrap()
            .systems
            .push(info);
        self.schedules.snapshot.registered_systems += 1;
        self
    }

    pub fn has_listener<E: Event>(&self) -> bool {
        self.schedules.has_listener(&std::any::TypeId::of::<E>())
    }

    pub fn check_listener<E: Event>(&self) -> Result<(), &'static str> {
        if E::REQUIRES_LISTENER && !self.has_listener::<E>() {
            Err(std::any::type_name::<E>())
        } else {
            Ok(())
        }
    }

    #[cfg(feature = "inspector")]
    pub fn inspect_frame(&self) -> crate::FrameInspection {
        self.world.inspect(&self.schedules, &self.assembly)
    }

    /// Collect tick metrics and omit all details if their budget is exceeded.
    #[cfg(feature = "inspector")]
    pub fn inspect_tick(&self, detail_budget: usize) -> crate::TickInspection {
        self.world
            .inspect_tick(&self.schedules, &self.assembly, detail_budget)
    }

    pub fn schedule_snapshot(&self) -> ScheduleSnapshot {
        self.schedules.snapshot
    }

    pub fn tick(&mut self) {
        self.world.tick();
        self.schedules.run(&mut self.world);
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{system, Event};

    use super::*;

    struct Notice(u32);
    impl Event for Notice {}

    #[test]
    fn events_sent_by_a_system_are_visible_on_the_next_tick() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reader_seen = Arc::clone(&seen);
        let mut app = App::new();
        app.add_once_schedule("startup".into())
            .add_system(
                "startup",
                system(|world| world.emit_event(Notice(7))).always(),
            )
            .add_schedule("update")
            .add_system(
                "update",
                system(move |world| {
                    let values = world
                        .event_reader::<Notice>()
                        .into_iter()
                        .map(|notice| notice.0)
                        .collect::<Vec<_>>();
                    reader_seen.lock().unwrap().extend(values);
                })
                .on::<Notice>(),
            );

        app.tick();
        assert!(seen.lock().unwrap().is_empty());
        app.tick();
        assert_eq!(*seen.lock().unwrap(), [7]);
    }

    #[test]
    fn reading_an_event_type_before_its_first_event_is_empty() {
        let app = App::new();

        assert!(app.world().event_reader::<Notice>().is_empty());
    }

    #[test]
    #[should_panic(expected = "app has already started")]
    fn schedules_cannot_be_added_after_startup() {
        let mut app = App::new();
        app.tick();
        app.add_schedule("late");
    }

    #[test]
    fn batches_keep_insertion_order_and_clear_on_the_next_tick() {
        let mut app = App::new();
        for count in [4, 1, 0, 9, 0] {
            for value in 0..count {
                app.world().emit_event(Notice(value));
            }
            app.tick();
            let values: Vec<_> = app
                .world()
                .event_reader::<Notice>()
                .into_iter()
                .map(|v| v.0)
                .collect();
            assert_eq!(values, (0..count).collect::<Vec<_>>());
        }
    }

    #[test]
    fn first_event_automatically_creates_its_read_storage() {
        let mut app = App::new();
        app.world().emit_event(Notice(5));

        app.tick();

        assert_eq!(app.world().event_reader::<Notice>().len(), 1);
    }

    #[test]
    fn schedule_presence_can_be_queried_without_mutating_the_plan() {
        let mut app = App::new();
        app.add_once_schedule("startup".into())
            .add_schedule("update");

        assert!(app.contains_schedule("startup"));
        assert!(app.contains_schedule("update"));
        assert!(!app.contains_schedule("missing"));
    }

    struct OperationFinished(Result<u32, String>);
    impl Event for OperationFinished {}

    #[test]
    fn result_is_queued_and_read_on_the_next_tick() {
        let mut app = App::new();
        app.world().emit_event(OperationFinished(Ok(7)));

        let queued = app.world().event_snapshot();
        assert_eq!(queued.pending_event_count, 1);
        assert!(app.world().event_reader::<OperationFinished>().is_empty());

        app.tick();

        let reader = app.world().event_reader::<OperationFinished>();
        assert!(matches!(
            reader.into_iter().next(),
            Some(OperationFinished(Ok(7)))
        ));
        let drained = app.world().event_snapshot();
        assert_eq!(drained.pending_event_count, 0);
    }

    #[test]
    fn event_emitter_sends_a_complete_result_from_another_thread() {
        let mut app = App::new();
        let emitter = app.world().event_emitter();

        std::thread::spawn(move || emitter.emit_event(OperationFinished(Ok(9))))
            .join()
            .unwrap();

        assert_eq!(app.world().event_snapshot().pending_event_count, 1);
        app.tick();
        assert!(matches!(
            app.world()
                .event_reader::<OperationFinished>()
                .into_iter()
                .next(),
            Some(OperationFinished(Ok(9)))
        ));
    }

    #[test]
    #[should_panic(expected = "schedule `update` already exists")]
    fn schedule_names_must_be_unique_across_once_and_recurring_schedules() {
        let mut app = App::new();
        app.add_schedule("update");
        app.add_once_schedule("update".into());
    }
}
