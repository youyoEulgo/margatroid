use std::fmt;
use std::io;

#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncRuntimeError {
    AsyncRuntimePluginAlreadyInstalled,
    ExecutorThreadStartFailed { source: io::Error },
    ExecutorRuntimeBuildFailed { source: io::Error },
    ExecutorDisconnected,
    NotAccepting,
    ExecutorPanicked,
}

impl AsyncRuntimeError {
    pub(crate) fn panic(self) -> ! {
        panic!("{self}")
    }
}

impl fmt::Display for AsyncRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AsyncRuntimePluginAlreadyInstalled => {
                formatter.write_str("AsyncRuntimePlugin is already installed")
            }
            Self::ExecutorThreadStartFailed { source } => {
                write!(formatter, "failed to start async executor thread: {source}")
            }
            Self::ExecutorRuntimeBuildFailed { source } => {
                write!(
                    formatter,
                    "failed to build async executor runtime: {source}"
                )
            }
            Self::ExecutorDisconnected => formatter.write_str("async executor is disconnected"),
            Self::NotAccepting => formatter.write_str("async executor is draining or closed"),
            Self::ExecutorPanicked => formatter.write_str("async executor thread panicked"),
        }
    }
}

impl std::error::Error for AsyncRuntimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ExecutorThreadStartFailed { source }
            | Self::ExecutorRuntimeBuildFailed { source } => Some(source),
            _ => None,
        }
    }
}
