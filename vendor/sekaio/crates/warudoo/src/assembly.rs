//! Source edits are confined to verified token boundaries in a single file.
use crate::source::Change;
use cargo_metadata::Metadata;
use quote::ToTokens;
use sekaio_discovery::Declaration;
use sekaio_syntax::{Composition, RuntimeSpec};
use std::{
    collections::HashSet,
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
use syn::{Item, Token, parse::Parser, punctuated::Punctuated, spanned::Spanned};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub label: String,
    pub systems: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    /// None: manual, zero: event-driven, positive: fixed frame rate.
    pub driver: Option<u64>,
    pub executor: bool,
    pub resources: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Assembly {
    pub docs: String,
    pub name: String,
    pub package: String,
    pub file: PathBuf,
    pub line: usize,
    pub target: String,
    pub setup: Setup,
    pub schedules: Vec<Slot>,
    pub error: Option<String>,
    snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug)]
struct Snapshot {
    root: PathBuf,
    file: PathBuf,
    text: Arc<str>,
    index: usize,
    target: String,
}

struct Block {
    docs: String,
    name: String,
    slots: Vec<Slot>,
    setup: Setup,
    runtime: Option<SectionSpan>,
    resources: Option<SectionSpan>,
    schedules_start: usize,
    section: Range<usize>,
    spans: Vec<SectionSpan>,
}

struct SectionSpan {
    full: Range<usize>,
    body: Range<usize>,
}

fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn read(root: &Path, file: &Path) -> Result<String, String> {
    if file.extension().is_none_or(|ext| ext != "rs") {
        return Err("Expected a Rust source file".into());
    }
    crate::source::checked_file(root, file)?;
    fs::read_to_string(file).map_err(message)
}

// parse_file strips these prefixes before lexing. Spans are byte offsets into the remainder.
fn parse(text: &str) -> Result<(syn::File, usize), String> {
    let ast = syn::parse_file(text).map_err(|e| format!("Line {}: {e}", e.span().start().line))?;
    let base = usize::from(text.starts_with('\u{feff}')) * '\u{feff}'.len_utf8()
        + ast.shebang.as_ref().map_or(0, String::len);
    Ok((ast, base))
}

fn simple(path: &syn::Path) -> Result<String, String> {
    if path.segments.iter().any(|s| !s.arguments.is_none()) {
        return Err("Only simple paths are editable".into());
    }
    Ok(path.to_token_stream().to_string().replace(' ', ""))
}

fn interior(brace: syn::token::Brace, text: &str, base: usize) -> Result<Range<usize>, String> {
    let open = brace.span.open().byte_range().start + base;
    let close = brace.span.close().byte_range().start + base;
    if text.as_bytes().get(open) != Some(&b'{')
        || text.as_bytes().get(close) != Some(&b'}')
        || open >= close
    {
        return Err("Invalid section boundaries".into());
    }
    Ok(open + 1..close)
}

fn block(mac: &syn::Macro, text: &str, base: usize) -> Result<Block, String> {
    let composition = syn::parse2::<Composition>(mac.tokens.clone())
        .map_err(|e| format!("compose! line {}: {e}", e.span().start().line))?;
    let keyword_start = |span: proc_macro2::Span, keyword: &str| {
        let range = span.byte_range();
        let start = base + range.start;
        if text.get(start..base + range.end) != Some(keyword) {
            return Err(format!("Invalid {keyword} keyword span"));
        }
        Ok(start)
    };
    let section = |(span, brace), keyword| -> Result<SectionSpan, String> {
        let start = keyword_start(span, keyword)?;
        let body = interior(brace, text, base)?;
        if start >= body.start - 1 {
            return Err(format!("Invalid {keyword} section"));
        }
        Ok(SectionSpan {
            full: start..body.end + 1,
            body,
        })
    };
    let schedules_start = keyword_start(composition.schedules_keyword, "schedules")?;
    let runtime = composition
        .runtime_section
        .map(|s| section(s, "runtime"))
        .transpose()?;
    let resources = composition
        .resources_section
        .map(|s| section(s, "resources"))
        .transpose()?;
    let mut end = 0;
    for span in runtime.iter().chain(&resources) {
        if span.full.start < end || span.full.end > schedules_start {
            return Err("Overlapping setup sections".into());
        }
        end = span.full.end;
    }
    let mut setup = Setup {
        driver: match &composition.runtime {
            None => None,
            Some(RuntimeSpec::Default) => Some(0),
            Some(RuntimeSpec::Fixed(rate)) => Some(rate.base10_parse().map_err(message)?),
        },
        executor: composition.async_runtime,
        resources: vec![],
    };
    if let Some(span) = &resources {
        let mut cursor = span.body.start;
        for expr in &composition.resources {
            let range = expr.span().byte_range();
            let range = base + range.start..base + range.end;
            if range.start < cursor || range.is_empty() || range.end > span.body.end {
                return Err("Invalid resource span".into());
            }
            cursor = range.end;
            setup.resources.push(
                text.get(range)
                    .ok_or("Invalid resource boundary")?
                    .to_owned(),
            );
        }
    }
    let mut result = Block {
        docs: sekaio_discovery::documentation(&composition.docs),
        name: composition.name.to_string(),
        slots: vec![],
        setup,
        runtime,
        resources,
        schedules_start,
        section: interior(composition.schedules_brace, text, base)?,
        spans: vec![],
    };
    let mut cursor = result.section.start;
    for slot in composition.schedules {
        let body = interior(slot.brace, text, base)?;
        let first = slot.label.leading_colon.as_ref().map_or_else(
            || slot.label.segments[0].ident.span(),
            |colon| colon.spans[0],
        );
        let start = base + first.byte_range().start;
        if start < cursor
            || !text.is_char_boundary(start)
            || start >= body.start - 1
            || body.end >= result.section.end
        {
            return Err("Invalid schedule span".into());
        }
        cursor = body.end + 1;
        result.spans.push(SectionSpan {
            full: start..cursor,
            body,
        });
        result.slots.push(Slot {
            label: simple(&slot.label)?,
            systems: slot.systems.iter().map(simple).collect::<Result<_, _>>()?,
        });
    }
    Ok(result)
}

