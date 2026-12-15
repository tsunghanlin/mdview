use crate::model::{
    inlines_to_plain_text, AlertKind, Block, CarouselSlide, Document, Inline, LinkKind, LinkRef,
    ListItem, TableAlignment, TocEntry,
};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

struct ParseContext {
    base_dir: PathBuf,
    toc: Vec<TocEntry>,
    slug_counts: HashMap<String, usize>,
    links: Vec<LinkRef>,
    carousel_count: usize,
    mermaid_count: usize,
    carousels: Vec<Vec<String>>,
    details_blocks: Vec<RawDetails>,
    math_blocks: Vec<String>,
}

struct RawDetails {
    summary: String,
    open: bool,
    body: String,
}

impl ParseContext {
    fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            toc: Vec::new(),
            slug_counts: HashMap::new(),
            links: Vec::new(),
            carousel_count: 0,
            mermaid_count: 0,
            carousels: Vec::new(),
            details_blocks: Vec::new(),
            math_blocks: Vec::new(),
        }
    }

    fn make_slug(&mut self, heading_text: &str) -> String {
        let mut base = String::new();
        let mut prev_dash = false;
        for ch in heading_text.trim().chars() {
            if ch.is_alphanumeric() {
                for lc in ch.to_lowercase() {
                    base.push(lc);
                }
                prev_dash = false;
            } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !base.is_empty() && !prev_dash
            {
                base.push('-');
                prev_dash = true;
            }
        }
        let base = base.trim_matches('-').to_string();
        let base = if base.is_empty() {
            "section".to_string()
        } else {
            base
        };

        let count = self.slug_counts.entry(base.clone()).or_insert(0);
        let slug = if *count == 0 {
            base
        } else {
            format!("{}-{}", base, *count)
        };
        *count += 1;
        slug
    }

    fn record_link(&mut self, label: String, url: String, kind: LinkKind) {
        if !self.links.iter().any(|l| l.url == url && l.label == label) {
            self.links.push(LinkRef { label, url, kind });
        }
    }
}

pub fn parse_document(input: &str, source_path: Option<PathBuf>) -> Document {
    let base_dir = source_path
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let clean_input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let (frontmatter, body) = extract_frontmatter(clean_input);

    let mut ctx = ParseContext::new(base_dir.clone());
    let blocks = parse_markdown_body(body, &mut ctx, true);

    let title = frontmatter
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("title"))
        .map(|(_, v)| v.clone())
        .or_else(|| ctx.toc.first().map(|t| t.title.clone()))
        .or_else(|| {
            source_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "Untitled Markdown".to_string());

    Document {
        title,
        source_path,
        base_dir,
        frontmatter,
        blocks,
        toc: ctx.toc,
        links: ctx.links,
        carousel_count: ctx.carousel_count,
        mermaid_count: ctx.mermaid_count,
    }
}

fn extract_frontmatter(input: &str) -> (Vec<(String, String)>, &str) {
    let Some(rest) = input
        .strip_prefix("---\n")
        .or_else(|| input.strip_prefix("---\r\n"))
    else {
        return (Vec::new(), input);
    };

    let mut pos = 0;
    let mut found_end = None;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            found_end = Some((pos, pos + line.len()));
            break;
        }
        pos += line.len();
    }

    let Some((yaml_end, body_start)) = found_end else {
        return (Vec::new(), input);
    };

    let yaml_chunk = &rest[..yaml_end];
    let mut pairs = Vec::new();
    for line in yaml_chunk.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches(&['"', '\''][..]).to_string();
            if !key.is_empty() {
                pairs.push((key, val));
            }
        }
    }

    if pairs.is_empty() {
        return (Vec::new(), input);
    }

    (pairs, &rest[body_start..])
}

