use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{CoreError, ScheduleLabel, System, SystemInput, World};

type RegisteredSystem = (Box<dyn System>, Arc<[TypeId]>);

/// Configure systems here before moving the schedule into [`crate::App`].
///
/// ```compile_fail
/// use sekaio::{Schedule, World};
/// Schedule::new("update").run(&mut World::new());
/// ```
///
/// ```compile_fail
/// let _: sekaio::Schedule = Default::default();
/// ```
pub struct Schedule {
    name: String,
    once: bool,
    #[cfg(feature = "inspector")]
    definition: Option<crate::Descriptor>,
    #[cfg(feature = "inspector")]
    info: Vec<crate::SystemInfo>,
    runtime: RuntimeSchedule,
}

#[derive(Default)]
struct RuntimeSchedule {
    systems: Vec<RegisteredSystem>,
    by_event: HashMap<TypeId, Vec<usize>>,
    unconditional: Vec<usize>,
    active: Vec<usize>,
}

impl Schedule {
    pub fn new(label: impl ScheduleLabel) -> Self {
        Self {
            name: label.name().into(),
            once: label.once(),
            #[cfg(feature = "inspector")]
            definition: label.definition_info(),
            #[cfg(feature = "inspector")]
            info: Vec::new(),
            runtime: RuntimeSchedule::default(),
        }
    }

    /// Append one registration. Matching multiple inputs still runs it only once per tick.
    ///
    /// # Panics
    /// A recurring system must declare event inputs or explicitly run `always`.
    pub fn add_system<S: System>(&mut self, system: S) -> &mut Self {
        let mut input = SystemInput::default();
        system.input(&mut input);
        #[cfg(feature = "inspector")]
        let info = crate::SystemInfo {
            name: system.debug_name(),
            definition: system.definition_info(),
            always: input.events.is_empty(),
            inputs: input.names,
        };
        let runtime = &mut self.runtime;
        let index = runtime.systems.len();
        if input.events.is_empty() {
            assert!(
                self.once || input.always,
                "recurring system requires on or always"
            );
            runtime.unconditional.push(index);
        } else {
            for &id in &input.events {
                runtime.by_event.entry(id).or_default().push(index);
            }
        }
        #[cfg(feature = "inspector")]
        self.info.push(info);
        runtime
            .systems
            .push((Box::new(system), input.events.into()));
        self
    }
}

impl RuntimeSchedule {
    fn select(
        unconditional: &[usize],
        by_event: &HashMap<TypeId, Vec<usize>>,
        events: &[TypeId],
        active: &mut Vec<usize>,
    ) {
        active.clear();
        active.extend_from_slice(unconditional);
        for id in events {
            if let Some(indices) = by_event.get(id) {
                active.extend_from_slice(indices);
            }
        }
        active.sort_unstable();
        active.dedup();
    }

    fn execute(
        &mut self,
        world: &mut World,
        #[cfg(feature = "inspector")] info: &crate::ScheduleInfo,
        #[cfg(feature = "inspector")] executed: &mut Vec<crate::Execution>,
    ) {
        Self::select(
            &self.unconditional,
            &self.by_event,
            world.active_events(),
            &mut self.active,
        );
        for &index in &self.active {
            let (system, reads) = &mut self.systems[index];
            #[cfg(feature = "inspector")]
            let start = std::time::Instant::now();
            world.run_system(
                system.as_mut(),
                Arc::clone(reads),
                #[cfg(feature = "inspector")]
                &info.systems[index],
            );
            #[cfg(feature = "inspector")]
            {
                let elapsed = start.elapsed();
                executed.push(crate::Execution {
                    system: crate::SystemSlot {
                        schedule: info.name.clone(),
                        index,
                        name: info.systems[index].name,
                    },
                    elapsed,
                });
            }
        }
    }
}