type LocatedBlock = (usize, Result<Block, String>);

fn blocks(text: &str) -> Result<Vec<LocatedBlock>, String> {
    let (ast, base) = parse(text)?;
    Ok(ast
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Macro(m) if m.mac.path.segments.last()?.ident == "compose" => {
                Some((m.mac.path.span().start().line, block(&m.mac, text, base)))
            }
            _ => None,
        })
        .collect())
}

pub fn discover(meta: &Metadata) -> Vec<Assembly> {
    let root = meta.workspace_root.as_std_path();
    let mut found = vec![];
    let mut seen = HashSet::new();
    for package in meta
        .workspace_packages()
        .into_iter()
        .filter(|p| p.metadata["sekaio"]["role"] == "compose")
    {
        for target in package.targets.iter().filter(|t| t.is_lib() || t.is_bin()) {
            let file = target.src_path.as_std_path();
            if !seen.insert((&package.id, file)) {
                continue;
            }
            let mut add = |(line, result): LocatedBlock, snapshot| {
                let (name, docs, schedules, setup, error, snapshot) = match result {
                    Ok(b) => (b.name, b.docs, b.slots, b.setup, None, snapshot),
                    Err(e) => (
                        "compose!".into(),
                        String::new(),
                        vec![],
                        Setup::default(),
                        Some(e),
                        None,
                    ),
                };
                found.push(Assembly {
                    docs,
                    name,
                    package: package.name.to_string(),
                    file: file.to_owned(),
                    schedules,
                    line,
                    target: target.name.clone(),
                    setup,
                    error,
                    snapshot,
                });
            };
            match read(root, file).and_then(|text| Ok((blocks(&text)?, Arc::<str>::from(text)))) {
                Err(e) => add((1, Err(e)), None),
                Ok((items, text)) => {
                    for (index, item) in items.into_iter().enumerate() {
                        add(
                            item,
                            Some(Snapshot {
                                root: root.to_owned(),
                                file: file.to_owned(),
                                text: text.clone(),
                                index,
                                target: target.name.clone(),
                            }),
                        );
                    }
                }
            }
        }
    }
    found
}

fn get_block(text: &str, index: usize) -> Result<(usize, Block), String> {
    let (line, result) = blocks(text)?
        .into_iter()
        .nth(index)
        .ok_or("Missing compose! block")?;
    Ok((line, result?))
}

fn render(text: &str, body: Range<usize>, systems: &[String]) -> Result<String, String> {
    let old = &text[body.clone()];
    if old.contains('/') {
        return Err("Cannot safely reorder a schedule containing comments".into());
    }
    Ok(render_entries(text, body, systems))
}

fn render_entries(text: &str, body: Range<usize>, entries: &[String]) -> String {
    let old = &text[body.clone()];
    if !old.contains('\n') {
        return if entries.is_empty() {
            String::new()
        } else {
            format!(" {}, ", entries.join(", "))
        };
    }
    let newline = newline(old);
    let line = text[..body.start].rsplit('\n').next().unwrap_or_default();
    let indent = &line[..line.len() - line.trim_start().len()];
    let mut out = String::new();
    for entry in entries {
        out.push_str(&format!("{newline}{indent}    {entry},"));
    }
    format!("{out}{newline}{indent}")
}

pub fn standard(name: &str) -> bool {
    matches!(
        name.trim_start_matches("r#"),
        "Startup" | "PreUpdate" | "Update" | "PostUpdate"
    )
}

