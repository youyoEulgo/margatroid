mod block;
pub use block::{BlockInput, BlockOperation, MessageInput};
mod error;
mod expression;
mod gateway;
mod invocation;
pub use gateway::{
    ExecutionGateway, HostAction, HostCall, HostOutput, MessageAction, MessageCall, MessageFailure,
};
mod types;

pub use error::{ExecutionError, ExecutionErrorKind};
pub use expression::{Expression, Reference};
pub use invocation::Invocation;
pub use types::*;

fn invalid(message: &str) -> ExecutionError {
    ExecutionError::new(ExecutionErrorKind::ParseFailed, message)
}
pub fn validate_identifier(value: &str) -> Result<(), ExecutionError> {
    let mut chars = value.bytes();
    if !chars
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !chars.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(invalid("invalid identifier"));
    }
    Ok(())
}
