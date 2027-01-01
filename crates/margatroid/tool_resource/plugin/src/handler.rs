use sekaio::World;
use tool_resource_core::{ImportTool, ToolResourceError, ToolResourceErrorKind as Kind, Tools};

pub(crate) fn handle_import(world: &mut World, request: ImportTool) {
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    let invalid = if !world.is_alive(request.owner) {
        Some(ToolResourceError::new(
            Kind::OwnerMissing,
            "owner entity is no longer alive",
        ))
    } else if !valid_alias(&request.alias) {
        Some(ToolResourceError::new(Kind::InvalidAlias, "alias must start with an ASCII letter or underscore and contain only letters, digits, underscores or hyphens"))
    } else if request.cancel.is_cancelled() {
        Some(ToolResourceError::new(Kind::Cancelled, "import cancelled"))
    } else {
        None
    };
    if let Some(error) = invalid {
        let _ = reply.send(Err(error));
        return;
    }
    let result = {
        if !world.contains_component::<Tools>(request.owner) {
            world.insert_component(request.owner, Tools::new());
        }
        world
            .get_component_mut::<Tools>(request.owner)
            .expect("owner collection must exist")
            .insert(request.alias.clone(), request.material.into_inner())
    };
    let _ = reply.send(result.map_err(|mut error: ToolResourceError| {
        error.message = format!("alias {}: {}", request.alias, error.message);
        error
    }));
}

fn valid_alias(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
