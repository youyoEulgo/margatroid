mod components;
mod error;
mod events;
pub mod types;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sekaio::{Entity, World};

pub use components::{RegistrationBinding, RegistrationId, Tools};
pub use error::{ToolResourceError, ToolResourceErrorKind};
pub use events::{ImportTool, ImportToolReply, ValidatedTool};
pub use types::{
    InjectedToolDefinition, RegisterToolsRequest, TaskReference, ToolEntry, ToolInput,
};

use ToolResourceErrorKind as Kind;

pub trait WorldToolResourceExt {
    fn tool_entry(&self, owner: Entity, alias: &str) -> Result<&ToolEntry, ToolResourceError>;
    fn tool_path(&self, owner: Entity, alias: &str) -> Result<&Path, ToolResourceError>;
}

impl WorldToolResourceExt for World {
    fn tool_path(&self, owner: Entity, alias: &str) -> Result<&Path, ToolResourceError> {
        Ok(self.tool_entry(owner, alias)?.script_path.as_path())
    }

    fn tool_entry(&self, owner: Entity, alias: &str) -> Result<&ToolEntry, ToolResourceError> {
        if !self.is_alive(owner) {
            return Err(ToolResourceError::new(
                Kind::OwnerMissing,
                "owner entity is no longer alive",
            ));
        }
        validate_alias(alias)?;
        self.get_component::<Tools>(owner)
            .and_then(|entries| entries.get(alias))
            .ok_or_else(|| {
                ToolResourceError::new(Kind::AliasMissing, format!("unregistered alias {alias}"))
            })
    }
}

fn validate_alias(alias: &str) -> Result<(), ToolResourceError> {
    let mut bytes = alias.bytes();
    if !bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ToolResourceError::new(Kind::InvalidAlias, "invalid alias"));
    }
    Ok(())
}

fn io_error(path: &Path, error: io::Error) -> ToolResourceError {
    let kind = if error.kind() == io::ErrorKind::NotFound {
        Kind::FileMissing
    } else {
        Kind::ReadFailed
    };
    ToolResourceError::new(kind, error.to_string()).with_path(path)
}

fn canonical_file(path: &Path) -> Result<PathBuf, ToolResourceError> {
    let canonical = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
    if !fs::metadata(&canonical)
        .map_err(|error| io_error(path, error))?
        .is_file()
    {
        return Err(
            ToolResourceError::new(Kind::InvalidPath, "expected a regular file").with_path(path),
        );
    }
    Ok(canonical)
}

fn read_text(path: &Path) -> Result<String, ToolResourceError> {
    let canonical = canonical_file(path)?;
    let bytes = fs::read(&canonical).map_err(|error| io_error(path, error))?;
    String::from_utf8(bytes)
        .map_err(|_| ToolResourceError::new(Kind::InvalidUtf8, "file is not UTF-8").with_path(path))
}

fn sibling(entry: &Path, name: &str) -> Result<PathBuf, ToolResourceError> {
    let directory = entry.parent().ok_or_else(|| {
        ToolResourceError::new(Kind::InvalidPath, "entry has no parent").with_path(entry)
    })?;
    let candidate = canonical_file(&directory.join(name))?;
    if !candidate.starts_with(directory) {
        return Err(ToolResourceError::new(
            Kind::InvalidPath,
            "resource file escapes entry directory",
        )
        .with_path(candidate));
    }
    Ok(candidate)
}

pub fn read_tool(path: &Path) -> Result<ToolInput, ToolResourceError> {
    let origin = canonical_file(path)?;
    let directory = std::fs::canonicalize(
        path.parent()
            .ok_or_else(|| ToolResourceError::new(Kind::InvalidPath, "entry has no parent"))?,
    )
    .map_err(|error| io_error(path, error))?;
    if !origin.starts_with(&directory) {
        return Err(ToolResourceError::new(
            Kind::InvalidPath,
            "resource file escapes entry directory",
        )
        .with_path(origin));
    }
    read_tool_files(
        &sibling(&origin, "description.md")?,
        &sibling(&origin, "input.schema.json")?,
        &origin,
    )
}

