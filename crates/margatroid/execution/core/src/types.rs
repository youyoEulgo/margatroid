#[derive(Clone, Debug)]
pub enum ExecutionSource {
    Entity {
        entity: core_plugin::Entity,
        address: String,
        instance: Option<String>,
    },
    External {
        identity: String,
        cancel: tokio_util::sync::CancellationToken,
    },
}
impl ExecutionSource {
    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Entity { instance, .. } => instance.as_deref(),
            Self::External { .. } => None,
        }
    }
}
