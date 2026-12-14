use std::fs;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Component;
use std::sync::{Arc, Mutex};

use app_runtime_plugin::WorldEventExt;
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::World;
use sandbox_resource_core::{
    read_sandbox, ImportSandbox, SandboxResourceError, SandboxResourceErrorKind as Kind, Sandboxes,
};

use crate::types::{
    ImportConfig, ImportContext, ImportError, ImportOutput, ImportResult, ImportTaskError,
};

pub(crate) fn handle_import(world: &mut World, request: ImportSandbox) {
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    let invalid = if !world.is_alive(request.owner) {
        Some(SandboxResourceError::new(
            Kind::OwnerMissing,
            "owner entity is no longer alive",
        ))
    } else if !valid_alias(&request.alias) {
        Some(SandboxResourceError::new(Kind::InvalidAlias, "alias must start with an ASCII letter or underscore and contain only letters, digits, underscores or hyphens"))
    } else if request.cancel.is_cancelled() {
        Some(SandboxResourceError::new(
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
    let context = Arc::new(ImportContext {
        owner: request.owner,
        alias: request.alias,
        path: request.path,
        cancel: request.cancel,
        limits: world
            .get_resource::<ImportConfig>()
            .expect("resource import configuration must exist")
            .limits,
        reply: Arc::new(Mutex::new(Some(reply))),
    });
    let fallback = context.clone();
    let submission = catch_unwind(AssertUnwindSafe(|| {
        let runtime = world.get_resource::<AsyncRuntimeHandle>()?;
        let sender = world.event_sender();
        runtime
            .spawn(async move {
                let result = tokio::spawn(validate_import(context))
                    .await
                    .map_err(ImportTaskError::from)
                    .and_then(|result| result.map_err(ImportTaskError::Validation));
                sender.send_event(ImportResult(result));
            })
            .ok()
    }));
    if !matches!(submission, Ok(Some(()))) {
        let error =
            SandboxResourceError::new(Kind::WorkerFailed, "failed to submit resource validation")
                .with_path(&fallback.path);
        respond(&fallback, Err(error));
    }
}

pub(crate) fn handle_import_result(world: &mut World, result: Result<ImportOutput, ImportError>) {
    let (context, validated) = match result {
        Ok(output) => (output.context, Ok(output.path)),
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
        Err(SandboxResourceError::new(
            Kind::OwnerMissing,
            "owner entity is no longer alive",
        ))
    } else if context.cancel.is_cancelled() {
        Err(SandboxResourceError::new(
            Kind::Cancelled,
            "import cancelled before publication",
        ))
    } else {
        validated.map(|path| {
            if !world.contains_component::<Sandboxes>(context.owner) {
                world.insert_component(
                    context.owner,
                    Sandboxes::new(
                        world
                            .get_resource::<sandbox_resource_core::SandboxObserverFactory>()
                            .expect("resource sync binding required")
                            .for_owner(context.owner)
                            .0,
                    ),
                );
            }
            world
                .get_component_mut::<Sandboxes>(context.owner)
                .expect("owner collection must exist")
                .insert(context.alias.clone(), path);
        })
    };
    let result = result.map_err(|mut error| {
        error.message = format!("alias {}: {}", context.alias, error.message);
        error
    });
    let _ = reply.send(result);
}

#[allow(clippy::result_large_err)] // Preserve the owned request and its original reply on failure.
async fn validate_import(context: Arc<ImportContext>) -> Result<ImportOutput, ImportError> {
    let path = context.path.clone();
    let cancel = context.cancel.clone();
    let limits = context.limits;
    let worker = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(
                SandboxResourceError::new(Kind::Cancelled, "import cancelled").with_path(&path),
            );
        }
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(SandboxResourceError::new(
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
            SandboxResourceError::new(kind, error.to_string()).with_path(&path)
        })?;
        read_sandbox(&canonical, &limits)?;
        Ok(canonical)
    });
    let result = match worker.await {
        Ok(result) => result,
        Err(_) => Err(SandboxResourceError::new(
            Kind::WorkerFailed,
            "resource validation worker failed",
        )
        .with_path(&context.path)),
    };
    match result {
        Ok(path) => Ok(ImportOutput { context, path }),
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

fn respond(context: &ImportContext, result: Result<(), SandboxResourceError>) {
    if let Some(reply) = context
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    {
        let _ = reply.send(result);
    }
}

// Event snapshots share the context. Only the last drop can fail an unpublished import.
impl Drop for ImportContext {
    fn drop(&mut self) {
        respond(
            self,
            Err(SandboxResourceError::new(
                Kind::WorkerFailed,
                "resource validation task failed before returning its result",
            )
            .with_path(&self.path)),
        );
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
            let context = Arc::new(ImportContext {
                owner: world.spawn(),
                alias: "sample".into(),
                path: "/validation/panic".into(),
                cancel: Default::default(),
                limits: Default::default(),
                reply: Arc::new(Mutex::new(Some(reply))),
            });
            let error = tokio::spawn(async move {
                let _context = context;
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
