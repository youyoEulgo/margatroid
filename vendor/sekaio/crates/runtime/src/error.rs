use std::fmt;

#[non_exhaustive]
#[derive(Debug)]
pub enum RuntimeError {
    InvalidFrameRate { frame_rate: u64 },
    RuntimeMissing,
    RuntimeAlreadyInstalled,
    RuntimeAlreadyRunning,
    WakeChannelDisconnected,
}

impl RuntimeError {
    pub(crate) fn panic(self) -> ! {
        panic!("{self}")
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrameRate { frame_rate } => {
                write!(
                    formatter,
                    "runtime frame rate must be greater than zero, got {frame_rate}"
                )
            }
            Self::RuntimeMissing => formatter.write_str("Runtime is not installed"),
            Self::RuntimeAlreadyInstalled => formatter.write_str("Runtime is already installed"),
            Self::RuntimeAlreadyRunning => {
                formatter.write_str("runtime has already started running")
            }
            Self::WakeChannelDisconnected => {
                formatter.write_str("runtime wake channel is disconnected")
            }
        }
    }
}

impl std::error::Error for RuntimeError {}
