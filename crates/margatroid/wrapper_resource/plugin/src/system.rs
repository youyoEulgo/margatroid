use sekaio::World;
use wrapper_resource_core::ImportWrapper;

use crate::handler::{handle_import, handle_import_result};
use crate::types::{WrapperImportResult, ImportTaskError};

/// Reads the wrapper script within the configured limit and returns its validated canonical path.
#[sekaio::async_task(emits(WrapperImportResult))]
enum ImportWrapperTask {}

/// Dispatches wrapper validation and rechecks the owner and cancellation before publishing the path.
#[sekaio::system(on(ImportWrapper, WrapperImportResult), spawns(ImportWrapperTask))]
pub fn wrapper_import_system(world: &mut World) {
    let requests = world
        .event_reader::<ImportWrapper>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let results = world
        .event_reader::<WrapperImportResult>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_import(world, request);
    }
    for result in results {
        match result.0 {
            Ok(output) => handle_import_result(world, Ok(output)),
            Err(ImportTaskError::Validation(error)) => handle_import_result(world, Err(error)),
            Err(ImportTaskError::Runtime) => {} // The owned guard completed the original reply.
        }
    }
}
