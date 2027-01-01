use sekaio::World;
use wrapper_resource_core::{
    ImportWrapper, WrapperResourceError, WrapperResourceErrorKind as Kind, Wrappers,
};

pub(crate) fn handle_import(world: &mut World, request: ImportWrapper) {
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    let invalid = if !world.is_alive(request.owner) {
        Some(WrapperResourceError::new(
            Kind::OwnerMissing,
            "owner entity is no longer alive",
        ))
    } else if !valid_alias(&request.alias) {
        Some(WrapperResourceError::new(
            Kind::InvalidAlias,
            "alias must start with an ASCII letter or underscore and contain only letters, digits, underscores or hyphens",
        ))
    } else if request.cancel.is_cancelled() {
        Some(WrapperResourceError::new(
            Kind::Cancelled,
            "import cancelled",
        ))
    } else {
        None
    };
    if let Some(error) = invalid {
        let _ = reply.send(Err(error));
        return;
    }
    if !world.contains_component::<Wrappers>(request.owner) {
        world.insert_component(
            request.owner,
            Wrappers::new(
                world
                    .get_resource::<wrapper_resource_core::WrapperObserverFactory>()
                    .expect("resource sync binding required")
                    .for_owner(request.owner)
                    .0,
            ),
        );
    }
    world
        .get_component_mut::<Wrappers>(request.owner)
        .expect("owner collection must exist")
        .insert(request.alias, request.material.into_inner());
    let _ = reply.send(Ok(()));
}

fn valid_alias(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
