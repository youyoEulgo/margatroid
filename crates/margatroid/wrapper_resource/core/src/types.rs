use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct WrapperInput {
    pub script: String,
    pub origin: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrapperReadLimits {
    pub script_bytes: usize,
}

impl Default for WrapperReadLimits {
    fn default() -> Self {
        Self {
            script_bytes: 8 * 1024 * 1024,
        }
    }
}
