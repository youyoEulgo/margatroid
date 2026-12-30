mod block;
pub use block::{BlockInput, BlockOperation, MessageInput};
mod effect;
mod error;
mod expression;
mod gateway;
pub use gateway::{
    HostAction, HostCall, HostOutput, MessageAction, MessageCall, MessageFailure, MessageGateway,
};
mod types;

pub use effect::{Effect, EffectFailure, EffectStep};
pub use error::{MclError, MclErrorKind};
pub use expression::{Expression, Reference};
pub use types::*;

fn invalid(message: &str) -> MclError {
    MclError::new(MclErrorKind::ParseFailed, message)
}
pub fn validate_identifier(value: &str) -> Result<(), MclError> {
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
