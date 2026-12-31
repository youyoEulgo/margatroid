use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{System, SystemInput, World};

type RegisteredSystem = (Box<dyn System>, Arc<[TypeId]>);

#[derive(Default)]
pub struct Schedule {
    systems: Vec<RegisteredSystem>,
    #[cfg(feature = "inspector")]
    names: Vec<&'static str>,
    once: bool,
    by_event: HashMap<TypeId, Vec<usize>>,
    unconditional: Vec<usize>,
    active: Vec<usize>,
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_system<S: System>(&mut self, system: S) -> &mut Self {
        let mut input = SystemInput::default();
        system.input(&mut input);
        self.register(system, input);
        self
    }

    pub(crate) fn register<S: System>(&mut self, system: S, input: SystemInput) {
        let index = self.systems.len();
        if input.events.is_empty() {
            assert!(
                self.once || input.always,
                "recurring system requires on or always"
            );
            self.unconditional.push(index);
        } else {
            for &id in &input.events {
                self.by_event.entry(id).or_default().push(index);
            }
        }
        #[cfg(feature = "inspector")]
        self.names.push(system.debug_name());
        self.systems.push((Box::new(system), input.events.into()));
    }

    pub fn run(&mut self, world: &mut World) {
        self.execute(
            world,
            #[cfg(feature = "inspector")]
            None,
        );
    }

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

    #[cfg(feature = "inspector")]
    fn slot(&self, schedule: &str, index: usize) -> crate::SystemSlot {
        crate::SystemSlot {
            schedule: schedule.into(),
            index,
            name: self.names[index],
        }
    }

    fn execute(
        &mut self,
        world: &mut World,
        #[cfg(feature = "inspector")] mut trace: Option<(&str, &mut Vec<crate::Execution>)>,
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
            world.run_system(system.as_mut(), Arc::clone(reads));
            #[cfg(feature = "inspector")]
            if let Some((name, out)) = &mut trace {
                let elapsed = start.elapsed();
                out.push(crate::Execution {
                    system: self.slot(name, index),
                    elapsed,
                });
            }
        }
    }
}

type RunPlan = fn(&mut SchedulePlan, &mut World);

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
    first_plan: Vec<(bool, usize)>,
    once: Vec<(String, Schedule)>,
    recurring: Vec<(String, Schedule)>,
    started: bool,
    run_plan: RunPlan,
}

impl SchedulePlan {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(feature = "inspector")]
            executed: Vec::new(),
            first_plan: Vec::new(),
            snapshot: ScheduleSnapshot::default(),
            warned: HashSet::new(),
            once: Vec::new(),
            recurring: Vec::new(),
            started: false,
            run_plan: Self::first_run,
        }
    }

    pub(crate) fn add_schedule(&mut self, name: String) -> bool {
        if self.started || self.contains(&name) {
            return false;
        }
        self.first_plan.push((false, self.recurring.len()));
        self.recurring.push((name, Schedule::new()));
        true
    }

    pub(crate) fn add_once_schedule(&mut self, name: String) -> bool {
        if self.started || self.contains(&name) {
            return false;
        }
        self.first_plan.push((true, self.once.len()));
        self.once.push((
            name,
            Schedule {
                once: true,
                ..Schedule::new()
            },
        ));
        true
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.once.iter().any(|(current, _)| current == name)
            || self.recurring.iter().any(|(current, _)| current == name)
    }

    pub(crate) fn is_started(&self) -> bool {
        self.started
    }

    pub(crate) fn schedule_mut(&mut self, name: &str) -> Option<&mut Schedule> {
        if self.started {
            return None;
        }
        self.once
            .iter_mut()
            .chain(&mut self.recurring)
            .find(|(current, _)| current == name)
            .map(|(_, schedule)| schedule)
    }

    fn first_run(&mut self, world: &mut World) {
        for &(is_once, index) in &self.first_plan {
            let (_name, schedule) = if is_once {
                &mut self.once[index]
            } else {
                &mut self.recurring[index]
            };
            schedule.execute(
                world,
                #[cfg(feature = "inspector")]
                Some((_name, &mut self.executed)),
            );
            self.snapshot.active_systems += schedule.active.len();
        }
        self.first_plan.clear();
        self.once.clear();
        self.started = true;
        self.run_plan = Self::continued_run;
    }

    fn continued_run(&mut self, world: &mut World) {
        for (_name, schedule) in &mut self.recurring {
            schedule.execute(
                world,
                #[cfg(feature = "inspector")]
                Some((_name, &mut self.executed)),
            );
            self.snapshot.active_systems += schedule.active.len();
        }
    }

    #[cfg(feature = "inspector")]
    pub(crate) fn predict(
        &self,
        assembly: &crate::Assembly,
        events: HashSet<TypeId>,
        mut visit: impl FnMut(&str, usize, &'static str),
    ) -> usize {
        let events: Vec<_> = events.into_iter().collect();
        let mut active = Vec::new();
        let mut predicted = 0;
        let mut once = self.once.iter();
        let mut recurring = self.recurring.iter();
        for info in &assembly.schedules {
            let Some((name, schedule)) = (if info.once {
                once.next()
            } else {
                recurring.next()
            }) else {
                continue;
            };
            Schedule::select(
                &schedule.unconditional,
                &schedule.by_event,
                &events,
                &mut active,
            );
            predicted += active.len();
            for &i in &active {
                visit(name, i, schedule.names[i]);
            }
        }
        predicted
    }

    pub(crate) fn has_listener(&self, id: &TypeId) -> bool {
        self.recurring
            .iter()
            .chain(&self.once)
            .any(|(_, s)| s.by_event.contains_key(id))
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
        (self.run_plan)(self, world);
        self.snapshot.total_frames = self.snapshot.total_frames.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn warnings_follow_delivery_and_are_local_to_each_plan() {
        struct Required;
        impl crate::Event for Required {}
        struct Optional;
        impl crate::Event for Optional {
            const REQUIRES_LISTENER: bool = false;
        }
        let mut world = World::new();
        let mut plan = SchedulePlan::new();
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
        let mut other = SchedulePlan::new();
        other.add_once_schedule("init".into());
        other
            .schedule_mut("init")
            .unwrap()
            .add_system(crate::system(|_| {}).on::<Required>());
        other.run(&mut world);
        assert!(other.warned.is_empty());
        other.run(&mut world);
        assert_eq!(other.warned, plan.warned);
    }

    #[test]
    fn first_run_preserves_mixed_registration_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut plan = SchedulePlan::new();
        plan.add_schedule("first".into());
        plan.add_once_schedule("startup".into());
        plan.add_schedule("last".into());

        for (name, value) in [("first", 1), ("startup", 2), ("last", 3)] {
            let calls = Arc::clone(&calls);
            plan.schedule_mut(name)
                .unwrap()
                .add_system(crate::system(move |_| calls.lock().unwrap().push(value)).always());
        }

        let mut world = World::new();
        plan.run(&mut world);
        plan.run(&mut world);

        assert_eq!(*calls.lock().unwrap(), [1, 2, 3, 1, 3]);
    }
}
