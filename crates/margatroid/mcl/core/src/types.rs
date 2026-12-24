#[derive(Clone, Debug)]
pub enum MclSource {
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
impl MclSource {
    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Entity { instance, .. } => instance.as_deref(),
            Self::External { .. } => None,
        }
    }
}
