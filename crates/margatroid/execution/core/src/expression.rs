use crate::{invalid, validate_identifier, ExecutionError, ExecutionErrorKind};
use margatroid_message::MessageSequence;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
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
    Index(Expression, Position),
    Slice(Expression, Position, Position),
}

#[derive(Clone, Copy, Debug)]
enum Position {
    Absolute(u64),
    Relative(i128),
}

impl Position {
    fn parse(text: &str) -> Result<Self, ExecutionError> {
        let text = text.trim();
        let Some(rest) = text.strip_prefix("len") else {
            return Self::number(text).map(Self::Absolute);
        };
        let rest = rest.trim_start();
        let offset = if rest.is_empty() {
            0
        } else if let Some(n) = rest.strip_prefix('-') {
            -i128::from(Self::number(n.trim_start())?)
        } else if let Some(n) = rest.strip_prefix('+') {
            i128::from(Self::number(n.trim_start())?)
        } else {
            return Err(invalid("expected len, len-N or len+N"));
        };
        Ok(Self::Relative(offset))
    }

    fn number(digits: &str) -> Result<u64, ExecutionError> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("expected a nonnegative integer"));
        }
        digits.parse().map_err(|_| invalid("position too large"))
    }

    fn resolve(self, len: usize) -> i128 {
        match self {
            Self::Absolute(n) => i128::from(n),
            Self::Relative(offset) => len as i128 + offset,
        }
    }
}

impl From<i64> for Position {
    fn from(value: i64) -> Self {
        if value < 0 {
            Self::Relative(i128::from(value))
        } else {
            Self::Absolute(value as u64)
        }
    }
}

impl Expression {
    /// Shape follows the final selector, never the number of rows returned.
    pub fn is_single(&self) -> bool {
        matches!(self.node.as_ref(), Node::Index(..))
    }

    pub fn parse(text: &str) -> Result<Self, ExecutionError> {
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
    fn build(node: Node) -> Result<Self, ExecutionError> {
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

    pub fn concat(&self, other: &Self) -> Result<Self, ExecutionError> {
        Self::build(Node::Concat(self.clone(), other.clone()))
    }

    pub fn index(&self, index: i64) -> Result<Self, ExecutionError> {
        Self::build(Node::Index(self.clone(), index.into()))
    }

    pub fn slice(&self, start: Option<i64>, end: Option<i64>) -> Result<Self, ExecutionError> {
        Self::build(Node::Slice(
            self.clone(),
            start.unwrap_or(0).into(),
            end.map_or(Position::Relative(0), Position::from),
        ))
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
        mut read: impl FnMut(&Reference) -> Result<MessageSequence<T>, ExecutionError>,
    ) -> Result<MessageSequence<T>, ExecutionError> {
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
    ) -> Result<MessageSequence<T>, ExecutionError> {
        let mut work = MAX_WORK;
        let layout = self.layout(&|key| inputs.get(key).map(MessageSequence::len), &mut work)?;
        Ok(layout.resolve(&|key, range| select(&inputs[key], range)))
    }

    /// Charge the original logical expression before reading only the surviving spans.
    /// Both callbacks must observe the same snapshot.
    pub fn eval_ranges<T: Clone>(
        &self,
        mut length: impl FnMut(&Reference) -> Result<usize, ExecutionError>,
        mut read: impl FnMut(
            &Reference,
            usize,
            Range<usize>,
        ) -> Result<MessageSequence<T>, ExecutionError>,
    ) -> Result<MessageSequence<T>, ExecutionError> {
        let mut lengths = BTreeMap::new();
        let mut remaining = MAX_ITEMS;
        for key in self.references() {
            let n = length(&key)?;
            charge(&mut remaining, n)?;
            lengths.insert(key, n);
        }
        let mut work = MAX_WORK;
        let layout = self.layout(&|k| lengths.get(k).copied(), &mut work)?;
        // Union overlapping requests, without changing output order or multiplicity.
        let mut spans = layout.spans.clone();
        spans.sort_unstable_by_key(|(k, r)| (*k, r.start));
        let mut windows = BTreeMap::new();
        let mut iter = spans.into_iter().peekable();
        while let Some((key, mut range)) = iter.next() {
            while let Some((_, next)) = iter.next_if(|(k, r)| *k == key && r.start <= range.end) {
                range.end = range.end.max(next.end);
            }
            let value = read(key, lengths[key], range.clone())?;
            if value.len() != range.len() {
                return Err(ExecutionError::new(
                    ExecutionErrorKind::StorageFailed,
                    "incomplete source range",
                ));
            }
            windows.insert((key, range.start), value);
        }
        Ok(layout.resolve(&|key, range| {
            let ((_, start), source) = windows
                .range(..=(key, range.start))
                .next_back()
                .expect("planned source span");
            select(source, range.start - start..range.end - start)
        }))
    }

    fn layout<'a>(
        &'a self,
        length: &impl Fn(&Reference) -> Option<usize>,
        work: &mut usize,
    ) -> Result<Layout<'a>, ExecutionError> {
        match self.node.as_ref() {
            Node::Empty => Ok(Layout::default()),
            Node::Read(key) => {
                let len = length(key).ok_or_else(|| {
                    ExecutionError::new(
                        ExecutionErrorKind::SourceInvalid,
                        format!("missing input: {key:?}"),
                    )
                })?;
                charge(work, len)?;
                let mut spans = Vec::new();
                if len != 0 {
                    spans.push((key, 0..len));
                }
                Ok(Layout { len, spans })
            }
            Node::Concat(a, b) => {
                let mut left = a.layout(length, work)?;
                let right = b.layout(length, work)?;
                left.len += right.len;
                charge(work, left.len)?;
                left.spans.extend(right.spans);
                Ok(left)
            }
            Node::Index(a, i) => {
                let value = a.layout(length, work)?;
                charge(work, 1)?;
                let i = i.resolve(value.len);
                if i < 0 || i >= value.len as i128 {
                    return Err(ExecutionError::new(
                        ExecutionErrorKind::InvalidRange,
                        "message index out of bounds",
                    ));
                }
                Ok(value.clip(i as usize..i as usize + 1))
            }
            Node::Slice(a, start, end) => {
                let value = a.layout(length, work)?;
                charge(work, value.len)?;
                let bound = |p: Position| p.resolve(value.len).clamp(0, value.len as i128) as usize;
                let start = bound(*start);
                let end = bound(*end);
                Ok(value.clip(start..end.max(start)))
            }
        }
    }
}