fn preprocess_special_blocks(input: &str, ctx: &mut ParseContext) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut out = String::with_capacity(input.len() + 128);
    let mut i = 0;

    // Track regular fenced code blocks so we never touch carousel/details/math inside code
    let mut in_fence: Option<(char, usize)> = None;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();

        if let Some((fch, flen)) = in_fence {
            out.push_str(line);
            out.push('\n');
            if is_closing_fence(trimmed, fch, flen) {
                in_fence = None;
            }
            i += 1;
            continue;
        }

        // Check if opening a carousel block (e.g. ````carousel)
        if let Some((fch, flen, info)) = parse_opening_fence(trimmed) {
            if fch == '`' && info.trim().eq_ignore_ascii_case("carousel") {
                let mut inner_lines = Vec::new();
                i += 1;
                let mut nested_fence: Option<(char, usize)> = None;
                while i < lines.len() {
                    let cur = lines[i];
                    let cur_t = cur.trim_start();
                    if let Some((nfch, nflen)) = nested_fence {
                        inner_lines.push(cur);
                        if is_closing_fence(cur_t, nfch, nflen) {
                            nested_fence = None;
                        }
                        i += 1;
                        continue;
                    }
                    if is_closing_fence(cur_t, '`', flen) {
                        i += 1;
                        break;
                    }
                    if let Some((nfch, nflen, _)) = parse_opening_fence(cur_t) {
                        if nflen < flen || nfch != '`' {
                            nested_fence = Some((nfch, nflen));
                        }
                    }
                    inner_lines.push(cur);
                    i += 1;
                }
                let slides = split_carousel_slides(&inner_lines);
                let idx = ctx.carousels.len();
                ctx.carousels.push(slides);
                out.push_str(&format!("\n<!--MDVIEW_CAROUSEL_{}-->\n\n", idx));
                continue;
            } else {
                in_fence = Some((fch, flen));
                out.push_str(line);
                out.push('\n');
                i += 1;
                continue;
            }
        }

        // Check standalone display math block: $$ on own line
        if trimmed.trim() == "$$" {
            let mut math_lines = Vec::new();
            let start_i = i;
            i += 1;
            let mut closed = false;
            while i < lines.len() {
                if lines[i].trim() == "$$" {
                    closed = true;
                    i += 1;
                    break;
                }
                math_lines.push(lines[i]);
                i += 1;
            }
            if closed {
                let idx = ctx.math_blocks.len();
                ctx.math_blocks.push(math_lines.join("\n").trim().to_string());
                out.push_str(&format!("\n<!--MDVIEW_MATHBLOCK_{}-->\n\n", idx));
                continue;
            } else {
                // Unclosed $$; restore verbatim
                i = start_i;
            }
        } else if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            if !inner.is_empty() && !inner.contains("$$") {
                let idx = ctx.math_blocks.len();
                ctx.math_blocks.push(inner.to_string());
                out.push_str(&format!("\n<!--MDVIEW_MATHBLOCK_{}-->\n\n", idx));
                i += 1;
                continue;
            }
        }

        // Check top-level <details> block
        let lower_t = trimmed.to_ascii_lowercase();
        if lower_t.starts_with("<details") && lower_t.contains('>') && !lower_t.contains("</details>")
        {
            let open = lower_t.contains(" open") || lower_t.contains("open>");
            let start_i = i;
            let mut body_lines = Vec::new();
            let mut summary = "Details".to_string();
            let mut depth = 1usize;
            i += 1;
            let mut closed = false;
            let mut nested_fence: Option<(char, usize)> = None;

            while i < lines.len() {
                let cur = lines[i];
                let ct = cur.trim();
                let cl = ct.to_ascii_lowercase();

                if let Some((nfch, nflen)) = nested_fence {
                    body_lines.push(cur);
                    if is_closing_fence(cur.trim_start(), nfch, nflen) {
                        nested_fence = None;
                    }
                    i += 1;
                    continue;
                }
                if let Some((nfch, nflen, _)) = parse_opening_fence(cur.trim_start()) {
                    nested_fence = Some((nfch, nflen));
                    body_lines.push(cur);
                    i += 1;
                    continue;
                }

                if cl.starts_with("<details") {
                    depth += 1;
                } else if cl.starts_with("</details>") || cl == "</details>" {
                    depth -= 1;
                    if depth == 0 {
                        closed = true;
                        i += 1;
                        break;
                    }
                }

                if depth == 1 && cl.starts_with("<summary") && cl.contains("</summary>") {
                    if let (Some(gt), Some(end)) = (ct.find('>'), cl.rfind("</summary>")) {
                        if end > gt {
                            summary = strip_simple_html_tags(&ct[gt + 1..end]).trim().to_string();
                            i += 1;
                            continue;
                        }
                    }
                }

                body_lines.push(cur);
                i += 1;
            }

            if closed {
                let idx = ctx.details_blocks.len();
                ctx.details_blocks.push(RawDetails {
                    summary,
                    open,
                    body: body_lines.join("\n"),
                });
                out.push_str(&format!("\n<!--MDVIEW_DETAILS_{}-->\n\n", idx));
                continue;
            } else {
                i = start_i;
            }
        }

        out.push_str(line);
        out.push('\n');
        i += 1;
    }

    out
}

