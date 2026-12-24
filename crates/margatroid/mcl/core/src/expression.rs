use crate::{MclError, MclErrorKind, invalid, validate_identifier};
use margatroid_message::MessageSequence;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const MAX_BYTES: usize = 16 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 1024;
const MAX_ITEMS: usize = 65_536;
const MAX_WORK: usize = 16 * MAX_ITEMS;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reference {
    Block(String),
    Resource(String),
}

#[derive(Clone, Debug)]
pub struct Expression {
    node: Arc<Node>,
    depth: usize,
    nodes: usize,
    bytes: usize,
}

#[derive(Debug)]
enum Node {
    Empty,
    Read(Reference),
    Concat(Expression, Expression),
    Index(Expression, i64),
    Slice(Expression, Option<i64>, Option<i64>),
}

impl Expression {
    pub fn parse(text: &str) -> Result<Self, MclError> {
        if text.len() > MAX_BYTES {
            return Err(invalid("expression too long"));
        }
        let mut parser = Parser(text);
        let result = parser.sum(0)?;
        if !parser.0.is_empty() {
            return Err(invalid("unexpected trailing expression input"));
        }
        Ok(result)
    }

    // Count both uses of a shared subtree before expanding it in any traversal.
    fn build(node: Node) -> Result<Self, MclError> {
        let (depth, nodes, bytes) = match &node {
            Node::Empty => (0, 1, 0),
            Node::Read(Reference::Block(s) | Reference::Resource(s)) => (0, 1, s.len()),
            Node::Concat(a, b) => (
                a.depth.max(b.depth) + 1,
                a.nodes + b.nodes + 1,
                a.bytes + b.bytes,
            ),
            Node::Index(a, _) | Node::Slice(a, _, _) => (a.depth + 1, a.nodes + 1, a.bytes),
        };
        if depth > MAX_DEPTH || nodes > MAX_NODES || bytes > MAX_BYTES {
            return Err(invalid("expression complexity limit exceeded"));
        }
        Ok(Self {
            node: Arc::new(node),
            depth,
            nodes,
            bytes,
        })
    }

    pub fn concat(&self, other: &Self) -> Result<Self, MclError> {
        Self::build(Node::Concat(self.clone(), other.clone()))
    }

    pub fn index(&self, index: i64) -> Result<Self, MclError> {
        Self::build(Node::Index(self.clone(), index))
    }

    pub fn slice(&self, start: Option<i64>, end: Option<i64>) -> Result<Self, MclError> {
        Self::build(Node::Slice(self.clone(), start, end))
    }

    pub fn references(&self) -> Vec<Reference> {
        let mut refs = BTreeSet::new();
        self.collect(&mut refs);
        refs.into_iter().cloned().collect()
    }

    fn collect<'a>(&'a self, refs: &mut BTreeSet<&'a Reference>) {
        match self.node.as_ref() {
            Node::Empty => {}
            Node::Read(key) => {
                refs.insert(key);
            }
            Node::Concat(a, b) => {
                a.collect(refs);
                b.collect(refs);
            }
            Node::Index(a, _) | Node::Slice(a, _, _) => a.collect(refs),
        }
    }

    /// Resolve each distinct source once. Composition never inspects an item.
    pub fn eval_with<T: Clone>(
        &self,
        mut read: impl FnMut(&Reference) -> Result<MessageSequence<T>, MclError>,
    ) -> Result<MessageSequence<T>, MclError> {
        let mut inputs = BTreeMap::new();
        let mut remaining = MAX_ITEMS;
        for key in self.references() {
            let sequence = read(&key)?;
            charge(&mut remaining, sequence.len())?;
            inputs.insert(key, sequence);
        }
        self.eval(&inputs)
    }

    pub fn eval<T: Clone>(
        &self,
        inputs: &BTreeMap<Reference, MessageSequence<T>>,
    ) -> Result<MessageSequence<T>, MclError> {
        let mut remaining = MAX_WORK;
        self.evaluate(inputs, &mut remaining)
    }

    fn evaluate<T: Clone>(
        &self,
        inputs: &BTreeMap<Reference, MessageSequence<T>>,
        remaining: &mut usize,
    ) -> Result<MessageSequence<T>, MclError> {
        match self.node.as_ref() {
            Node::Empty => Ok(MessageSequence::from_items(Vec::new())),
            Node::Read(key) => {
                let value = inputs.get(key).ok_or_else(|| {
                    MclError::new(
                        MclErrorKind::SourceInvalid,
                        format!("missing input: {key:?}"),
                    )
                })?;
                charge(remaining, value.len())?;
                Ok(value.clone())
            }
            Node::Concat(a, b) => {
                let left = a.evaluate(inputs, remaining)?;
                let right = b.evaluate(inputs, remaining)?;
                charge(remaining, left.len() + right.len())?;
                Ok(left.concat(&right))
            }
            Node::Index(a, i) => {
                let value = a.evaluate(inputs, remaining)?;
                charge(remaining, 1)?;
                value.index(*i).ok_or_else(|| {
                    MclError::new(MclErrorKind::InvalidRange, "message index out of bounds")
                })
            }
            Node::Slice(a, start, end) => {
                let value = a.evaluate(inputs, remaining)?;
                charge(remaining, value.len())?;
                Ok(value.slice(*start, *end))
            }
        }
    }
}