fn select<T: Clone>(source: &MessageSequence<T>, range: Range<usize>) -> MessageSequence<T> {
    if range == (0..source.len()) {
        source.clone()
    } else {
        source.slice(Some(range.start as i64), Some(range.end as i64))
    }
}

#[derive(Default)]
struct Layout<'a> {
    len: usize,
    spans: Vec<(&'a Reference, Range<usize>)>,
}
impl<'a> Layout<'a> {
    fn clip(mut self, window: Range<usize>) -> Self {
        let mut pos = 0;
        self.spans.retain_mut(|(_, range)| {
            let start = window.start.saturating_sub(pos).min(range.len());
            let end = window.end.saturating_sub(pos).min(range.len());
            pos += range.len();
            *range = range.start + start..range.start + end;
            start < end
        });
        self.len = window.len();
        self
    }
    fn resolve<T: Clone>(
        &self,
        read: &impl Fn(&'a Reference, Range<usize>) -> MessageSequence<T>,
    ) -> MessageSequence<T> {
        // Balanced concatenation avoids copying a growing prefix for every span.
        fn join<'a, T: Clone>(
            spans: &[(&'a Reference, Range<usize>)],
            read: &impl Fn(&'a Reference, Range<usize>) -> MessageSequence<T>,
        ) -> MessageSequence<T> {
            match spans {
                [] => MessageSequence::from_items(vec![]),
                [(key, range)] => read(key, range.clone()),
                _ => {
                    let (a, b) = spans.split_at(spans.len() / 2);
                    join(a, read).concat(&join(b, read))
                }
            }
        }
        join(&self.spans, read)
    }
}

fn charge(remaining: &mut usize, items: usize) -> Result<(), ExecutionError> {
    if items > MAX_ITEMS || items > *remaining {
        return Err(ExecutionError::new(
            ExecutionErrorKind::InvalidRange,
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

    fn expect(&mut self, token: char) -> Result<(), ExecutionError> {
        if self.take(token) {
            Ok(())
        } else {
            Err(invalid("expected closing delimiter"))
        }
    }

    fn sum(&mut self, nesting: usize) -> Result<Expression, ExecutionError> {
        let mut result = self.term(nesting)?;
        while self.take('+') {
            result = result.concat(&self.term(nesting)?)?;
        }
        Ok(result)
    }

    fn term(&mut self, nesting: usize) -> Result<Expression, ExecutionError> {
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
            let (selection, rest) = self
                .0
                .split_once(']')
                .ok_or_else(|| invalid("unclosed selection"))?;
            self.0 = rest;
            result = if let Some((start, end)) = selection.split_once(':') {
                Expression::build(Node::Slice(
                    result,
                    Position::parse(start)?,
                    Position::parse(end)?,
                ))?
            } else {
                let position = Position::parse(selection)?;
                if matches!(position, Position::Absolute(n) if n > i64::MAX as u64) {
                    return Err(invalid("index too large"));
                }
                Expression::build(Node::Index(result, position))?
            };
        }
        Ok(result)
    }

    fn reference(&mut self) -> Result<Reference, ExecutionError> {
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
            "([] + _a-1 + @message:local/name:v1)[1:len] + _a-1[len-1] + @message:local/name:v1[0:1]",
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
    fn plans_only_live_ranges_and_reuses_overlapping_inputs() {
        let inputs = BTreeMap::from([
            (Reference::Block("history".into()), messages("abcd")),
            (Reference::Block("compact".into()), messages("ef")),
            (Reference::Block("recent".into()), messages("ghijk")),
        ]);
        for (expr, expected, ranges) in [
            (
                "(history + compact + recent)[len-3:len]",
                "ijk",
                vec![("recent", 2..5)],
            ),
            (
                "(history + compact + recent)[len-7:len-3]",
                "efgh",
                vec![("compact", 0..2), ("recent", 0..2)],
            ),
            (
                "(history + recent)[1:len-1][2:4]",
                "dg",
                vec![("history", 3..4), ("recent", 0..1)],
            ),
            (
                "recent[len-1] + recent[0] + recent[0:2]",
                "kggh",
                vec![("recent", 0..2), ("recent", 4..5)],
            ),
            ("recent[4:2] + compact[0:0]", "", vec![]),
        ] {
            let mut reads = vec![];
            let out = Expression::parse(expr)
                .unwrap()
                .eval_ranges(
                    |k| Ok(inputs[k].len()),
                    |k, _, r| {
                        let Reference::Block(name) = k else {
                            unreachable!()
                        };
                        reads.push((name.clone(), r.clone()));
                        Ok(select(&inputs[k], r))
                    },
                )
                .unwrap();
            assert_eq!(out, messages(expected), "{expr}");
            assert_eq!(
                reads,
                ranges
                    .into_iter()
                    .map(|(k, r)| (k.to_string(), r))
                    .collect::<Vec<_>>(),
                "{expr}"
            );
        }
        for (expr, n) in [
            ("(a+b)[len-1:len]", MAX_ITEMS),
            ("a[len-1:len]", MAX_ITEMS + 1),
            ("(a+a)[0]", MAX_ITEMS),
            ("(a[3]+b)[len-1:len]", 3),
        ] {
            assert_eq!(
                Expression::parse(expr)
                    .unwrap()
                    .eval_ranges::<u8>(|_| Ok(n), |_, _, _| panic!("must fail before read"))
                    .unwrap_err()
                    .kind,
                ExecutionErrorKind::InvalidRange
            );
        }
    }

    #[test]
    fn clipped_spans_match_materialized_slices() {
        let a = messages("abc");
        let b = messages("defg");
        let inputs = BTreeMap::from([
            (Reference::Block("a".into()), a.clone()),
            (Reference::Block("b".into()), b.clone()),
        ]);
        let base = Expression::parse("a+b+a").unwrap();
        let seq = a.concat(&b).concat(&a);
        let bounds = [
            None,
            Some(i64::MIN),
            Some(-11),
            Some(-7),
            Some(-1),
            Some(0),
            Some(3),
            Some(7),
            Some(11),
            Some(i64::MAX),
        ];
        for start in bounds {
            for end in bounds {
                let expr = base
                    .slice(start, end)
                    .unwrap()
                    .slice(Some(1), Some(-1))
                    .unwrap();
                assert_eq!(
                    expr.eval(&inputs).unwrap(),
                    seq.slice(start, end).slice(Some(1), Some(-1))
                );
            }
        }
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
            ("a[ len - 3 : 3 ][0] + a", "babcd"),
            ("a[0:len-1]", "abc"),
            ("a[3:1]", ""),
            ("a[len - 1]", "d"),
            ("a[1:3][len-1]", "c"),
            ("(a+a)[len-5]", "d"),
            ("a[len-1:len + 1]", "d"),
            ("a[len+1:len]", ""),
            ("a[0:len+18446744073709551615]", "abcd"),
            ("a[len-3:len-1]", "bc"),
            ("a[len-5:len]", "abcd"),
            ("a[0:len-5]", ""),
            ("a[1:3][len-1:len]", "c"),
            ("[][len-1:len]", ""),
            ("a[len:len]", ""),
            ("a[0:len][0:len]", "abcd"),
            ("[]", ""),
            ("a[len-9223372036854775808:9223372036854775807]", "abcd"),
        ] {
            assert_eq!(
                Expression::parse(text).unwrap().eval(&inputs).unwrap(),
                messages(expected)
            );
        }
        for text in [
            "a[4]",
            "a[len-5]",
            "[][0]",
            "a[len]",
            "a[len+1]",
            "a[len-9223372036854775808]",
            "a[len+18446744073709551615]",
        ] {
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
            "a[:]",
            "a[:2]",
            "a[0:]",
            "a[-3:-1]",
            "a[-1:len]",
            "a[0:-1]",
            "a[-0:len]",
            "a[0:len-]",
            "a[len--1:len]",
            "a[len-+1:len]",
            "a[-1]",
            "a[-0]",
            "a[+1]",
            "a[len+]",
            "a[len+-1]",
            "a[len-1+1]",
            "a[len--1]",
            "a[len+18446744073709551616]",
            "a[0:len-18446744073709551616]",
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
        assert!(Expression::parse(&format!(
            "{}a{}",
            "(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        ))
        .is_err());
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
        assert!(Expression::parse("(a+a)[0]")
            .unwrap()
            .eval(&inputs)
            .is_err());
        let repeated = format!("a{}", "[0:len]".repeat(MAX_WORK / MAX_ITEMS));
        assert!(Expression::parse(&repeated).unwrap().eval(&inputs).is_err());
    }
}
