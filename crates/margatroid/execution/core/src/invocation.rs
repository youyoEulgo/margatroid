use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Invocation {
    Inference {
        turn: Option<String>,
        tag: Option<Map<String, Value>>,
    },
    ToolCall {
        turn: Option<String>,
    },
}

impl Invocation {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Inference { .. } => "inference",
            Self::ToolCall { .. } => "toolcall",
        }
    }

    pub fn parse(name: &str, mut options: Map<String, Value>) -> Result<Self, &'static str> {
        let turn = match options.remove("turn") {
            None => None,
            Some(Value::String(s))
                if !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control) =>
            {
                Some(s)
            }
            _ => return Err("invalid turn"),
        };
        let step = match name {
            "inference" => Invocation::Inference {
                turn,
                tag: match options.remove("tag") {
                    None => None,
                    Some(Value::Object(tag)) => Some(tag),
                    _ => return Err("tag must be an object"),
                },
            },
            "toolcall" => Invocation::ToolCall { turn },
            _ => return Err("unknown invocation"),
        };
        if !options.is_empty() {
            return Err("unknown invocation option");
        }
        Ok(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invocation_options_are_strict() {
        assert!(Invocation::parse("eval", Map::new()).is_err());
        for (name, options) in [
            ("toolcall", serde_json::json!({"tag":{}})),
            ("inference", serde_json::json!({"turn":""})),
            ("inference", serde_json::json!({"tag":[]})),
        ] {
            assert!(Invocation::parse(name, options.as_object().unwrap().clone()).is_err());
        }
        for name in ["inference", "toolcall"] {
            assert_eq!(Invocation::parse(name, Map::new()).unwrap().name(), name);
        }
    }
}