fn charge(remaining: &mut usize, items: usize) -> Result<(), MclError> {
    if items > MAX_ITEMS || items > *remaining {
        return Err(MclError::new(
            MclErrorKind::InvalidRange,
            "expression message limit exceeded",
        ));
    }
    *remaining -= items;
    Ok(())
}

struct Parser<'a>(&'a str);

impl<'a> Parser<'a> {
    fn take(&mut self, token: char) -> bool {
        self.0 = self.0.trim_start();
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, token: char) -> Result<(), MclError> {
        if self.take(token) {
            Ok(())
        } else {
            Err(invalid("expected closing delimiter"))
        }
    }

    fn sum(&mut self, nesting: usize) -> Result<Expression, MclError> {
        let mut result = self.term(nesting)?;
        while self.take('+') {
            result = result.concat(&self.term(nesting)?)?;
        }
        Ok(result)
    }

    fn term(&mut self, nesting: usize) -> Result<Expression, MclError> {
        let mut result = if self.take('(') {
            if nesting >= MAX_DEPTH {
                return Err(invalid("expression nesting limit exceeded"));
            }
            let inner = self.sum(nesting + 1)?;
            self.expect(')')?;
            inner
        } else if self.take('[') {
            self.expect(']')?;
            Expression::build(Node::Empty)?
        } else {
            Expression::build(Node::Read(self.reference()?))?
        };
        while self.take('[') {
            let start = self.bound()?;
            result = if self.take(':') {
                result.slice(start, self.bound()?)?
            } else {
                result.index(start.ok_or_else(|| invalid("missing index"))?)?
            };
            self.expect(']')?;
        }
        Ok(result)
    }

    fn bound(&mut self) -> Result<Option<i64>, MclError> {
        self.0 = self.0.trim_start();
        if self.0.starts_with([':', ']']) {
            return Ok(None);
        }
        let end = self
            .0
            .find([':', ']'])
            .ok_or_else(|| invalid("unclosed selection"))?;
        let (number, rest) = self.0.split_at(end);
        self.0 = rest;
        number
            .trim_end()
            .parse()
            .map(Some)
            .map_err(|_| invalid("invalid selection bound"))
    }

