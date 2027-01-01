use sekaio::World;
use tool_resource_core::ImportTool;

use crate::handler::{handle_import, handle_import_result};
use crate::types::{ToolImportResult, ImportTaskError};

/// Reads and validates a tool file off the World thread and returns its metadata and script path.
#[sekaio::async_task(emits(ToolImportResult))]
enum ImportToolTask {}

/// Dispatches tool validation and rechecks the owner and cancellation before registering the tool.
#[sekaio::system(on(ImportTool, ToolImportResult), spawns(ImportToolTask))]
pub fn tool_import_system(world: &mut World) {
    let requests = world
        .event_reader::<ImportTool>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let results = world
        .event_reader::<ToolImportResult>()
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