pub fn read_description(path: &Path) -> Result<String, ToolResourceError> {
    let description = read_text(path)?;
    if description.trim().is_empty() {
        return Err(ToolResourceError::new(
            Kind::InvalidDefinition,
            "description must be nonempty",
        )
        .with_path(path));
    }
    Ok(description)
}

pub fn read_input_schema(path: &Path) -> Result<serde_json::Value, ToolResourceError> {
    let input_schema = serde_json::from_str(&read_text(path)?).map_err(|error| {
        ToolResourceError::new(Kind::InvalidDefinition, error.to_string()).with_path(path)
    })?;
    validate_schema(&input_schema).map_err(|error| error.with_path(path))?;
    Ok(input_schema)
}

pub fn read_tool_definition(
    description_path: &Path,
    schema_path: &Path,
) -> Result<(String, serde_json::Value), ToolResourceError> {
    Ok((
        read_description(description_path)?,
        read_input_schema(schema_path)?,
    ))
}

pub fn read_injected_definition(
    definition: &InjectedToolDefinition,
) -> Result<(String, serde_json::Value), ToolResourceError> {
    let invalid = || {
        ToolResourceError::new(
            Kind::InvalidDefinition,
            "provide exactly one description source and exactly one schema source",
        )
    };
    let validate_path = |path: &Path| -> Result<(), ToolResourceError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(ToolResourceError::new(
                Kind::InvalidPath,
                "tool file path must be absolute without parent traversal",
            )
            .with_path(path));
        }
        Ok(())
    };
    validate_path(&definition.script_path)?;
    let description = match (&definition.description, &definition.description_path) {
        (Some(value), None) if !value.trim().is_empty() => value.clone(),
        (None, Some(path)) => {
            validate_path(path)?;
            read_description(path)?
        }
        _ => return Err(invalid()),
    };
    let input_schema = match (&definition.input_schema, &definition.schema_path) {
        (Some(value), None) => {
            validate_schema(value)?;
            value.clone()
        }
        (None, Some(path)) => {
            validate_path(path)?;
            read_input_schema(path)?
        }
        _ => return Err(invalid()),
    };
    Ok((description, input_schema))
}

pub fn read_tool_files(
    description_path: &Path,
    schema_path: &Path,
    script_path: &Path,
) -> Result<ToolInput, ToolResourceError> {
    for path in [description_path, schema_path, script_path] {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(ToolResourceError::new(
                Kind::InvalidPath,
                "tool file path must be absolute without parent traversal",
            )
            .with_path(path));
        }
    }
    let description_path = canonical_file(description_path)?;
    let schema_path = canonical_file(schema_path)?;
    let script_path = canonical_file(script_path)?;
    let (description, input_schema) = read_tool_definition(&description_path, &schema_path)?;
    let program = read_text(&script_path)?;
    Ok(ToolInput {
        description,
        input_schema,
        program,
        origin: script_path.clone(),
        description_path,
        schema_path,
        script_path,
    })
}

fn validate_schema(input_schema: &serde_json::Value) -> Result<(), ToolResourceError> {
    if !input_schema.is_object() {
        return Err(ToolResourceError::new(
            Kind::InvalidDefinition,
            "schema must be a JSON object",
        ));
    }
    if has_external_reference(input_schema) {
        return Err(ToolResourceError::new(
            Kind::InvalidDefinition,
            "external schema references are not allowed",
        ));
    }
    jsonschema::options()
        .with_retriever(NoExternalSchema)
        .build(input_schema)
        .map_err(|_| {
            ToolResourceError::new(
                Kind::InvalidDefinition,
                "invalid schema or external schema reference",
            )
        })?;
    Ok(())
}

fn has_external_reference(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(entries) => entries.iter().any(|(key, value)| {
            (matches!(key.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef")
                && value
                    .as_str()
                    .is_some_and(|reference| !reference.starts_with('#')))
                || has_external_reference(value)
        }),
        serde_json::Value::Array(entries) => entries.iter().any(has_external_reference),
        _ => false,
    }
}

struct NoExternalSchema;

impl jsonschema::Retrieve for NoExternalSchema {
    fn retrieve(
        &self,
        _uri: &jsonschema::Uri<String>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("external schema references are not allowed".into())
    }
}