    fn reference(&mut self) -> Result<Reference, MclError> {
        let end = self
            .0
            .find(|c: char| c.is_whitespace() || matches!(c, '+' | '(' | ')' | '[' | ']'))
            .unwrap_or(self.0.len());
        let (token, rest) = self.0.split_at(end);
        self.0 = rest;
        let Some(address) = token.strip_prefix('@') else {
            validate_identifier(token)?;
            return Ok(Reference::Block(token.into()));
        };
        let (scope, tail) = address
            .strip_prefix("message:")
            .and_then(|s| s.split_once('/'))
            .ok_or_else(|| invalid("invalid message resource"))?;
        let (name, tag) = tail
            .split_once(':')
            .ok_or_else(|| invalid("missing message resource tag"))?;
        for part in [scope, name, tag] {
            if matches!(part, "" | "." | "..")
                || part
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
            {
                return Err(invalid("invalid message resource part"));
            }
        }
        Ok(Reference::Resource(address.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use margatroid_message::AgentMessage;

    fn messages(text: &str) -> MessageSequence {
        MessageSequence::new(
            text.chars()
                .map(|c| AgentMessage::System {
                    created_at_ms: None,
                    content: c.to_string(),
                    tag: None,
                    extension: None,
                })
                .collect(),
        )
    }

    #[test]
    fn prefetch_once_and_reuse_per_eval() {
        let block = Reference::Block("_a-1".into());
        let resource = Reference::Resource("message:local/name:v1".into());
        let expr = Expression::parse(
            "([] + _a-1 + @message:local/name:v1)[1:] + _a-1[-1] + @message:local/name:v1[:1]",
        )
        .unwrap();
        assert_eq!(expr.references(), vec![block.clone(), resource.clone()]);
        let mut inputs = BTreeMap::from([(block.clone(), messages("ab"))]);
        assert!(expr.eval(&inputs).is_err());
        inputs.insert(resource, messages("cd"));
        let first = expr.eval(&inputs).unwrap();
        assert_eq!(first, messages("bcdbc"));
        assert!(Arc::ptr_eq(&first.items()[0], &first.items()[3]));
        inputs.insert(block, messages("xy"));
        assert_eq!(expr.eval(&inputs).unwrap(), messages("ycdyc"));
        assert_eq!(first, messages("bcdbc"));
    }

    #[test]
    fn selections_and_builders() {
        let inputs = BTreeMap::from([(Reference::Block("a".into()), messages("abcd"))]);
        let a = Expression::parse("a").unwrap();
        let expr = a
            .slice(Some(-3), Some(3))
            .unwrap()
            .index(0)
            .unwrap()
            .concat(&a)
            .unwrap();
        assert_eq!(expr.eval(&inputs).unwrap(), messages("babcd"));
        for (text, expected) in [
            ("a[ -3 : 3 ][0] + a", "babcd"),
            ("a[:-1]", "abc"),
            ("a[3:1]", ""),
            ("a[:][:]", "abcd"),
            ("[]", ""),
            ("a[-9223372036854775808:9223372036854775807]", "abcd"),
        ] {
            assert_eq!(
                Expression::parse(text).unwrap().eval(&inputs).unwrap(),
                messages(expected)
            );
        }
        for text in ["a[4]", "a[-5]", "[][0]", "a[-9223372036854775808]"] {
            assert!(Expression::parse(text).unwrap().eval(&inputs).is_err());
        }
    }

    #[test]
    fn rejects_invalid_or_partial_input() {
        for text in [
            "",
            "()",
            "(a",
            "a)",
            "a +",
            "+a",
            "a b",
            "2a",
            "a.b",
            "a,b",
            "a[]",
            "a[1,2]",
            "a[::]",
            "a[1:2:3]",
            "a[9223372036854775808]",
            "a[1",
            "[0]",
            "@tool:s/n:t",
            "@message:s/n",
            "@message:s/n:",
            "@message:/n:t",
            "@message:s/..:t",
            "@message:s/n:t:x",
            "@message:s/n/x:t",
        ] {
            assert!(Expression::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn construction_limits_also_apply_to_shared_subtrees() {
        assert!(Expression::parse(&"a".repeat(MAX_BYTES + 1)).is_err());
        assert!(
            Expression::parse(&format!(
                "{}a{}",
                "(".repeat(MAX_DEPTH + 1),
                ")".repeat(MAX_DEPTH + 1)
            ))
            .is_err()
        );
        let long = Expression::parse(&"a".repeat(MAX_BYTES)).unwrap();
        assert!(long.concat(&long).is_err());
        let mut deep = Expression::parse("a").unwrap();
        for _ in 0..MAX_DEPTH {
            deep = deep.index(0).unwrap();
        }
        assert!(deep.slice(None, None).is_err());
        let mut wide = Expression::parse("[]").unwrap();
        for _ in 0..9 {
            wide = wide.concat(&wide).unwrap();
        }
        assert!(wide.concat(&wide).is_err());
    }

    #[test]
    fn rejects_oversized_intermediates_and_cumulative_work() {
        let mut value = messages("a");
        while value.len() < MAX_ITEMS {
            value = value.concat(&value);
        }
        let inputs = BTreeMap::from([(Reference::Block("a".into()), value)]);
        assert!(Expression::parse("a").unwrap().eval(&inputs).is_ok());
        assert!(
            Expression::parse("(a+a)[0]")
                .unwrap()
                .eval(&inputs)
                .is_err()
        );
        let repeated = format!("a{}", "[:]".repeat(MAX_WORK / MAX_ITEMS));
        assert!(Expression::parse(&repeated).unwrap().eval(&inputs).is_err());
    }
}
