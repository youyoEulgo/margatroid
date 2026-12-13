use std::fs;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Component;
use std::sync::{Arc, Mutex};

use app_runtime_plugin::WorldEventExt;
use async_runtime_plugin::AsyncRuntimeHandle;
use closure_plugin::ClosureEvent;
use core_plugin::World;
use tool_resource_core::{
    read_tool, ImportTool, ToolEntry, ToolResourceError, ToolResourceErrorKind as Kind, Tools,
};

use crate::types::{ImportContext, ImportError, ImportOutput, ImportResult, ImportTaskError};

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
    let context = ImportContext {
        owner: request.owner,
        alias: request.alias,
        path: request.path,
        cancel: request.cancel,
        reply: Arc::new(Mutex::new(Some(reply))),
    };
    let fallback = context.clone();
    let guard = ImportReplyGuard(Some(context.clone()));
    let submission = catch_unwind(AssertUnwindSafe(|| {
        world.send_event(ClosureEvent::new(move |world| {
            let runtime = world
                .get_resource::<AsyncRuntimeHandle>()
                .expect("async runtime must exist");
            let sender = world.event_sender();
            runtime.spawn(async move {
                let result = tokio::spawn(async move {
                    let mut guard = guard;
                    let result = validate_import(context)
                        .await
                        .map_err(ImportTaskError::Validation);
                    guard.0 = None;
                    result
                })
                .await
                .unwrap_or_else(|error| Err(ImportTaskError::from(error)));
                sender.send_event(ImportResult(result));
            });
        }));
    }));
    if submission.is_err() {
        let error =
            ToolResourceError::new(Kind::WorkerFailed, "failed to submit resource validation")
                .with_path(&fallback.path);
        respond(&fallback, Err(error));
    }
}

pub(crate) fn handle_import_result(world: &mut World, result: Result<ImportOutput, ImportError>) {
    let (context, validated) = match result {
        Ok(output) => (
            output.context,
            Ok(ToolEntry {
                owner_agent: None,
                description: output.description,
                input_schema: output.input_schema,
                script_path: output.script_path,
                owner_task_id: None,
                binding: None,
            }),
        ),
        Err(error) => (error.context, Err(error.error)),
    };
    let Some(reply) = context
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    let result = if !world.is_alive(context.owner) {
        Err(ToolResourceError::new(
            Kind::OwnerMissing,
            "owner entity is no longer alive",
        ))
    } else if context.cancel.is_cancelled() {
        Err(ToolResourceError::new(
            Kind::Cancelled,
            "import cancelled before publication",
        ))
    } else {
        validated.and_then(|entry| {
            if !world.contains_component::<Tools>(context.owner) {
                world.insert_component(context.owner, Tools::new());
            }
            world
                .get_component_mut::<Tools>(context.owner)
                .expect("owner collection must exist")
                .insert(context.alias.clone(), entry)
        })
    };
    let result = result.map_err(|mut error| {
        error.message = format!("alias {}: {}", context.alias, error.message);
        error
    });
    let _ = reply.send(result);
}

// Validation errors retain the owned request and its original reply for asynchronous handoff.
#[allow(clippy::result_large_err)]
async fn validate_import(context: ImportContext) -> Result<ImportOutput, ImportError> {
    let path = context.path.clone();
    let cancel = context.cancel.clone();
    let worker = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(
                ToolResourceError::new(Kind::Cancelled, "import cancelled").with_path(&path)
            );
        }
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(ToolResourceError::new(
                Kind::InvalidPath,
                "entry path must be absolute without parent traversal",
            )
            .with_path(&path));
        }
        let canonical = fs::canonicalize(&path).map_err(|error| {
            let kind = if error.kind() == io::ErrorKind::NotFound {
                Kind::FileMissing
            } else {
                Kind::ReadFailed
            };
            ToolResourceError::new(kind, error.to_string()).with_path(&path)
        })?;
        let input = read_tool(&canonical)?;
        Ok((input.description, input.input_schema, input.script_path))
    });
    let result = match worker.await {
        Ok(result) => result,
        Err(_) => Err(ToolResourceError::new(
            Kind::WorkerFailed,
            "resource validation worker failed",
        )
        .with_path(&context.path)),
    };
    match result {
        Ok((description, input_schema, script_path)) => Ok(ImportOutput {
            context,
            description,
            input_schema,
            script_path,
        }),
        Err(error) => Err(ImportError { context, error }),
    }
}

fn valid_alias(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn respond(context: &ImportContext, result: Result<(), ToolResourceError>) {
    if let Some(reply) = context
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    {
        let _ = reply.send(result);
    }
}

struct ImportReplyGuard(Option<ImportContext>);
impl Drop for ImportReplyGuard {
    fn drop(&mut self) {
        if let Some(context) = self.0.take() {
            respond(
                &context,
                Err(ToolResourceError::new(
                    Kind::WorkerFailed,
                    "resource validation task failed before returning its result",
                )
                .with_path(&context.path)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_task_panic_preserves_worker_failed_reply() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (reply, receiver) = tokio::sync::oneshot::channel();
            let mut world = World::new();
            let context = ImportContext {
                owner: world.spawn(),
                alias: "sample".into(),
                path: "/validation/panic".into(),
                cancel: Default::default(),
                reply: Arc::new(Mutex::new(Some(reply))),
            };
            let guard = ImportReplyGuard(Some(context));
            let error = tokio::spawn(async move {
                let _guard = guard;
                panic!("validation task panic");
            })
            .await
            .unwrap_err();
            assert!(error.is_panic());
            assert!(matches!(
                ImportTaskError::from(error),
                ImportTaskError::Runtime
            ));
            let error = receiver.await.unwrap().unwrap_err();
            assert_eq!(error.kind, Kind::WorkerFailed);
            assert_eq!(error.path, Some("/validation/panic".into()));
        });
    }
}