fn validate_path(value: &str) -> Result<(), String> {
    let path = syn::Path::parse_mod_style
        .parse_str(value)
        .map_err(message)?;
    if simple(&path)? != value {
        return Err(format!("Expected a simple path: {value}"));
    }
    Ok(())
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn restructure(text: &str, block: &Block, slots: &[Slot]) -> Result<String, String> {
    // Only whitespace between slots may be regenerated. Comments inside a
    // retained slot travel with it; comments in a removed slot would be lost.
    let mut cursor = block.section.start;
    for (old, span) in block.slots.iter().zip(&block.spans) {
        if !text[cursor..span.full.start].trim().is_empty() {
            return Err("Cannot safely move comments between schedules".into());
        }
        if !slots.iter().any(|s| s.label == old.label) {
            if block.setup.driver.is_some() && standard(&old.label) {
                return Err("Cannot remove a runtime schedule".into());
            }
            if text[span.full.clone()].contains('/') {
                return Err("Cannot remove a schedule containing comments".into());
            }
        }
        cursor = span.full.end;
    }
    if !text[cursor..block.section.end].trim().is_empty() {
        return Err("Cannot safely move trailing schedule comments".into());
    }
    let multiline = text[block.section.clone()].contains('\n');
    let line = text[..block.section.start]
        .rsplit('\n')
        .next()
        .unwrap_or_default();
    let indent = &line[..line.len() - line.trim_start().len()];
    let nl = newline(text);
    let prefix = if multiline {
        format!("{nl}{indent}    ")
    } else {
        " ".into()
    };
    let mut out = String::new();
    for slot in slots {
        out.push_str(&prefix);
        if let Some(i) = block.slots.iter().position(|s| s.label == slot.label) {
            let span = &block.spans[i];
            if block.slots[i].systems == slot.systems {
                out.push_str(&text[span.full.clone()]);
            } else {
                out.push_str(&text[span.full.start..span.body.start]);
                out.push_str(&render(text, span.body.clone(), &slot.systems)?);
                out.push('}');
            }
        } else {
            out.push_str(&slot.label);
            out.push_str(" {");
            if !slot.systems.is_empty() {
                out.push_str(&format!(" {}, ", slot.systems.join(", ")));
            }
            out.push('}');
        }
    }
    if multiline {
        out.push_str(nl);
        out.push_str(indent);
    } else if !slots.is_empty() {
        out.push(' ');
    }
    Ok(out)
}

fn edit_schedules(
    before: &str,
    after: &mut String,
    block: &Block,
    slots: &[Slot],
) -> Result<(), String> {
    for slot in slots {
        validate_path(&slot.label)?;
        for system in &slot.systems {
            validate_path(system)?;
        }
    }
    if block
        .slots
        .iter()
        .map(|s| &s.label)
        .eq(slots.iter().map(|s| &s.label))
    {
        for ((old, span), slot) in block.slots.iter().zip(&block.spans).zip(slots).rev() {
            if old.systems != slot.systems {
                let replacement = render(before, span.body.clone(), &slot.systems)?;
                after.replace_range(span.body.clone(), &replacement);
            }
        }
    } else {
        let replacement = restructure(before, block, slots)?;
        after.replace_range(block.section.clone(), &replacement);
    }
    Ok(())
}

// Ordinary comments are trivia between tokens. Inspect gaps recursively so
// that URLs and comment-like text inside string literals remain editable.
fn check_comments(text: &str) -> Result<(), String> {
    fn check(
        text: &str,
        tokens: proc_macro2::TokenStream,
        range: Range<usize>,
    ) -> Result<(), String> {
        let whitespace = |gap: Range<usize>| {
            text.get(gap)
                .filter(|s| s.trim().is_empty())
                .map(|_| ())
                .ok_or_else(|| "Cannot safely edit a section containing comments".to_string())
        };
        let mut cursor = range.start;
        for token in tokens {
            let span = token.span().byte_range();
            whitespace(cursor..span.start)?;
            if let proc_macro2::TokenTree::Group(group) = token {
                check(
                    text,
                    group.stream(),
                    group.span_open().byte_range().end..group.span_close().byte_range().start,
                )?;
            }
            cursor = span.end;
        }
        whitespace(cursor..range.end)
    }
    if text.contains("//") || text.contains("/*") {
        check(text, text.parse().map_err(message)?, 0..text.len())?;
    }
    Ok(())
}

pub fn validate_resource(text: &str) -> Result<(), String> {
    Composition::parse_resource
        .parse_str(text)
        .map_err(message)?;
    check_comments(text)
}

fn edit_section(
    before: &str,
    after: &mut String,
    keyword: &str,
    section: Option<&SectionSpan>,
    anchor: usize,
    entries: &[String],
) -> Result<(), String> {
    if let Some(span) = section {
        if entries.is_empty() {
            check_comments(&before[span.full.clone()])?;
            // Consume only whitespace up to the next section, never a comment.
            let gap = &before[span.full.end..anchor];
            let end = if gap.trim().is_empty() {
                anchor
            } else {
                span.full.end
            };
            after.replace_range(span.full.start..end, "");
        } else {
            check_comments(&before[span.body.clone()])?;
            after.replace_range(
                span.body.clone(),
                &render_entries(before, span.body.clone(), entries),
            );
        }
    } else if !entries.is_empty() {
        let line = before[..anchor].rsplit('\n').next().unwrap_or_default();
        let separator = if line.trim().is_empty() {
            format!("{}{line}", newline(before))
        } else {
            " ".into()
        };
        after.insert_str(
            anchor,
            &format!("{keyword} {{ {}, }}{separator}", entries.join(", ")),
        );
    }
    Ok(())
}

#[cfg(test)]
pub fn plan(assembly: &Assembly, slots: &[Slot]) -> Result<Change, String> {
    plan_setup(assembly, slots, &assembly.setup)
}

pub fn plan_setup(assembly: &Assembly, slots: &[Slot], setup: &Setup) -> Result<Change, String> {
    let change = preview_setup(assembly, slots, setup)?;
    if read(&change.root, &change.path)? != change.before {
        return Err("Source changed; refresh before editing".into());
    }
    Ok(change)
}

/// Validate a local edit against the in-memory snapshot. Only Review and Apply do file I/O.
pub fn preview_setup(assembly: &Assembly, slots: &[Slot], setup: &Setup) -> Result<Change, String> {
    let snap = assembly
        .snapshot
        .as_ref()
        .ok_or("Cannot edit an invalid composition")?;
    let (line, mut block) = get_block(&snap.text, snap.index)?;
    if assembly.error.is_some()
        || snap.file != assembly.file
        || block.name != assembly.name
        || line != assembly.line
        || snap.target != assembly.target
        || block.setup != assembly.setup
        || block.slots != assembly.schedules
    {
        return Err("Composition mismatch; refresh before editing".into());
    }
    let before = snap.text.to_string();
    let mut after = before.clone();
    if block.slots != slots {
        // Once the driver is removed, formerly fixed labels are ordinary written slots.
        if setup.driver.is_none() {
            block.setup.driver = None;
        }
        edit_schedules(&before, &mut after, &block, slots)?;
    }
    // Apply edits right to left, including coincident insertion points.
    if setup.resources != block.setup.resources {
        for resource in &setup.resources {
            validate_resource(resource)?;
        }
        edit_section(
            &before,
            &mut after,
            "resources",
            block.resources.as_ref(),
            block.schedules_start,
            &setup.resources,
        )?;
    }
    if setup.driver != assembly.setup.driver || setup.executor != assembly.setup.executor {
        let mut entries = Vec::new();
        if let Some(rate) = setup.driver {
            entries.push(if rate == 0 {
                "Runtime::default()".into()
            } else {
                format!("Runtime::fixed({rate})")
            });
        }
        if setup.executor {
            entries.push("AsyncRuntime".into());
        }
        let anchor = block
            .resources
            .as_ref()
            .map_or(block.schedules_start, |s| s.full.start);
        edit_section(
            &before,
            &mut after,
            "runtime",
            block.runtime.as_ref(),
            anchor,
            &entries,
        )?;
    }
    // Composition parsing also enforces runtime ordering and path uniqueness.
    let (new_line, check) = get_block(&after, snap.index)?;
    if new_line != line || check.name != block.name || check.setup != *setup || check.slots != slots
    {
        return Err("Composition verification failed".into());
    }
    Ok(Change {
        root: snap.root.clone(),
        path: snap.file.clone(),
        before,
        after,
    })
}

fn schedule<'a>(items: &'a [Item], d: &Declaration, column: usize) -> Option<&'a syn::ItemStruct> {
    items.iter().find_map(|item| match item {
        Item::Mod(m) => schedule(&m.content.as_ref()?.1, d, column),
        Item::Struct(s) if s.ident == d.name.as_str() => {
            let loc = s.ident.span().start();
            (loc.line == d.line && loc.column + 1 == column).then_some(s)
        }
        _ => None,
    })
}

