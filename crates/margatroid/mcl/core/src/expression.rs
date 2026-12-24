use crate::{invalid, validate_identifier, MclError, MclErrorKind};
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
        let mut work = MAX_WORK;
        let layout = self.layout(&|key| inputs.get(key).map(MessageSequence::len), &mut work)?;
        Ok(layout.resolve(&|key, range| select(&inputs[key], range)))
    }

    /// Charge the original logical expression before reading only the surviving spans.
    /// Both callbacks must observe the same snapshot.
    pub fn eval_ranges<T: Clone>(
        &self,
        mut length: impl FnMut(&Reference) -> Result<usize, MclError>,
        mut read: impl FnMut(&Reference, usize, Range<usize>) -> Result<MessageSequence<T>, MclError>,
    ) -> Result<MessageSequence<T>, MclError> {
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
                return Err(MclError::new(
                    MclErrorKind::StorageFailed,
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
    ) -> Result<Layout<'a>, MclError> {
        match self.node.as_ref() {
            Node::Empty => Ok(Layout::default()),
            Node::Read(key) => {
                let len = length(key).ok_or_else(|| {
                    MclError::new(
                        MclErrorKind::SourceInvalid,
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
                let i = value.offset(*i);
                if i < 0 || i >= value.len as i128 {
                    return Err(MclError::new(
                        MclErrorKind::InvalidRange,
                        "message index out of bounds",
                    ));
                }
                Ok(value.clip(i as usize..i as usize + 1))
            }
            Node::Slice(a, start, end) => {
                let value = a.layout(length, work)?;
                charge(work, value.len)?;
                let bound = |n| value.offset(n).clamp(0, value.len as i128) as usize;
                let start = start.map_or(0, bound);
                let end = end.map_or(value.len, bound);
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
    fn offset(&self, i: i64) -> i128 {
        i128::from(i) + if i < 0 { self.len as i128 } else { 0 }
    }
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
    fn plans_only_live_ranges_and_reuses_overlapping_inputs() {
        let inputs = BTreeMap::from([
            (Reference::Block("history".into()), messages("abcd")),
            (Reference::Block("compact".into()), messages("ef")),
            (Reference::Block("recent".into()), messages("ghijk")),
        ]);
        for (expr, expected, ranges) in [
            (
                "(history + compact + recent)[-3:]",
                "ijk",
                vec![("recent", 2..5)],
            ),
            (
                "(history + compact + recent)[-7:-3]",
                "efgh",
                vec![("compact", 0..2), ("recent", 0..2)],
            ),
            (
                "(history + recent)[1:-1][2:4]",
                "dg",
                vec![("history", 3..4), ("recent", 0..1)],
            ),
            (
                "recent[-1] + recent[0] + recent[0:2]",
                "kggh",
                vec![("recent", 0..2), ("recent", 4..5)],
            ),
            ("recent[4:2] + compact[:0]", "", vec![]),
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
            ("(a+b)[-1:]", MAX_ITEMS),
            ("a[-1:]", MAX_ITEMS + 1),
            ("(a+a)[0]", MAX_ITEMS),
            ("(a[3]+b)[-1:]", 3),
        ] {
            assert_eq!(
                Expression::parse(expr)
                    .unwrap()
                    .eval_ranges::<u8>(|_| Ok(n), |_, _, _| panic!("must fail before read"))
                    .unwrap_err()
                    .kind,
                MclErrorKind::InvalidRange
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
        let repeated = format!("a{}", "[:]".repeat(MAX_WORK / MAX_ITEMS));
        assert!(Expression::parse(&repeated).unwrap().eval(&inputs).is_err());
    }
}
