mod error;
mod install;
mod resource;

pub use error::RuntimeError;
pub use install::{AppRunExt, Runtime, WorldEventExt};
pub use resource::{RuntimeEventSender, RuntimeHandle, RuntimeMode, RuntimeState};

macro_rules! phase {
    ($label:ident, $name:ident, $once:literal) => {
        #[derive(Clone, Copy, Debug)]
        pub struct $label;
        impl sekaio_core::ScheduleLabel for $label {
            fn name(&self) -> &str {
                Runtime::$name
            }
            fn once(&self) -> bool {
                $once
            }
        }
    };
}
phase!(Startup, STARTUP, true);
phase!(PreUpdate, PRE_UPDATE, false);
phase!(Update, UPDATE, false);
phase!(PostUpdate, POST_UPDATE, false);

#[cfg(feature = "inspector")]
mod inspector;
#[cfg(feature = "inspector")]
pub use inspector::{
    InspectorBatch, InspectorCommand, InspectorError, InspectorExt, InspectorHandle,
    InspectorReply, InspectorTick,
};