fn option_range(
    text: &str,
    d: &Declaration,
    column: usize,
    expected: bool,
) -> Result<Range<usize>, String> {
    let (ast, base) = parse(text)?;
    let s = schedule(&ast.items, d, column).ok_or("Schedule moved; refresh before editing")?;
    if !matches!(s.fields, syn::Fields::Unit) || !s.generics.params.is_empty() {
        return Err("Expected a non-generic unit schedule".into());
    }
    let mut derives = 0;
    let mut flag = None;
    for attr in &s.attrs {
        if attr.path().is_ident("cfg_attr") {
            return Err("Conditional attributes are not editable".into());
        }
        if attr.path().is_ident("derive") {
            let paths = attr
                .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                .map_err(message)?;
            derives += paths
                .iter()
                .filter(|p| p.segments.last().is_some_and(|s| s.ident == "Schedule"))
                .count();
        }
        if attr.path().is_ident("sekaio") {
            let flags = attr
                .parse_args_with(Punctuated::<syn::Ident, Token![,]>::parse_terminated)
                .map_err(message)?;
            if flags.len() != 1 || flag.is_some() {
                return Err("Ambiguous schedule lifetime".into());
            }
            flag = flags.into_iter().next();
        }
    }
    let flag = flag.ok_or("Missing schedule lifetime")?;
    let range = flag.span().byte_range();
    let range = base + range.start..base + range.end;
    if derives != 1 || text.get(range.clone()) != Some(lifetime(expected)) {
        return Err("Schedule changed; refresh before editing".into());
    }
    Ok(range)
}

