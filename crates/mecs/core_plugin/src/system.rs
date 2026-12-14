use std::any::TypeId;

use crate::{Event, World};

pub trait System: Send + 'static {
    /// Called once at registration, before any runs.
    fn input(&self, input: &mut SystemInput);
    fn run(&mut self, world: &mut World);
}

#[derive(Default, Clone)]
pub struct SystemInput {
    pub(crate) events: Vec<TypeId>,
    pub(crate) always: bool,
}

impl SystemInput {
    /// Activate on any declared event and permit reading it.
    pub fn on<E: Event>(&mut self) -> &mut Self {
        assert!(!self.always, "cannot combine always and on");
        let id = TypeId::of::<E>();
        if !self.events.contains(&id) {
            self.events.push(id);
        }
        self
    }

    /// Run whenever the schedule runs, without event read access.
    pub fn always(&mut self) -> &mut Self {
        assert!(self.events.is_empty(), "cannot combine always and on");
        self.always = true;
        self
    }
}

/// Wrap a function or closure and declare its inputs with `.on::<E>()` or `.always()`.
///
/// ```compile_fail
/// core_plugin::Schedule::new().add_system(|_: &mut core_plugin::World| {});
/// ```
pub fn system<F: FnMut(&mut World) + Send + 'static>(f: F) -> FunctionSystem<F> {
    FunctionSystem {
        f,
        input: SystemInput::default(),
    }
}

pub struct FunctionSystem<F> {
    f: F,
    input: SystemInput,
}

impl<F> FunctionSystem<F> {
    pub fn on<E: Event>(mut self) -> Self {
        self.input.on::<E>();
        self
    }

    pub fn always(mut self) -> Self {
        self.input.always();
        self
    }
}

impl<F> System for FunctionSystem<F>
where
    F: FnMut(&mut World) + Send + 'static,
{
    fn input(&self, input: &mut SystemInput) {
        input.clone_from(&self.input);
    }

    fn run(&mut self, world: &mut World) {
        (self.f)(world);
    }
}
