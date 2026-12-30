use margatroid_message::MessageSequence;
use serde_json::{Map, Value};
use std::{future::Future, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub enum EffectStep {
    Inference {
        turn: Option<String>,
        tag: Option<Map<String, Value>>,
    },
    ToolCall {
        turn: Option<String>,
    },
}

impl EffectStep {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Inference { .. } => "inference",
            Self::ToolCall { .. } => "toolcall",
        }
    }
}

/// A reusable plan. No execution state or input message is retained here.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect(Arc<[Arc<EffectStep>]>);

#[derive(Debug, PartialEq)]
pub struct EffectFailure<E> {
    pub stage: &'static str,
    pub step: usize,
    pub error: E,
}

impl EffectStep {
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
            "inference" => EffectStep::Inference {
                turn,
                tag: match options.remove("tag") {
                    None => None,
                    Some(Value::Object(tag)) => Some(tag),
                    _ => return Err("tag must be an object"),
                },
            },
            "toolcall" => EffectStep::ToolCall { turn },
            _ => return Err("unknown effect"),
        };
        if !options.is_empty() {
            return Err("unknown effect option");
        }
        Ok(step)
    }
}

impl Effect {
    pub fn new(name: &str, options: Map<String, Value>) -> Result<Self, &'static str> {
        Ok(Self(Arc::new([Arc::new(EffectStep::parse(
            name, options,
        )?)])))
    }

    pub fn then(&self, next: &Self) -> Result<Self, &'static str> {
        if self.0.len() + next.0.len() > 256 {
            return Err("effect pipeline exceeds 256 steps");
        }
        Ok(Self(self.0.iter().chain(next.0.iter()).cloned().collect()))
    }

    pub async fn run<T, E, F, Fut>(
        &self,
        mut input: MessageSequence<T>,
        mut execute: F,
    ) -> Result<MessageSequence<T>, EffectFailure<E>>
    where
        F: FnMut(Arc<EffectStep>, MessageSequence<T>) -> Fut,
        Fut: Future<Output = Result<MessageSequence<T>, E>>,
    {
        for (index, step) in self.0.iter().enumerate() {
            input = execute(step.clone(), input)
                .await
                .map_err(|error| EffectFailure {
                    stage: step.name(),
                    step: index + 1,
                    error,
                })?;
        }
        Ok(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_composition_are_strict() {
        assert!(Effect::new("eval", Map::new()).is_err());
        assert!(Effect::new(
            "toolcall",
            Map::from_iter([("tag".into(), serde_json::json!({}))])
        )
        .is_err());
        let a = Effect::new("inference", Map::new()).unwrap();
        let b = Effect::new("toolcall", Map::new()).unwrap();
        assert_eq!(a.then(&b).unwrap().then(&a), a.then(&b.then(&a).unwrap()));
        let mut long = a;
        for _ in 0..8 {
            long = long.then(&long).unwrap();
        }
        assert!(long.then(&b).is_err());
    }

    #[tokio::test]
    async fn failure_stops_the_pipeline_without_consuming_it() {
        let infer = Effect::new("inference", Map::new()).unwrap();
        let tools = Effect::new("toolcall", Map::new()).unwrap();
        let pipe = infer.then(&tools).unwrap().then(&infer).unwrap();
        for _ in 0..2 {
            let mut calls = Vec::new();
            let failure = pipe
                .run(MessageSequence::new(vec![]), |step, message| {
                    calls.push(step.name());
                    std::future::ready(if step.name() == "toolcall" {
                        Err("closed")
                    } else {
                        Ok(message)
                    })
                })
                .await
                .unwrap_err();
            assert_eq!(calls, ["inference", "toolcall"]);
            assert_eq!(
                failure,
                EffectFailure {
                    stage: "toolcall",
                    step: 2,
                    error: "closed"
                }
            );
        }
    }
}