fn lifetime(once: bool) -> &'static str {
    if once { "once" } else { "recurring" }
}

pub fn set_once(root: &Path, d: &Declaration, once: bool) -> Result<(), String> {
    plan_lifetime(root, d, once)?.commit()
}

pub fn plan_lifetime(root: &Path, d: &Declaration, once: bool) -> Result<Change, String> {
    if d.kind != "Schedule" || standard(&d.name) {
        return Err("Only custom schedules are editable".into());
    }
    let expected = d.once.ok_or("Missing schedule lifetime")?;
    let file = root.join(&d.file);
    let text = read(root, &file)?;
    let range = option_range(&text, d, d.column, expected)?;
    let mut next = text.clone();
    next.replace_range(range.clone(), lifetime(once));
    // An inline attribute can shift the declaration column on the same line.
    let same_line = text[..range.start].bytes().filter(|b| *b == b'\n').count() + 1 == d.line;
    let column = if same_line {
        d.column + lifetime(once).len() - range.len()
    } else {
        d.column
    };
    let check = option_range(&next, d, column, once)?;
    if check.start != range.start {
        return Err("Lifetime verification failed".into());
    }
    Ok(Change {
        root: root.to_owned(),
        path: file,
        before: text,
        after: next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(a: &Assembly, changes: &[Vec<String>]) -> Result<(), String> {
        let mut slots = a.schedules.clone();
        if changes.len() != slots.len() {
            return Err("Schedule count mismatch".into());
        }
        for (slot, systems) in slots.iter_mut().zip(changes) {
            slot.systems.clone_from(systems);
        }
        plan(a, &slots)?.commit()
    }

    fn workspace(source: &str) -> (tempfile::TempDir, Metadata) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("examples")).unwrap();
        fs::write(root.join("src/lib.rs"), source).unwrap();
        fs::write(root.join("examples/ignore.rs"), "compose! { invalid }").unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname='sekaio'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='compose'\n[workspace]\n").unwrap();
        let meta = cargo_metadata::MetadataCommand::new()
            .current_dir(root)
            .no_deps()
            .other_options(vec!["--offline".into()])
            .exec()
            .unwrap();
        (dir, meta)
    }

    const SOURCE: &str = "\u{feff}// 世界\r\nmod nested { compose! { ignore } }\r\n\
        compose! { pub First { schedules { Other { one, } } } }\r\n\
        sekaio::compose! { pub GameClient { runtime { Runtime::default(), AsyncRuntime, }\r\n\
        resources { GameConfig::default(), } /* 注释 */ schedules { Startup { /* keep */ init, }\r\n\
        Update {\r\n    player :: movement, second, third,\r\n} 玩法 { old, } } } } // tail\r\n";

    fn slot(label: &str) -> Slot {
        Slot {
            label: label.into(),
            systems: vec![],
        }
    }

    #[test]
    fn discovers_setup_and_preserves_unedited_sections_verbatim() {
        let resource = r##"配置 :: new(模式 { 名称: r#"https://中文/*"#, 数量: 0x10_u32 })"##;
        let source = SOURCE
            .replace("Runtime::default()", "Runtime :: fixed(0x3c_u64)")
            .replace("GameConfig::default(),", &format!("{resource}, 标记,"));
        let (_dir, mut meta) = workspace(&source);
        meta.packages[0]
            .targets
            .iter_mut()
            .find(|t| t.is_lib())
            .unwrap()
            .name = "client_lib".into();
        let a = &discover(&meta)[1];
        assert_eq!(a.target, "client_lib");
        assert_eq!(a.line, 4);
        assert_eq!(a.setup.driver, Some(60));
        assert!(a.setup.executor);
        assert_eq!(a.setup.resources, [resource, "标记"]);
        assert_eq!(plan_setup(a, &a.schedules, &a.setup).unwrap().after, source);

        let mut setup = a.setup.clone();
        setup.resources.swap(0, 1);
        let edit = plan_setup(a, &a.schedules, &setup).unwrap();
        assert_eq!(
            edit.after,
            source.replace(&format!("{resource}, 标记"), &format!("标记, {resource}"))
        );
        setup = a.setup.clone();
        setup.driver = None;
        let edit = plan_setup(a, &a.schedules, &setup).unwrap();
        assert_eq!(
            edit.after,
            source.replace("Runtime :: fixed(0x3c_u64), ", "")
        );
        edit.commit().unwrap();
        let manual = &discover(&meta)[1];
        assert!(manual.setup.driver.is_none());
        assert_eq!(manual.setup, setup);
        assert_eq!(manual.schedules, a.schedules);
        assert!(plan_setup(a, &a.schedules, &setup).is_err());
    }

    #[test]
    fn inserts_and_removes_both_sections_at_one_anchor() {
        let source = "\u{feff}#!/usr/bin/env rust\r\ncompose! { pub 游戏 {\r\n    schedules { Update { /* keep */ tick } }\r\n} }";
        let (_dir, meta) = workspace(source);
        let a = &discover(&meta)[0];
        assert_eq!(a.line, 2);
        assert_eq!(a.setup, Setup::default());
        let mut setup = Setup {
            driver: Some(0),
            executor: true,
            resources: vec!["配置 :: new(2)".into()],
        };
        let edit = plan_setup(a, &a.schedules, &setup).unwrap();
        assert_eq!(edit.after, source.replace("schedules", "runtime { Runtime::default(), AsyncRuntime, }\r\n    resources { 配置 :: new(2), }\r\n    schedules"));
        edit.commit().unwrap();
        let a = &discover(&meta)[0];
        assert_eq!(a.setup, setup);
        setup.driver = Some(u64::MAX);
        setup.executor = false;
        let edit = plan_setup(a, &a.schedules, &setup).unwrap();
        assert!(edit.after.contains("Runtime::fixed(18446744073709551615)"));
        assert!(!edit.after.contains("AsyncRuntime"));
        assert_eq!(
            plan_setup(a, &a.schedules, &Setup::default())
                .unwrap()
                .after,
            source
        );
    }

    #[test]
    fn enabling_driver_validates_final_schedule_order() {
        let source = "compose! { pub A { resources {} schedules { Other {} Update { tick } } } }";
        let (_dir, meta) = workspace(source);
        let a = &discover(&meta)[0];
        let mut setup = Setup {
            executor: true,
            ..Setup::default()
        };
        assert_eq!(
            plan_setup(a, &a.schedules, &setup).unwrap().after,
            source.replace("resources", "runtime { AsyncRuntime, } resources")
        );
        setup.driver = Some(60);
        assert!(plan_setup(a, &a.schedules, &setup).is_err());
        let mut slots = a.schedules.clone();
        slots.reverse();
        slots[1].systems.push("run".into());
        setup.resources.push("Config".into());
        let edit = plan_setup(a, &slots, &setup).unwrap();
        assert_eq!(
            edit.after,
            "compose! { pub A { runtime { Runtime::fixed(60), AsyncRuntime, } resources { Config, } schedules { Update { tick } Other { run, } } } }"
        );
    }

    #[test]
    fn setup_changes_refuse_comment_loss_and_snapshot_mismatches() {
        let source = "compose! { pub A { runtime { /* keep */ AsyncRuntime } resources { Config(/* keep */ 1) } schedules {} } }";
        let (_dir, meta) = workspace(source);
        let a = &discover(&meta)[0];
        assert_eq!(a.setup.resources, ["Config(/* keep */ 1)"]);
        assert_eq!(
            plan(a, &[slot("X")]).unwrap().after,
            source.replace("schedules {}", "schedules { X {} }")
        );
        let mut setup = a.setup.clone();
        setup.executor = false;
        assert!(plan_setup(a, &[], &setup).is_err());
        setup = a.setup.clone();
        setup.resources.clear();
        assert!(plan_setup(a, &[], &setup).is_err());
        let mut stale = a.clone();
        stale.setup.executor = false;
        assert!(plan_setup(&stale, &[], &a.setup).is_err());
        assert_eq!(fs::read_to_string(&a.file).unwrap(), source);
    }

    #[test]
    fn validates_one_constructor_and_rejects_injected_sections() {
        let (_dir, meta) = workspace("compose! { pub A { schedules {} } }");
        let a = &discover(&meta)[0];
        for good in [
            "Marker",
            "::config::new(true)",
            r#"Config { path: Path("https://a/b") }"#,
        ] {
            validate_resource(good).unwrap();
        }
        for bad in [
            "",
            "1",
            "A, B",
            "A,",
            "A() // comment",
            "A(/*comment*/ 1)",
            "A { x: run!() }",
            "A } schedules {} } } fn inject() {} compose! { pub B { resources { B",
        ] {
            assert!(validate_resource(bad).is_err(), "{bad}");
            let setup = Setup {
                resources: vec![bad.into()],
                ..Setup::default()
            };
            assert!(plan_setup(a, &[], &setup).is_err(), "{bad}");
        }
    }

    #[test]
    fn previews_reorder_mount_and_unmount_without_touching_other_text() {
        let source = "\u{feff}/// Client\r\n#[cfg(test)]\r\ncompose! { pub Client { schedules {\r\n    A { old, }\r\n    ::tools :: B  { /* keep */ tick }\r\n    C {}\r\n} } } // end";
        let (_dir, meta) = workspace(source);
        let a = &discover(&meta)[0];
        assert!(a.setup.driver.is_none());
        let mut slots = vec![
            a.schedules[1].clone(),
            slot("crate::Physics"),
            slot("A"),
            slot("crate::Boot"),
        ];
        slots[1].systems.push("crate::step".into());
        slots[2].systems.push("new_tick".into());
        let change = plan(a, &slots).unwrap();
        assert_eq!(change.before, source);
        assert_eq!(fs::read_to_string(&a.file).unwrap(), source);
        let expected = source.replace("    A { old, }\r\n", "").replace(
            "C {}",
            "crate::Physics { crate::step, }\r\n    A { new_tick, }\r\n    crate::Boot {}",
        );
        assert_eq!(change.after, expected);
        change.commit().unwrap();
        assert_eq!(discover(&meta)[0].schedules, slots);
        assert!(plan(a, &slots).is_err());
    }

    #[test]
    fn runtime_allows_supplementing_but_not_moving_or_removing_standard_slots() {
        let (_dir, meta) = workspace(SOURCE);
        let a = &discover(&meta)[1];
        assert!(a.setup.driver.is_some());
        let mut slots = a.schedules.clone();
        slots.insert(1, slot("PreUpdate"));
        let change = plan(a, &slots).unwrap();
        assert!(change.after.contains("Startup { /* keep */ init, }"));
        assert!(change.after.contains("player :: movement, second, third,"));
        slots.swap(1, 2);
        assert!(plan(a, &slots).is_err());
        slots.remove(1);
        assert!(plan(a, &slots).is_err());
    }

    #[test]
    fn rejects_unsafe_comments_and_stale_previews() {
        let source = "compose! { pub X { schedules { A {} /* gap */ B {} } } }\ncompose! { pub Y { schedules { A { /* keep */ } } } }";
        let (_dir, meta) = workspace(source);
        let items = discover(&meta);
        for a in &items {
            assert!(plan(a, &[]).is_err());
        }
        let a = &items[0];
        let mut slots = a.schedules.clone();
        slots[1].systems.push("run".into());
        let change = plan(a, &slots).unwrap();
        assert_eq!(change.after, source.replace("B {}", "B { run, }"));
        fs::write(&a.file, "// external").unwrap();
        assert!(plan(a, &slots).is_err());
        assert!(change.commit().is_err());
        assert_eq!(fs::read_to_string(&a.file).unwrap(), "// external");
    }

    #[test]
    fn validates_paths_and_round_trips_empty_section() {
        let source = "use tools::{Other as Alias}; mod inner { struct r#Existing; } compose! { pub Client { schedules {} } }";
        let (_dir, meta) = workspace(source);
        let a = &discover(&meta)[0];
        for label in [
            "A {} B",
            "A/* comment */",
            "crate::Update",
            "A::<B>",
            "X } } } fn bad() {",
        ] {
            assert!(plan(a, &[slot(label)]).is_err(), "{label}");
        }
        assert!(plan(a, &[slot("A"), slot("r#A")]).is_err());
        plan(a, &[slot("::domain_core::Physics")])
            .unwrap()
            .commit()
            .unwrap();
        let a = &discover(&meta)[0];
        assert_eq!(plan(a, &[]).unwrap().after, source);
    }

    #[test]
    fn edits_only_selected_bodies_and_rejects_reusing_snapshot() {
        let (_dir, meta) = workspace(SOURCE);
        let items = discover(&meta);
        assert_eq!(items.len(), 2);
        let a = &items[1];
        assert_eq!(a.error, None);
        assert_eq!(a.name, "GameClient");
        assert!(a.file.is_absolute());
        assert_eq!(
            a.schedules[1].systems,
            ["player::movement", "second", "third"]
        );
        assert_eq!(a.schedules[2].label, "玩法");
        let changes = [
            vec!["init".into()],
            vec!["third".into(), "新::run".into(), "player::movement".into()],
            vec![],
        ];
        save(a, &changes).unwrap();
        let expected = SOURCE
            .replace(
                "player :: movement, second, third,",
                "third,\r\n    新::run,\r\n    player::movement,",
            )
            .replace("玩法 { old, }", "玩法 {}");
        assert_eq!(fs::read_to_string(&a.file).unwrap(), expected);
        assert!(save(&items[0], &[vec![]]).is_err());
        assert_eq!(fs::read_to_string(&a.file).unwrap(), expected);
    }

    #[test]
    fn invalid_changes_are_transactional() {
        let (_dir, meta) = workspace(SOURCE);
        let a = &discover(&meta)[1];
        assert!(save(a, &[]).is_err());
        assert!(save(a, &[vec![], vec![], vec![]]).is_err());
        for bad in [
            "foo()",
            "foo::<Bar>",
            "x, y",
            "foo/* lost */",
            "init",
            "x } } } } fn bad() {",
        ] {
            assert!(
                save(a, &[vec!["init".into()], vec![bad.into()], vec![]]).is_err(),
                "{bad}"
            );
        }
        assert_eq!(fs::read_to_string(&a.file).unwrap(), SOURCE);
    }

    #[test]
    fn invalid_syntax_and_non_compose_roles() {
        let (_dir, mut meta) = workspace("compose! { pub X { schedules { Test { call() } } } }");
        for text in [None, Some("compose! { ")] {
            if let Some(text) = text {
                fs::write(meta.workspace_root.join("src/lib.rs"), text).unwrap();
            }
            let items = discover(&meta);
            assert_eq!(items.len(), 1);
            assert!(items[0].error.is_some());
            assert!(save(&items[0], &[]).is_err());
        }
        meta.packages[0].metadata["sekaio"]["role"] = "app".into();
        assert!(discover(&meta).is_empty());
    }

    const CUSTOM: &str = "// recurring\r\nmod inner { /* 中文 */ #[derive(Debug, sekaio::Schedule)] #[sekaio(/* keep */ recurring,)] pub struct 玩法; }\r\n";

    #[test]
    fn schedule_uses_exact_identity_and_rechecks_lifetime() {
        let (_dir, meta) = workspace(CUSTOM);
        let root = meta.workspace_root.as_std_path();
        let mut d = sekaio_discovery::index_workspace(&meta)
            .definitions
            .remove(0);
        let file = root.join(&d.file);
        d.column += 1;
        assert!(set_once(root, &d, true).is_err());
        d.column -= 1;
        d.once = Some(true);
        assert!(set_once(root, &d, false).is_err());
        d.once = Some(false);
        set_once(root, &d, true).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            CUSTOM.replace("recurring,", "once,")
        );
        assert!(set_once(root, &d, false).is_err());
        let d = sekaio_discovery::index_workspace(&meta)
            .definitions
            .remove(0);
        set_once(root, &d, false).unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), CUSTOM);
    }

    #[test]
    fn rejects_reserved_schedules_and_traversal() {
        let (_dir, meta) = workspace(&CUSTOM.replace("玩法", "Startup"));
        let root = meta.workspace_root.as_std_path();
        let mut d = sekaio_discovery::index_workspace(&meta)
            .definitions
            .remove(0);
        assert!(set_once(root, &d, true).is_err());
        fs::write(root.join(&d.file), CUSTOM).unwrap();
        d.name = "玩法".into();
        d.file = "src/../src/lib.rs".into();
        assert!(set_once(root, &d, true).is_err());
        assert_eq!(fs::read_to_string(root.join(&d.file)).unwrap(), CUSTOM);
    }

    #[test]
    fn concurrent_saves_do_not_overwrite_each_other() {
        let (_dir, meta) = workspace(SOURCE);
        let items = discover(&meta);
        let a = &items[0];
        std::thread::scope(|scope| {
            let first = scope.spawn(|| save(a, &[vec!["alpha".into()]]));
            let second = scope.spawn(|| save(a, &[vec!["beta".into()]]));
            assert_ne!(
                first.join().unwrap().is_ok(),
                second.join().unwrap().is_ok()
            );
        });
        let actual = fs::read_to_string(&a.file).unwrap();
        assert!(
            ["alpha,", "beta,"]
                .iter()
                .any(|p| actual == SOURCE.replace("one,", p))
        );
    }

    #[test]
    fn rejects_external_schedule_and_ambiguous_attributes() {
        let (_dir, meta) = workspace(CUSTOM);
        let root = meta.workspace_root.as_std_path();
        let mut d = sekaio_discovery::index_workspace(&meta)
            .definitions
            .remove(0);
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("schedule.rs");
        fs::write(&path, CUSTOM).unwrap();
        d.file = path.clone();
        assert!(set_once(root, &d, true).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), CUSTOM);
        let file = root.join("src/lib.rs");
        let invalid = CUSTOM.replace("/* keep */", "once,     ");
        fs::write(&file, &invalid).unwrap();
        d.file = file.clone();
        assert!(set_once(root, &d, true).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), invalid);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirects_even_with_identical_contents() {
        use std::os::unix::fs::symlink;
        let (_dir, meta) = workspace(SOURCE);
        let a = &discover(&meta)[0];
        let src = a.file.parent().unwrap();
        let real = src.with_file_name("real");
        fs::rename(src, &real).unwrap();
        symlink(&real, src).unwrap();
        assert!(save(a, &[vec![]]).is_err());
        assert!(discover(&meta)[0].error.is_some());
        assert_eq!(fs::read_to_string(&a.file).unwrap(), SOURCE);
    }
}