struct PlannedSchedule {
    name: String,
    once: bool,
    #[cfg(feature = "inspector")]
    assembly_index: usize,
    runtime: RuntimeSchedule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScheduleSnapshot {
    pub registered_systems: usize,
    pub active_systems: usize,
    pub total_frames: u64,
}

pub(crate) struct SchedulePlan {
    #[cfg(feature = "inspector")]
    pub(crate) executed: Vec<crate::Execution>,
    pub(crate) snapshot: ScheduleSnapshot,
    warned: HashSet<TypeId>,
    schedules: Vec<PlannedSchedule>,
    #[cfg(feature = "inspector")]
    pub(crate) assembly: crate::Assembly,
}

impl SchedulePlan {
    pub(crate) fn new(schedules: Vec<Schedule>) -> Self {
        let mut names = HashSet::new();
        let mut registered_systems = 0;
        for schedule in &schedules {
            if !names.insert(&schedule.name) {
                CoreError::ScheduleAlreadyExists {
                    name: schedule.name.clone(),
                }
                .panic();
            }
            registered_systems += schedule.runtime.systems.len();
        }
        #[cfg(feature = "inspector")]
        let mut assembly = crate::Assembly::default();
        let schedules = schedules
            .into_iter()
            .map(|schedule| {
                #[cfg(feature = "inspector")]
                let assembly_index = assembly.schedules.len();
                #[cfg(feature = "inspector")]
                assembly.schedules.push(crate::ScheduleInfo {
                    name: schedule.name.clone(),
                    once: schedule.once,
                    definition: schedule.definition,
                    systems: schedule.info,
                });
                PlannedSchedule {
                    name: schedule.name,
                    once: schedule.once,
                    runtime: schedule.runtime,
                    #[cfg(feature = "inspector")]
                    assembly_index,
                }
            })
            .collect();
        Self {
            schedules,
            #[cfg(feature = "inspector")]
            assembly,
            #[cfg(feature = "inspector")]
            executed: Vec::new(),
            snapshot: ScheduleSnapshot {
                registered_systems,
                ..Default::default()
            },
            warned: HashSet::new(),
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.schedules.iter().any(|s| s.name == name)
    }

    #[cfg(feature = "inspector")]
    pub(crate) fn predict(
        &self,
        events: HashSet<TypeId>,
        mut visit: impl FnMut(&str, usize, &'static str),
    ) -> usize {
        let events: Vec<_> = events.into_iter().collect();
        let mut active = Vec::new();
        let mut predicted = 0;
        for entry in &self.schedules {
            let info = &self.assembly.schedules[entry.assembly_index];
            let schedule = &entry.runtime;
            RuntimeSchedule::select(
                &schedule.unconditional,
                &schedule.by_event,
                &events,
                &mut active,
            );
            predicted += active.len();
            for &i in &active {
                visit(&entry.name, i, info.systems[i].name);
            }
        }
        predicted
    }

    pub(crate) fn has_listener(&self, id: &TypeId) -> bool {
        self.schedules
            .iter()
            .any(|s| s.runtime.by_event.contains_key(id))
    }

    pub(crate) fn run(&mut self, world: &mut World) {
        for id in world.active_events() {
            if !self.has_listener(id) {
                if let Some(name) = world.required_event_name(id) {
                    if self.warned.insert(*id) {
                        tracing::warn!(target: "sekaio::event", event = name, "event has no registered System");
                    }
                }
            }
        }
        #[cfg(feature = "inspector")]
        self.executed.clear();
        self.snapshot.active_systems = 0;
        for entry in &mut self.schedules {
            entry.runtime.execute(
                world,
                #[cfg(feature = "inspector")]
                &self.assembly.schedules[entry.assembly_index],
                #[cfg(feature = "inspector")]
                &mut self.executed,
            );
            self.snapshot.active_systems += entry.runtime.active.len();
        }
        if self.snapshot.total_frames == 0 {
            self.schedules.retain(|entry| !entry.once);
        }
        self.snapshot.total_frames = self.snapshot.total_frames.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::app::tests::Once;
    use crate::{system, Event};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn warnings_follow_delivery_and_are_local_to_each_plan() {
        struct Required;
        impl crate::Event for Required {}
        struct Optional;
        impl crate::Event for Optional {
            const REQUIRES_LISTENER: bool = false;
        }
        let mut world = World::new();
        let mut plan = SchedulePlan::new(vec![]);
        world.emit_event(Optional);
        world.tick();
        plan.run(&mut world);
        assert!(plan.warned.is_empty());
        for _ in 0..2 {
            world.emit_event(Required);
            world.tick();
            plan.run(&mut world);
            assert_eq!(plan.warned, HashSet::from([TypeId::of::<Required>()]));
            assert!(!world.event_reader::<Required>().is_empty());
        }
        let mut init = Schedule::new(Once("init"));
        init.add_system(crate::system(|_| {}).on::<Required>());
        let mut other = SchedulePlan::new(vec![init]);
        other.run(&mut world);
        assert!(other.warned.is_empty());
        other.run(&mut world);
        assert_eq!(other.warned, plan.warned);
    }

    #[test]
    fn first_run_preserves_mixed_registration_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut schedules = vec![
            Schedule::new("first"),
            Schedule::new(Once("startup")),
            Schedule::new("last"),
        ];
        for (schedule, value) in schedules.iter_mut().zip(1..=3) {
            let calls = Arc::clone(&calls);
            schedule.add_system(crate::system(move |_| calls.lock().unwrap().push(value)).always());
        }
        let mut plan = SchedulePlan::new(schedules);
        let mut world = World::new();
        plan.run(&mut world);
        plan.run(&mut world);

        assert_eq!(*calls.lock().unwrap(), [1, 2, 3, 1, 3]);
    }

    #[test]
    fn panic_restores_outer_system_permissions_then_unrestricted_reads() {
        struct Updated;
        impl Event for Updated {}
        struct Other;
        impl Event for Other {}
        let mut inner = Schedule::new("inner");
        inner.add_system(
            system(|world| {
                world.event_reader::<Updated>();
            })
            .always(),
        );
        let mut inner = SchedulePlan::new(vec![inner]);
        let mut outer = Schedule::new("outer");
        outer.add_system(
            system(move |world| {
                assert!(catch_unwind(AssertUnwindSafe(|| inner.run(world))).is_err());
                assert_eq!(world.event_reader::<Updated>().len(), 1);
                assert!(
                    catch_unwind(AssertUnwindSafe(|| world.event_reader::<Other>().len())).is_err()
                );
            })
            .on::<Updated>(),
        );
        let mut world = World::new();
        world.emit_event(Updated);
        world.advance_event_frame();
        SchedulePlan::new(vec![outer]).run(&mut world);
        assert!(world.event_reader::<Other>().is_empty());
        let mut failing = Schedule::new("failing");
        failing.add_system(system(|world| world.advance_event_frame()).always());
        assert!(catch_unwind(AssertUnwindSafe(
            || SchedulePlan::new(vec![failing]).run(&mut world)
        ))
        .is_err());
        assert_eq!(world.event_reader::<Updated>().len(), 1);
    }
}
