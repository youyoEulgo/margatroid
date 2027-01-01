//! Schedule labels and wake handles for Sekaio frame drivers.

mod error;
mod resource;

pub use error::RuntimeError;
pub use resource::{RuntimeEventSender, RuntimeHandle, RuntimeMode, RuntimeState, WorldEventExt};

macro_rules! phase {
    ($label:ident, $name:literal, $once:literal) => {
        #[derive(Clone, Copy, Debug)]
        pub struct $label;
        impl $label {
            pub const NAME: &'static str = $name;
        }
        impl crate::ScheduleLabel for $label {
            fn name(&self) -> &str {
                Self::NAME
            }
            fn once(&self) -> bool {
                $once
            }
        }
    };
}
phase!(Startup, "startup", true);
phase!(PreUpdate, "pre_update", false);
phase!(Update, "update", false);
phase!(PostUpdate, "post_update", false);
