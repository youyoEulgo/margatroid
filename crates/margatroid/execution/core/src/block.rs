use crate::Expression;
use margatroid_message::MessageSequence;

/// A fixed sequence or a selection resolved against the current transaction view.
#[derive(Clone, Debug)]
pub enum MessageInput {
    Messages(MessageSequence),
    Expression(Expression),
}

pub use MessageInput as BlockInput;

/// Only mutations of the current working index can participate. No nesting,
/// snapshot publication, external effects, or intermediate Lua results.
#[derive(Clone, Debug)]
pub enum BlockOperation {
    Create {
        blocks: Vec<String>,
    },
    Set {
        block: String,
        messages: BlockInput,
    },
    Append {
        block: String,
        messages: BlockInput,
    },
    Insert {
        block: String,
        index: i64,
        messages: BlockInput,
    },
    Remove {
        block: String,
        start: i64,
        end: i64,
    },
    Clear {
        block: String,
    },
    Move {
        from: String,
        to: String,
    },
}