fn split_carousel_slides(lines: &[&str]) -> Vec<String> {
    let mut slides = Vec::new();
    let mut cur = Vec::new();
    let mut nested_fence: Option<(char, usize)> = None;

    for &line in lines {
        let trimmed = line.trim();
        if let Some((fch, flen)) = nested_fence {
            cur.push(line);
            if is_closing_fence(line.trim_start(), fch, flen) {
                nested_fence = None;
            }
            continue;
        }
        if let Some((fch, flen, _)) = parse_opening_fence(line.trim_start()) {
            nested_fence = Some((fch, flen));
            cur.push(line);
            continue;
        }
        if trimmed.eq_ignore_ascii_case("<!-- slide -->") {
            let chunk = cur.join("\n").trim().to_string();
            if !chunk.is_empty() {
                slides.push(chunk);
            }
            cur.clear();
        } else {
            cur.push(line);
        }
    }
    let chunk = cur.join("\n").trim().to_string();
    if !chunk.is_empty() {
        slides.push(chunk);
    }
    slides
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = &trimmed[count..];
    // Per CommonMark: backtick info string cannot contain backticks
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count, info))
}

fn is_closing_fence(trimmed: &str, fch: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn strip_simple_html_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

enum Container {
    Root(Vec<Block>),
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    CodeBlock {
        lang: String,
        code: String,
    },
    BlockQuote {
        alert: Option<AlertKind>,
        blocks: Vec<Block>,
    },
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    ListItem {
        checked: Option<bool>,
        blocks: Vec<Block>,
    },
    Table {
        alignments: Vec<TableAlignment>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        in_head: bool,
    },
    TableRow {
        cells: Vec<Vec<Inline>>,
    },
    TableCell {
        inlines: Vec<Inline>,
    },
    FootnoteDef {
        label: String,
        blocks: Vec<Block>,
    },
    HtmlBlock(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Superscript(Vec<Inline>),
    Subscript(Vec<Inline>),
    Link {
        url: String,
        title: String,
        inlines: Vec<Inline>,
    },
    Image {
        src: String,
        title: String,
        alt_inlines: Vec<Inline>,
    },
}

fn parse_markdown_body(input: &str, ctx: &mut ParseContext, record_toc: bool) -> Vec<Block> {
    let preprocessed = preprocess_special_blocks(input, ctx);

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_GFM);
    opts.insert(Options::ENABLE_SUPERSCRIPT);
    opts.insert(Options::ENABLE_SUBSCRIPT);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);

    let parser = Parser::new_ext(&preprocessed, opts);
    let mut stack: Vec<Container> = vec![Container::Root(Vec::new())];
    let mut inline_html_tag_stack: Vec<String> = Vec::new();
    let mut in_script_tag = false;

    for event in parser {
        if in_script_tag {
            if let Event::InlineHtml(ref h) | Event::Html(ref h) = event {
                if h.to_ascii_lowercase().contains("</script") {
                    in_script_tag = false;
                }
            }
            continue;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    stack.push(Container::Heading {
                        level: level as u8,
                        inlines: Vec::new(),
                    });
                }
                Tag::Paragraph => stack.push(Container::Paragraph(Vec::new())),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    stack.push(Container::CodeBlock {
                        lang,
                        code: String::new(),
                    });
                }
                Tag::BlockQuote(kind) => {
                    let alert = kind.map(|k| match k {
                        BlockQuoteKind::Note => AlertKind::Note,
                        BlockQuoteKind::Tip => AlertKind::Tip,
                        BlockQuoteKind::Important => AlertKind::Important,
                        BlockQuoteKind::Warning => AlertKind::Warning,
                        BlockQuoteKind::Caution => AlertKind::Caution,
                    });
                    stack.push(Container::BlockQuote {
                        alert,
                        blocks: Vec::new(),
                    });
                }
                Tag::List(start_opt) => {
                    stack.push(Container::List {
                        ordered: start_opt.is_some(),
                        start: start_opt.unwrap_or(1),
                        items: Vec::new(),
                    });
                }
                Tag::Item => {
                    stack.push(Container::ListItem {
                        checked: None,
                        blocks: Vec::new(),
                    });
                }
                Tag::Table(aligns) => {
                    let alignments = aligns
                        .into_iter()
                        .map(|a| match a {
                            Alignment::None => TableAlignment::None,
                            Alignment::Left => TableAlignment::Left,
                            Alignment::Center => TableAlignment::Center,
                            Alignment::Right => TableAlignment::Right,
                        })
                        .collect();
                    stack.push(Container::Table {
                        alignments,
                        headers: Vec::new(),
                        rows: Vec::new(),
                        in_head: false,
                    });
                }
                Tag::TableHead => {
                    if let Some(Container::Table { in_head, .. }) = stack.last_mut() {
                        *in_head = true;
                    }
                    stack.push(Container::TableRow { cells: Vec::new() });
                }
                Tag::TableRow => {
                    stack.push(Container::TableRow { cells: Vec::new() });
                }
                Tag::TableCell => {
                    stack.push(Container::TableCell {
                        inlines: Vec::new(),
                    });
                }
                Tag::FootnoteDefinition(label) => {
                    stack.push(Container::FootnoteDef {
                        label: label.to_string(),
                        blocks: Vec::new(),
                    });
                }
                Tag::HtmlBlock => stack.push(Container::HtmlBlock(String::new())),
                Tag::Strong => stack.push(Container::Strong(Vec::new())),
                Tag::Emphasis => stack.push(Container::Emphasis(Vec::new())),
                Tag::Strikethrough => stack.push(Container::Strikethrough(Vec::new())),
                Tag::Superscript => stack.push(Container::Superscript(Vec::new())),
                Tag::Subscript => stack.push(Container::Subscript(Vec::new())),
                Tag::Link {
                    dest_url, title, ..
                } => {
                    stack.push(Container::Link {
                        url: dest_url.to_string(),
                        title: title.to_string(),
                        inlines: Vec::new(),
                    });
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    stack.push(Container::Image {
                        src: dest_url.to_string(),
                        title: title.to_string(),
                        alt_inlines: Vec::new(),
                    });
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    if let Some(Container::Heading { level, inlines }) = stack.pop() {
                        let plain = inlines_to_plain_text(&inlines);
                        let id = ctx.make_slug(&plain);
                        if record_toc {
                            ctx.toc.push(TocEntry {
                                level,
                                title: plain,
                                id: id.clone(),
                            });
                        }
                        push_block(
                            &mut stack,
                            Block::Heading {
                                level,
                                id,
                                content: inlines,
                            },
                        );
                    }
                }
                TagEnd::Paragraph => {
                    if let Some(Container::Paragraph(inlines)) = stack.pop() {
                        push_block(&mut stack, Block::Paragraph { content: inlines });
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Container::CodeBlock { lang, code }) = stack.pop() {
                        let clean_code = code.trim_end_matches('\n').to_string();
                        if lang.eq_ignore_ascii_case("mermaid") {
                            let idx = ctx.mermaid_count;
                            ctx.mermaid_count += 1;
                            push_block(
                                &mut stack,
                                Block::Mermaid {
                                    code: clean_code,
                                    index: idx,
                                },
                            );
                        } else {
                            push_block(
                                &mut stack,
                                Block::CodeBlock {
                                    lang,
                                    code: clean_code,
                                },
                            );
                        }
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Container::BlockQuote { alert, mut blocks }) = stack.pop() {
                        let detected_alert = alert.or_else(|| detect_inline_alert(&mut blocks));
                        let block = match detected_alert {
                            Some(kind) => Block::Alert { kind, blocks },
                            None => Block::BlockQuote { blocks },
                        };
                        push_block(&mut stack, block);
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Container::List {
                        ordered,
                        start,
                        items,
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            Block::List {
                                ordered,
                                start,
                                items,
                            },
                        );
                    }
                }
                TagEnd::Item => {
                    if let Some(Container::ListItem { checked, blocks }) = stack.pop() {
                        if let Some(Container::List { items, .. }) = stack.last_mut() {
                            items.push(ListItem { checked, blocks });
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(Container::Table {
                        alignments,
                        headers,
                        rows,
                        ..
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            Block::Table {
                                alignments,
                                headers,
                                rows,
                            },
                        );
                    }
                }
                TagEnd::TableHead => {
                    if let Some(Container::TableRow { cells }) = stack.pop() {
                        if let Some(Container::Table {
                            headers, in_head, ..
                        }) = stack.last_mut()
                        {
                            *headers = cells;
                            *in_head = false;
                        }
                    }
                }
                TagEnd::TableRow => {
                    if let Some(Container::TableRow { cells }) = stack.pop() {
                        if let Some(Container::Table { rows, .. }) = stack.last_mut() {
                            rows.push(cells);
                        }
                    }
                }
                TagEnd::TableCell => {
                    if let Some(Container::TableCell { inlines }) = stack.pop() {
                        if let Some(Container::TableRow { cells }) = stack.last_mut() {
                            cells.push(inlines);
                        }
                    }
                }
                TagEnd::FootnoteDefinition => {
                    if let Some(Container::FootnoteDef { label, blocks }) = stack.pop() {
                        push_block(&mut stack, Block::FootnoteDef { label, blocks });
                    }
                }
                TagEnd::HtmlBlock => {
                    if let Some(Container::HtmlBlock(html)) = stack.pop() {
                        let trimmed = html.trim();
                        if let Some(idx) = parse_placeholder(trimmed, "MDVIEW_CAROUSEL_") {
                            if let Some(raw_slides) = ctx.carousels.get(idx).cloned() {
                                let c_idx = ctx.carousel_count;
                                ctx.carousel_count += 1;
                                let slides = raw_slides
                                    .iter()
                                    .map(|s| CarouselSlide {
                                        blocks: parse_markdown_body(s, ctx, false),
                                    })
                                    .collect();
                                push_block(
                                    &mut stack,
                                    Block::Carousel {
                                        index: c_idx,
                                        slides,
                                    },
                                );
                            }
                        } else if let Some(idx) = parse_placeholder(trimmed, "MDVIEW_MATHBLOCK_") {
                            if let Some(tex) = ctx.math_blocks.get(idx).cloned() {
                                push_block(&mut stack, Block::MathBlock { tex });
                            }
                        } else if let Some(idx) = parse_placeholder(trimmed, "MDVIEW_DETAILS_") {
                            if let Some(raw) = ctx.details_blocks.get(idx) {
                                let summary = raw.summary.clone();
                                let open = raw.open;
                                let body = raw.body.clone();
                                let inner_blocks = parse_markdown_body(&body, ctx, false);
                                push_block(
                                    &mut stack,
                                    Block::Details {
                                        summary,
                                        open,
                                        blocks: inner_blocks,
                                    },
                                );
                            }
                        } else {
                            push_block(&mut stack, Block::HtmlBlock { html });
                        }
                    }
                }
                TagEnd::Strong => {
                    if let Some(Container::Strong(inlines)) = stack.pop() {
                        push_inline(&mut stack, Inline::Strong(inlines));
                    }
                }
                TagEnd::Emphasis => {
                    if let Some(Container::Emphasis(inlines)) = stack.pop() {
                        push_inline(&mut stack, Inline::Emphasis(inlines));
                    }
                }
                TagEnd::Strikethrough => {
                    if let Some(Container::Strikethrough(inlines)) = stack.pop() {
                        push_inline(&mut stack, Inline::Strikethrough(inlines));
                    }
                }
                TagEnd::Superscript => {
                    if let Some(Container::Superscript(inlines)) = stack.pop() {
                        push_inline(&mut stack, Inline::Superscript(inlines));
                    }
                }
                TagEnd::Subscript => {
                    if let Some(Container::Subscript(inlines)) = stack.pop() {
                        push_inline(&mut stack, Inline::Subscript(inlines));
                    }
                }
                TagEnd::Link => {
                    if let Some(Container::Link {
                        url,
                        title,
                        inlines,
                    }) = stack.pop()
                    {
                        let kind = classify_link(&url, &ctx.base_dir);
                        let label = {
                            let p = inlines_to_plain_text(&inlines);
                            if p.is_empty() {
                                url.clone()
                            } else {
                                p
                            }
                        };
                        ctx.record_link(label, url.clone(), kind.clone());
                        push_inline(
                            &mut stack,
                            Inline::Link {
                                url,
                                title,
                                content: inlines,
                                kind,
                            },
                        );
                    }
                }
                TagEnd::Image => {
                    if let Some(Container::Image {
                        src,
                        title,
                        alt_inlines,
                    }) = stack.pop()
                    {
                        let alt = inlines_to_plain_text(&alt_inlines);
                        let resolved_path = resolve_local_path(&src, &ctx.base_dir);
                        if let Some(ref p) = resolved_path {
                            let lbl = if alt.is_empty() {
                                format!("[Image] {}", Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| src.clone()))
                            } else {
                                format!("[Image] {}", alt.chars().take(60).collect::<String>())
                            };
                            ctx.record_link(
                                lbl,
                                src.clone(),
                                LinkKind::Image { path: p.clone() },
                            );
                        }
                        push_inline(
                            &mut stack,
                            Inline::Image {
                                src,
                                resolved_path,
                                alt,
                                title,
                            },
                        );
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some(Container::CodeBlock { code, .. }) = stack.last_mut() {
                    code.push_str(&text);
                } else if let Some(Container::HtmlBlock(html)) = stack.last_mut() {
                    html.push_str(&text);
                } else if inline_html_tag_stack.last().map(String::as_str) == Some("kbd") {
                    push_inline(&mut stack, Inline::Kbd(text.to_string()));
                } else if inline_html_tag_stack.last().map(String::as_str) == Some("sup") {
                    push_inline(&mut stack, Inline::Superscript(vec![Inline::Text(text.to_string())]));
                } else if inline_html_tag_stack.last().map(String::as_str) == Some("sub") {
                    push_inline(&mut stack, Inline::Subscript(vec![Inline::Text(text.to_string())]));
                } else {
                    for piece in split_inline_math(&text) {
                        push_inline(&mut stack, piece);
                    }
                }
            }
            Event::Code(code) => {
                push_inline(&mut stack, Inline::Code(code.to_string()));
            }
            Event::Html(html) => {
                if let Some(Container::HtmlBlock(buf)) = stack.last_mut() {
                    buf.push_str(&html);
                } else {
                    push_block(
                        &mut stack,
                        Block::HtmlBlock {
                            html: html.to_string(),
                        },
                    );
                }
            }
            Event::InlineHtml(html) => {
                let raw = html.as_ref();
                let lower = raw.trim().to_ascii_lowercase();
                if lower.starts_with("<script") {
                    if !lower.contains("</script") {
                        in_script_tag = true;
                    }
                } else if lower == "<br>" || lower == "<br/>" || lower == "<br />" {
                    push_inline(&mut stack, Inline::HardBreak);
                } else if lower == "<kbd>" {
                    inline_html_tag_stack.push("kbd".to_string());
                } else if lower == "</kbd>" {
                    if inline_html_tag_stack.last().map(String::as_str) == Some("kbd") {
                        inline_html_tag_stack.pop();
                    }
                } else if lower == "<sup>" {
                    inline_html_tag_stack.push("sup".to_string());
                } else if lower == "</sup>" {
                    if inline_html_tag_stack.last().map(String::as_str) == Some("sup") {
                        inline_html_tag_stack.pop();
                    }
                } else if lower == "<sub>" {
                    inline_html_tag_stack.push("sub".to_string());
                } else if lower == "</sub>" {
                    if inline_html_tag_stack.last().map(String::as_str) == Some("sub") {
                        inline_html_tag_stack.pop();
                    }
                } else if lower.starts_with("<img ") {
                    if let Some((src, alt)) = parse_img_tag(raw) {
                        let resolved_path = resolve_local_path(&src, &ctx.base_dir);
                        push_inline(
                            &mut stack,
                            Inline::Image {
                                src,
                                resolved_path,
                                alt,
                                title: String::new(),
                            },
                        );
                    } else {
                        push_inline(&mut stack, Inline::RawHtml(raw.to_string()));
                    }
                } else {
                    push_inline(&mut stack, Inline::RawHtml(raw.to_string()));
                }
            }
            Event::FootnoteReference(label) => {
                push_inline(&mut stack, Inline::FootnoteRef(label.to_string()));
            }
            Event::SoftBreak => {
                push_inline(&mut stack, Inline::SoftBreak);
            }
            Event::HardBreak => {
                push_inline(&mut stack, Inline::HardBreak);
            }
            Event::Rule => {
                push_block(&mut stack, Block::ThematicBreak);
            }
            Event::TaskListMarker(checked) => {
                for container in stack.iter_mut().rev() {
                    if let Container::ListItem {
                        checked: item_checked,
                        ..
                    } = container
                    {
                        *item_checked = Some(checked);
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    match stack.pop() {
        Some(Container::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

fn push_block(stack: &mut [Container], block: Block) {
    for container in stack.iter_mut().rev() {
        match container {
            Container::Root(blocks)
            | Container::BlockQuote { blocks, .. }
            | Container::ListItem { blocks, .. }
            | Container::FootnoteDef { blocks, .. } => {
                blocks.push(block);
                return;
            }
            _ => {}
        }
    }
}

fn push_inline(stack: &mut [Container], inline: Inline) {
    // Coalesce adjacent Text nodes for cleaner AST
    for container in stack.iter_mut().rev() {
        let target: Option<&mut Vec<Inline>> = match container {
            Container::Heading { inlines, .. }
            | Container::Paragraph(inlines)
            | Container::TableCell { inlines }
            | Container::Strong(inlines)
            | Container::Emphasis(inlines)
            | Container::Strikethrough(inlines)
            | Container::Superscript(inlines)
            | Container::Subscript(inlines)
            | Container::Link { inlines, .. } => Some(inlines),
            Container::Image { alt_inlines, .. } => Some(alt_inlines),
            Container::ListItem { blocks, .. } => {
                // Tight list items in pulldown-cmark emit inline text directly inside Item
                if !matches!(blocks.last(), Some(Block::Paragraph { .. })) {
                    blocks.push(Block::Paragraph {
                        content: Vec::new(),
                    });
                }
                if let Some(Block::Paragraph { content }) = blocks.last_mut() {
                    Some(content)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(vec) = target {
            if let Inline::Text(new_s) = &inline {
                if let Some(Inline::Text(prev)) = vec.last_mut() {
                    prev.push_str(new_s);
                    return;
                }
            }
            vec.push(inline);
            return;
        }
    }
}

fn parse_placeholder(trimmed: &str, prefix: &str) -> Option<usize> {
    let inner = trimmed.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    inner.strip_prefix(prefix)?.parse::<usize>().ok()
}

fn detect_inline_alert(blocks: &mut Vec<Block>) -> Option<AlertKind> {
    let first = blocks.first_mut()?;
    let Block::Paragraph { content } = first else {
        return None;
    };
    let first_inline = content.first_mut()?;
    let Inline::Text(txt) = first_inline else {
        return None;
    };

    static ALERT_RE: OnceLock<Regex> = OnceLock::new();
    let re = ALERT_RE.get_or_init(|| {
        Regex::new(r"^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?:\s+|$)").unwrap()
    });

    let caps = re.captures(txt)?;
    let kind = AlertKind::from_tag(caps.get(1)?.as_str())?;
    let match_end = caps.get(0)?.end();
    let remainder = txt[match_end..].to_string();
    if remainder.is_empty() {
        content.remove(0);
        // Strip leading SoftBreak / HardBreak left after `[!NOTE]\n`
        if matches!(content.first(), Some(Inline::SoftBreak | Inline::HardBreak)) {
            content.remove(0);
        }
    } else {
        *txt = remainder;
    }

    if content.is_empty() {
        blocks.remove(0);
    }
    Some(kind)
}

fn parse_img_tag(raw: &str) -> Option<(String, String)> {
    static SRC_RE: OnceLock<Regex> = OnceLock::new();
    static ALT_RE: OnceLock<Regex> = OnceLock::new();
    let src_re = SRC_RE.get_or_init(|| Regex::new(r#"(?i)src\s*=\s*["']([^"']+)["']"#).unwrap());
    let alt_re = ALT_RE.get_or_init(|| Regex::new(r#"(?i)alt\s*=\s*["']([^"']*)["']"#).unwrap());
    let src = src_re.captures(raw)?.get(1)?.as_str().to_string();
    let alt = alt_re
        .captures(raw)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    Some((src, alt))
}

/// Currency-safe inline math splitter (`$...$` and inline `$$...$$`).
/// Avoids false positives on currency amounts like "$100 to $200" or "$50".
fn split_inline_math(text: &str) -> Vec<Inline> {
    if !text.contains('$') {
        return vec![Inline::Text(text.to_string())];
    }

    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut plain_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'$' {
            i += 1;
            continue;
        }
        // Escaped \$
        if i > 0 && bytes[i - 1] == b'\\' {
            i += 1;
            continue;
        }
        // Inline $$...$$
        if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
            if let Some(rel_end) = text[i + 2..].find("$$") {
                let expr = text[i + 2..i + 2 + rel_end].trim();
                if !expr.is_empty() {
                    if i > plain_start {
                        out.push(Inline::Text(text[plain_start..i].to_string()));
                    }
                    out.push(Inline::Math(expr.to_string()));
                    i = i + 2 + rel_end + 2;
                    plain_start = i;
                    continue;
                }
            }
            i += 2;
            continue;
        }

        // Opening single $: must NOT be preceded by alphanumeric, must NOT be followed by space
        let prev_ok = i == 0 || !text[..i].chars().next_back().unwrap().is_alphanumeric();
        let next_ch = text[i + 1..].chars().next();
        let next_ok = matches!(next_ch, Some(c) if !c.is_whitespace() && c != '$');

        if prev_ok && next_ok {
            // Find the VERY FIRST unescaped closing $; inline math cannot span across another unescaped $
            let mut j = i + 1;
            let mut found_close = None;
            while j < bytes.len() {
                if bytes[j] == b'$' && bytes[j - 1] != b'\\' {
                    let prev_c = text[..j].chars().next_back().unwrap();
                    let after_c = text[j + 1..].chars().next();
                    let not_followed_by_digit = !matches!(after_c, Some(c) if c.is_ascii_digit());
                    if !prev_c.is_whitespace() && not_followed_by_digit {
                        found_close = Some(j);
                    }
                    break;
                }
                j += 1;
            }

            if let Some(close_idx) = found_close {
                let candidate = &text[i + 1..close_idx];
                if looks_like_math(candidate) {
                    if i > plain_start {
                        out.push(Inline::Text(text[plain_start..i].to_string()));
                    }
                    out.push(Inline::Math(candidate.to_string()));
                    i = close_idx + 1;
                    plain_start = i;
                    continue;
                }
            }
        }
        i += 1;
    }

    if plain_start < text.len() {
        out.push(Inline::Text(text[plain_start..].to_string()));
    }
    if out.is_empty() {
        out.push(Inline::Text(text.to_string()));
    }
    out
}

fn looks_like_math(s: &str) -> bool {
    if s.is_empty() || s.len() > 200 || s.contains('\n') {
        return false;
    }
    // Reject obvious currency strings like "100", "50.00", "1,200 - 2,400", "50 to "
    let first = s.chars().next().unwrap();
    let has_math_syntax = s.contains('\\')
        || s.contains('^')
        || s.contains('_')
        || s.contains('=')
        || s.contains('<')
        || s.contains('>')
        || s.contains('{')
        || s.contains('}')
        || s.contains('±')
        || s.contains('×')
        || s.contains('÷')
        || s.contains('≤')
        || s.contains('≥')
        || s.contains('≠');

    if has_math_syntax {
        return true;
    }
    // If starts with a digit and has no explicit math syntax, likely currency ("$100 per month $")
    if first.is_ascii_digit() {
        return false;
    }
    // Single variable or short math expression like "x", "n", "O(n)", "a + b", "f(x)"
    let has_math_op = s.contains('+') || s.contains('-') || s.contains('*') || s.contains('/') || s.contains('(');
    if has_math_op && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-*/()[]| ,.!'\"".contains(c)) {
        return true;
    }
    // Single ASCII letter variable like $x$, $k$, $N$
    s.len() == 1 && first.is_ascii_alphabetic()
}

pub fn classify_link(url: &str, base_dir: &Path) -> LinkKind {
    if let Some(anchor) = url.strip_prefix('#') {
        return LinkKind::Anchor(anchor.to_string());
    }
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        return LinkKind::External;
    }

    // file:///abs/path#L10-L20 or file:///abs/path
    if let Some(rest) = url.strip_prefix("file://") {
        let (raw_path, fragment) = match rest.split_once('#') {
            Some((p, f)) => (p, Some(f)),
            None => (rest, None),
        };
        let decoded = percent_decode_str(raw_path).decode_utf8_lossy().to_string();
        if is_markdown_ext(&decoded) {
            return LinkKind::MarkdownFile {
                path: decoded,
                anchor: fragment.map(ToString::to_string),
            };
        }
        let (line_start, line_end) = fragment.map(parse_line_fragment).unwrap_or((None, None));
        return LinkKind::File {
            path: decoded,
            line_start,
            line_end,
        };
    }

    // Local relative or absolute path
    let (raw_path, fragment) = match url.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (url, None),
    };
    let decoded = percent_decode_str(raw_path).decode_utf8_lossy().to_string();
    let candidate = if Path::new(&decoded).is_absolute() {
        PathBuf::from(&decoded)
    } else {
        base_dir.join(&decoded)
    };
    let resolved = candidate
        .canonicalize()
        .unwrap_or(candidate)
        .to_string_lossy()
        .to_string();

    if is_markdown_ext(&resolved) {
        return LinkKind::MarkdownFile {
            path: resolved,
            anchor: fragment.map(ToString::to_string),
        };
    }
    let (line_start, line_end) = fragment.map(parse_line_fragment).unwrap_or((None, None));
    LinkKind::File {
        path: resolved,
        line_start,
        line_end,
    }
}

fn is_markdown_ext(p: &str) -> bool {
    let lower = p.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".mdx")
}

fn parse_line_fragment(frag: &str) -> (Option<usize>, Option<usize>) {
    static LINE_RE: OnceLock<Regex> = OnceLock::new();
    let re = LINE_RE.get_or_init(|| Regex::new(r"(?i)^L(\d+)(?:-L?(\d+))?$").unwrap());
    if let Some(caps) = re.captures(frag.trim()) {
        let start = caps.get(1).and_then(|m| m.as_str().parse::<usize>().ok());
        let end = caps.get(2).and_then(|m| m.as_str().parse::<usize>().ok());
        return (start, end);
    }
    (None, None)
}

pub fn resolve_local_path(src: &str, base_dir: &Path) -> Option<String> {
    if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("data:") {
        return None;
    }
    let raw = src.strip_prefix("file://").unwrap_or(src);
    let decoded = percent_decode_str(raw).decode_utf8_lossy().to_string();
    let path = if Path::new(&decoded).is_absolute() {
        PathBuf::from(&decoded)
    } else {
        base_dir.join(&decoded)
    };
    Some(
        path.canonicalize()
            .unwrap_or(path)
            .to_string_lossy()
            .to_string(),
    )
}
