use crate::schedule::SchedulePlan;
use crate::{Event, Schedule, ScheduleSnapshot, World};

/// A running world with a fixed schedule plan. Register systems before assembly.
///
/// ```compile_fail
/// use sekaio::{App, World};
/// let mut app = App::from_parts(World::new(), vec![]);
/// app.tick();
/// app.add_schedule("late");
/// ```
///
/// ```compile_fail
/// use sekaio::{system, App, Schedule, World};
/// let mut app = App::from_parts(World::new(), vec![Schedule::new("update")]);
/// app.add_system("update", system(|_| {}).always());
/// ```
///
/// ```compile_fail
/// let _: sekaio::App = Default::default();
/// ```
///
/// ```compile_fail
/// let app = sekaio::App::new();
/// ```
///
/// ```compile_fail
/// use sekaio::{App, World};
/// let mut app = App::from_parts(World::new(), vec![]);
/// app.add_once_schedule(String::from("startup"));
/// ```
pub struct App {
    world: World,
    schedules: SchedulePlan,
}

impl App {
    /// Schedules execute in vector order. Duplicate schedule names panic.
    pub fn from_parts(world: World, schedules: Vec<Schedule>) -> Self {
        Self {
            world,
            schedules: SchedulePlan::new(schedules),
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    #[cfg(feature = "inspector")]
    pub fn assembly(&self) -> &crate::Assembly {
        &self.schedules.assembly
    }

    pub fn contains_schedule(&self, label: impl crate::ScheduleLabel) -> bool {
        self.schedules.contains(label.name())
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
        self.world.inspect(&self.schedules)
    }

    /// Collect tick metrics and omit all details if their budget is exceeded.
    #[cfg(feature = "inspector")]
    pub fn inspect_tick(&self, detail_budget: usize) -> crate::TickInspection {
        self.world.inspect_tick(&self.schedules, detail_budget)
    }

    pub fn schedule_snapshot(&self) -> ScheduleSnapshot {
        self.schedules.snapshot
    }

    /// Freeze the next event batch, then run eligible systems in schedule order.
    /// Events emitted by a system wait until the next call.
    pub fn tick(&mut self) {
        self.world.tick();
        self.schedules.run(&mut self.world);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{system, Event};

    use super::*;

    pub(crate) struct Once(pub &'static str);
    impl crate::ScheduleLabel for Once {
        fn name(&self) -> &str {
            self.0
        }
        fn once(&self) -> bool {
            true
        }
    }

    struct Notice(u32);
    impl Event for Notice {}

    #[test]
    fn events_sent_by_a_system_are_visible_on_the_next_tick() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reader_seen = Arc::clone(&seen);
        let mut startup = Schedule::new(Once("startup"));
        startup.add_system(system(|world| world.emit_event(Notice(7))).always());
        let mut update = Schedule::new("update");
        update.add_system(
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
        let mut app = App::from_parts(World::new(), vec![startup, update]);

        app.tick();
        assert!(seen.lock().unwrap().is_empty());
        app.tick();
        assert_eq!(*seen.lock().unwrap(), [7]);
    }

    #[test]
    fn reading_an_event_type_before_its_first_event_is_empty() {
        let app = App::from_parts(World::new(), vec![]);

        assert!(app.world().event_reader::<Notice>().is_empty());
    }

    #[test]
    fn batches_keep_insertion_order_and_clear_on_the_next_tick() {
        let mut app = App::from_parts(World::new(), vec![]);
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
        let mut app = App::from_parts(World::new(), vec![]);
        app.world().emit_event(Notice(5));

        app.tick();

        assert_eq!(app.world().event_reader::<Notice>().len(), 1);
    }

    #[test]
    fn schedule_presence_can_be_queried_without_mutating_the_plan() {
        let app = App::from_parts(
            World::new(),
            vec![Schedule::new(Once("startup")), Schedule::new("update")],
        );

        assert!(app.contains_schedule("startup"));
        assert!(app.contains_schedule("update"));
        assert!(!app.contains_schedule("missing"));
    }

    struct OperationFinished(Result<u32, String>);
    impl Event for OperationFinished {}

    #[test]
    fn result_is_queued_and_read_on_the_next_tick() {
        let mut app = App::from_parts(World::new(), vec![]);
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
        let mut app = App::from_parts(World::new(), vec![]);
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
        App::from_parts(
            World::new(),
            vec![Schedule::new("update"), Schedule::new(Once("update"))],
        );
    }
}
