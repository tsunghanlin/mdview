use crate::highlight::{highlight_lines, Rgb};
use crate::mermaid_ascii::{detect_mermaid_kind, render_mermaid_ascii};
use crate::model::{
    AlertKind, Block, Document, Inline, LinkKind, TableAlignment,
};
use std::collections::HashMap;
use std::path::Path;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub strikethrough: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: None,
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            dim: false,
            strikethrough: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StyledSpan {
    pub text: String,
    pub style: Style,
    pub link_url: Option<String>,
}

impl StyledSpan {
    pub fn plain(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
            link_url: None,
        }
    }

    pub fn width(&self) -> usize {
        self.text.width()
    }
}

#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub spans: Vec<StyledSpan>,
    pub plain_text: String,
    pub anchor_id: Option<String>,
    pub carousel_idx: Option<usize>,
}

impl RenderedLine {
    pub fn new(spans: Vec<StyledSpan>) -> Self {
        let plain_text = spans.iter().map(|s| s.text.as_str()).collect();
        Self {
            spans,
            plain_text,
            anchor_id: None,
            carousel_idx: None,
        }
    }

    pub fn empty() -> Self {
        Self {
            spans: Vec::new(),
            plain_text: String::new(),
            anchor_id: None,
            carousel_idx: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderedDoc {
    pub lines: Vec<RenderedLine>,
    pub anchor_lines: HashMap<String, usize>,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub fg: Rgb,
    pub muted: Rgb,
    pub border: Rgb,
    pub h1: Rgb,
    pub h2: Rgb,
    pub h3: Rgb,
    pub accent: Rgb,
    pub link: Rgb,
    pub code_fg: Rgb,
    pub code_bg: Rgb,
    pub math_fg: Rgb,
    pub note: Rgb,
    pub tip: Rgb,
    pub important: Rgb,
    pub warning: Rgb,
    pub caution: Rgb,
    pub quote: Rgb,
}

impl Palette {
    pub fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                fg: Rgb { r: 230, g: 237, b: 243 },
                muted: Rgb { r: 139, g: 148, b: 158 },
                border: Rgb { r: 68, g: 79, b: 96 },
                h1: Rgb { r: 121, g: 192, b: 255 },
                h2: Rgb { r: 165, g: 214, b: 255 },
                h3: Rgb { r: 210, g: 168, b: 255 },
                accent: Rgb { r: 88, g: 166, b: 255 },
                link: Rgb { r: 88, g: 166, b: 255 },
                code_fg: Rgb { r: 240, g: 198, b: 116 },
                code_bg: Rgb { r: 28, g: 34, b: 44 },
                math_fg: Rgb { r: 126, g: 231, b: 135 },
                note: Rgb { r: 88, g: 166, b: 255 },
                tip: Rgb { r: 63, g: 185, b: 80 },
                important: Rgb { r: 163, g: 113, b: 247 },
                warning: Rgb { r: 210, g: 153, b: 34 },
                caution: Rgb { r: 248, g: 81, b: 73 },
                quote: Rgb { r: 148, g: 163, b: 184 },
            }
        } else {
            Self {
                dark: false,
                fg: Rgb { r: 31, g: 35, b: 40 },
                muted: Rgb { r: 95, g: 105, b: 118 },
                border: Rgb { r: 180, g: 189, b: 200 },
                h1: Rgb { r: 9, g: 105, b: 218 },
                h2: Rgb { r: 5, g: 80, b: 174 },
                h3: Rgb { r: 130, g: 80, b: 223 },
                accent: Rgb { r: 9, g: 105, b: 218 },
                link: Rgb { r: 9, g: 105, b: 218 },
                code_fg: Rgb { r: 179, g: 29, b: 40 },
                code_bg: Rgb { r: 238, g: 242, b: 246 },
                math_fg: Rgb { r: 17, g: 99, b: 41 },
                note: Rgb { r: 9, g: 105, b: 218 },
                tip: Rgb { r: 26, g: 127, b: 55 },
                important: Rgb { r: 130, g: 80, b: 223 },
                warning: Rgb { r: 154, g: 103, b: 0 },
                caution: Rgb { r: 207, g: 34, b: 46 },
                quote: Rgb { r: 87, g: 96, b: 106 },
            }
        }
    }

    fn alert_color(&self, kind: AlertKind) -> Rgb {
        match kind {
            AlertKind::Note => self.note,
            AlertKind::Tip => self.tip,
            AlertKind::Important => self.important,
            AlertKind::Warning => self.warning,
            AlertKind::Caution => self.caution,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderConfig<'a> {
    pub width: usize,
    pub dark: bool,
    /// Active slide index per carousel (used in TUI). Ignored when `expand_all_carousels` is true.
    pub carousel_slides: &'a [usize],
    /// When true (`--plain` static dump), render all slides instead of only the active one.
    pub expand_all_carousels: bool,
}

struct LineBuilder<'a> {
    pal: Palette,
    cfg: &'a RenderConfig<'a>,
    lines: Vec<RenderedLine>,
    anchor_lines: HashMap<String, usize>,
}

impl<'a> LineBuilder<'a> {
    fn new(cfg: &'a RenderConfig<'a>) -> Self {
        Self {
            pal: Palette::for_theme(cfg.dark),
            cfg,
            lines: Vec::new(),
            anchor_lines: HashMap::new(),
        }
    }

    fn push_line(&mut self, mut line: RenderedLine, prefix: &[StyledSpan], carousel_idx: Option<usize>) {
        if !prefix.is_empty() {
            let mut spans = Vec::with_capacity(prefix.len() + line.spans.len());
            spans.extend(prefix.iter().cloned());
            spans.extend(line.spans);
            let plain_text = spans.iter().map(|s| s.text.as_str()).collect();
            line.spans = spans;
            line.plain_text = plain_text;
        }
        if line.carousel_idx.is_none() {
            line.carousel_idx = carousel_idx;
        }
        if let Some(ref id) = line.anchor_id {
            self.anchor_lines.entry(id.clone()).or_insert(self.lines.len());
        }
        self.lines.push(line);
    }

    fn push_blank(&mut self, prefix: &[StyledSpan], carousel_idx: Option<usize>) {
        if let Some(last) = self.lines.last() {
            if last.plain_text.trim().is_empty() && prefix.is_empty() {
                return;
            }
        }
        self.push_line(RenderedLine::empty(), prefix, carousel_idx);
    }

    fn render_blocks(
        &mut self,
        blocks: &[Block],
        avail_width: usize,
        prefix: &[StyledSpan],
        carousel_idx: Option<usize>,
    ) {
        let w = avail_width.max(20);
        for (bi, block) in blocks.iter().enumerate() {
            if bi > 0 {
                self.push_blank(prefix, carousel_idx);
            }
            match block {
                Block::Heading { level, id, content } => {
                    let color = match level {
                        1 => self.pal.h1,
                        2 => self.pal.h2,
                        3 => self.pal.h3,
                        _ => self.pal.fg,
                    };
                    let marker = match level {
                        1 => "█ ",
                        2 => "▌ ",
                        3 => "▎ ",
                        _ => "▪ ",
                    };
                    let base_style = Style {
                        fg: Some(color),
                        bold: true,
                        ..Default::default()
                    };
                    let mut spans = vec![StyledSpan::plain(marker, base_style)];
                    flatten_inlines(content, base_style, &self.pal, &mut spans);
                    let wrapped = wrap_spans(&spans, w);
                    for (idx, line_spans) in wrapped.into_iter().enumerate() {
                        let mut rl = RenderedLine::new(line_spans);
                        if idx == 0 {
                            rl.anchor_id = Some(id.clone());
                        }
                        self.push_line(rl, prefix, carousel_idx);
                    }
                    if *level <= 2 {
                        let rule_ch = if *level == 1 { "═" } else { "─" };
                        let rule_w = w.min(72);
                        self.push_line(
                            RenderedLine::new(vec![StyledSpan::plain(
                                rule_ch.repeat(rule_w),
                                Style {
                                    fg: Some(self.pal.border),
                                    ..Default::default()
                                },
                            )]),
                            prefix,
                            carousel_idx,
                        );
                    }
                }
                Block::Paragraph { content } => {
                    let mut spans = Vec::new();
                    let base = Style {
                        fg: Some(self.pal.fg),
                        ..Default::default()
                    };
                    flatten_inlines(content, base, &self.pal, &mut spans);
                    for line_spans in wrap_spans(&spans, w) {
                        self.push_line(RenderedLine::new(line_spans), prefix, carousel_idx);
                    }
                }
                Block::CodeBlock { lang, code } => {
                    self.render_code_box(lang, code, w, prefix, carousel_idx);
                }
                Block::Mermaid { code, index } => {
                    self.render_mermaid_box(code, *index, w, prefix, carousel_idx);
                }
                Block::MathBlock { tex } => {
                    let pretty = pretty_math(tex);
                    let inner_w = w.saturating_sub(4).max(16);
                    let top = format!("╭─ ∑ Math {}", "─".repeat(inner_w.saturating_sub(8)));
                    self.push_line(
                        RenderedLine::new(vec![StyledSpan::plain(
                            top,
                            Style {
                                fg: Some(self.pal.math_fg),
                                dim: true,
                                ..Default::default()
                            },
                        )]),
                        prefix,
                        carousel_idx,
                    );
                    for l in pretty.lines() {
                        self.push_line(
                            RenderedLine::new(vec![
                                StyledSpan::plain(
                                    "│ ",
                                    Style {
                                        fg: Some(self.pal.math_fg),
                                        dim: true,
                                        ..Default::default()
                                    },
                                ),
                                StyledSpan::plain(
                                    l,
                                    Style {
                                        fg: Some(self.pal.math_fg),
                                        bold: true,
                                        ..Default::default()
                                    },
                                ),
                            ]),
                            prefix,
                            carousel_idx,
                        );
                    }
                    self.push_line(
                        RenderedLine::new(vec![StyledSpan::plain(
                            format!("╰{}", "─".repeat(inner_w)),
                            Style {
                                fg: Some(self.pal.math_fg),
                                dim: true,
                                ..Default::default()
                            },
                        )]),
                        prefix,
                        carousel_idx,
                    );
                }
                Block::Alert { kind, blocks } => {
                    let col = self.pal.alert_color(*kind);
                    let bar = StyledSpan::plain(
                        "┃ ",
                        Style {
                            fg: Some(col),
                            bold: true,
                            ..Default::default()
                        },
                    );
                    self.push_line(
                        RenderedLine::new(vec![
                            bar.clone(),
                            StyledSpan::plain(
                                format!("{} {}", kind.icon(), kind.label()),
                                Style {
                                    fg: Some(col),
                                    bold: true,
                                    ..Default::default()
                                },
                            ),
                        ]),
                        prefix,
                        carousel_idx,
                    );
                    let mut child_prefix = prefix.to_vec();
                    child_prefix.push(bar);
                    self.render_blocks(blocks, w.saturating_sub(2), &child_prefix, carousel_idx);
                }
                Block::BlockQuote { blocks } => {
                    let bar = StyledSpan::plain(
                        "│ ",
                        Style {
                            fg: Some(self.pal.quote),
                            ..Default::default()
                        },
                    );
                    let mut child_prefix = prefix.to_vec();
                    child_prefix.push(bar);
                    self.render_blocks(blocks, w.saturating_sub(2), &child_prefix, carousel_idx);
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    for (idx, item) in items.iter().enumerate() {
                        let bullet = if let Some(checked) = item.checked {
                            if checked {
                                "☑ ".to_string()
                            } else {
                                "☐ ".to_string()
                            }
                        } else if *ordered {
                            format!("{}. ", start + idx as u64)
                        } else {
                            "• ".to_string()
                        };
                        let bullet_w = bullet.width();
                        let bullet_col = match item.checked {
                            Some(true) => self.pal.tip,
                            Some(false) => self.pal.muted,
                            None => self.pal.accent,
                        };
                        let indent = " ".repeat(bullet_w);

                        // Render item's blocks into temporary sub-builder so first line gets bullet and subsequent lines get indent
                        let mut sub = LineBuilder::new(self.cfg);
                        sub.render_blocks(&item.blocks, w.saturating_sub(bullet_w), &[], carousel_idx);
                        for (li, mut sub_line) in sub.lines.into_iter().enumerate() {
                            let lead = if li == 0 {
                                StyledSpan::plain(
                                    bullet.clone(),
                                    Style {
                                        fg: Some(bullet_col),
                                        bold: true,
                                        ..Default::default()
                                    },
                                )
                            } else {
                                StyledSpan::plain(indent.clone(), Style::default())
                            };
                            let mut spans = vec![lead];
                            spans.extend(sub_line.spans);
                            sub_line.plain_text = spans.iter().map(|s| s.text.as_str()).collect();
                            sub_line.spans = spans;
                            self.push_line(sub_line, prefix, carousel_idx);
                        }
                    }
                }
                Block::Table {
                    alignments,
                    headers,
                    rows,
                } => {
                    self.render_table(alignments, headers, rows, w, prefix, carousel_idx);
                }
                Block::Carousel { index, slides } => {
                    self.render_carousel(*index, slides, w, prefix);
                }
                Block::Details {
                    summary,
                    blocks,
                    ..
                } => {
                    let bar = StyledSpan::plain(
                        "┆ ",
                        Style {
                            fg: Some(self.pal.muted),
                            ..Default::default()
                        },
                    );
                    self.push_line(
                        RenderedLine::new(vec![
                            StyledSpan::plain(
                                "▾ ",
                                Style {
                                    fg: Some(self.pal.accent),
                                    bold: true,
                                    ..Default::default()
                                },
                            ),
                            StyledSpan::plain(
                                summary.clone(),
                                Style {
                                    fg: Some(self.pal.fg),
                                    bold: true,
                                    ..Default::default()
                                },
                            ),
                        ]),
                        prefix,
                        carousel_idx,
                    );
                    let mut child_prefix = prefix.to_vec();
                    child_prefix.push(bar);
                    self.render_blocks(blocks, w.saturating_sub(2), &child_prefix, carousel_idx);
                }
                Block::HtmlBlock { html } => {
                    let stripped = strip_html_for_tty(html);
                    let trimmed = stripped.trim();
                    if !trimmed.is_empty() {
                        for l in trimmed.lines() {
                            self.push_line(
                                RenderedLine::new(vec![StyledSpan::plain(
                                    l,
                                    Style {
                                        fg: Some(self.pal.muted),
                                        ..Default::default()
                                    },
                                )]),
                                prefix,
                                carousel_idx,
                            );
                        }
                    }
                }
                Block::ThematicBreak => {
                    self.push_line(
                        RenderedLine::new(vec![StyledSpan::plain(
                            "─".repeat(w.min(78)),
                            Style {
                                fg: Some(self.pal.border),
                                ..Default::default()
                            },
                        )]),
                        prefix,
                        carousel_idx,
                    );
                }
                Block::FootnoteDef { label, blocks } => {
                    let tag = format!("[^{}] ", label);
                    let tag_w = tag.width();
                    let mut sub = LineBuilder::new(self.cfg);
                    sub.render_blocks(blocks, w.saturating_sub(tag_w), &[], carousel_idx);
                    for (li, mut sl) in sub.lines.into_iter().enumerate() {
                        let lead = if li == 0 {
                            StyledSpan::plain(
                                tag.clone(),
                                Style {
                                    fg: Some(self.pal.accent),
                                    bold: true,
                                    ..Default::default()
                                },
                            )
                        } else {
                            StyledSpan::plain(" ".repeat(tag_w), Style::default())
                        };
                        let mut spans = vec![lead];
                        spans.extend(sl.spans);
                        sl.plain_text = spans.iter().map(|s| s.text.as_str()).collect();
                        sl.spans = spans;
                        self.push_line(sl, prefix, carousel_idx);
                    }
                }
            }
        }
    }

    fn render_code_box(
        &mut self,
        lang: &str,
        code: &str,
        w: usize,
        prefix: &[StyledSpan],
        carousel_idx: Option<usize>,
    ) {
        let label = if lang.is_empty() { "code" } else { lang };
        let border_style = Style {
            fg: Some(self.pal.border),
            ..Default::default()
        };
        let box_w = w.saturating_sub(2).max(20);
        let hdr_text = format!(" {} ", label);
        let fill = box_w.saturating_sub(hdr_text.width() + 2);
        self.push_line(
            RenderedLine::new(vec![
                StyledSpan::plain("╭─", border_style),
                StyledSpan::plain(
                    hdr_text,
                    Style {
                        fg: Some(self.pal.accent),
                        bold: true,
                        ..Default::default()
                    },
                ),
                StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
            ]),
            prefix,
            carousel_idx,
        );

        let hl_lines = highlight_lines(lang, code, self.pal.dark);
        let inner_max = box_w.saturating_sub(2);
        for row in hl_lines {
            // Convert syntax tokens to StyledSpans & hard-wrap long code lines cleanly
            let raw_spans: Vec<StyledSpan> = row
                .into_iter()
                .map(|(rgb, text)| {
                    StyledSpan::plain(
                        text.replace('\t', "    "),
                        Style {
                            fg: Some(rgb),
                            ..Default::default()
                        },
                    )
                })
                .collect();
            let wrapped = wrap_code_spans(&raw_spans, inner_max);
            for line_spans in wrapped {
                let mut spans = vec![StyledSpan::plain("│ ", border_style)];
                spans.extend(line_spans);
                self.push_line(RenderedLine::new(spans), prefix, carousel_idx);
            }
        }

        self.push_line(
            RenderedLine::new(vec![StyledSpan::plain(
                format!("╰{}╯", "─".repeat(box_w)),
                border_style,
            )]),
            prefix,
            carousel_idx,
        );
    }

    fn render_mermaid_box(
        &mut self,
        code: &str,
        index: usize,
        w: usize,
        prefix: &[StyledSpan],
        carousel_idx: Option<usize>,
    ) {
        let box_w = w.saturating_sub(2).max(24);
        let border_style = Style {
            fg: Some(self.pal.important),
            ..Default::default()
        };
        let inner_w = box_w.saturating_sub(2);

        if let Some(ascii) = render_mermaid_ascii(code, inner_w) {
            let hdr = format!(" ◆ {} #{} ", ascii.kind_label, index + 1);
            let fill = box_w.saturating_sub(hdr.width() + 1);
            self.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("╭─", border_style),
                    StyledSpan::plain(
                        hdr,
                        Style {
                            fg: Some(self.pal.important),
                            bold: true,
                            ..Default::default()
                        },
                    ),
                    StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
                ]),
                prefix,
                carousel_idx,
            );

            for line in ascii.lines {
                self.push_line(
                    RenderedLine::new(vec![
                        StyledSpan::plain("│ ", border_style),
                        StyledSpan::plain(
                            line,
                            Style {
                                fg: Some(self.pal.fg),
                                ..Default::default()
                            },
                        ),
                    ]),
                    prefix,
                    carousel_idx,
                );
            }
            self.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("│ ", border_style),
                    StyledSpan::plain(
                        "[Tip: press g in TUI or run mdview --gui for full SVG diagram]",
                        Style {
                            fg: Some(self.pal.muted),
                            italic: true,
                            ..Default::default()
                        },
                    ),
                ]),
                prefix,
                carousel_idx,
            );
            self.push_line(
                RenderedLine::new(vec![StyledSpan::plain(
                    format!("╰{}╯", "─".repeat(box_w)),
                    border_style,
                )]),
                prefix,
                carousel_idx,
            );
        } else {
            let kind = detect_mermaid_kind(code);
            let hdr = format!(" ◆ Mermaid ({}) #{} [GUI for SVG] ", kind, index + 1);
            let fill = box_w.saturating_sub(hdr.width() + 1);
            self.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("╭─", border_style),
                    StyledSpan::plain(
                        hdr,
                        Style {
                            fg: Some(self.pal.important),
                            bold: true,
                            ..Default::default()
                        },
                    ),
                    StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
                ]),
                prefix,
                carousel_idx,
            );
            for line in code.lines() {
                self.push_line(
                    RenderedLine::new(vec![
                        StyledSpan::plain("│ ", border_style),
                        StyledSpan::plain(
                            line,
                            Style {
                                fg: Some(self.pal.muted),
                                ..Default::default()
                            },
                        ),
                    ]),
                    prefix,
                    carousel_idx,
                );
            }
            self.push_line(
                RenderedLine::new(vec![StyledSpan::plain(
                    format!("╰{}╯", "─".repeat(box_w)),
                    border_style,
                )]),
                prefix,
                carousel_idx,
            );
        }
    }

    fn render_carousel(
        &mut self,
        index: usize,
        slides: &[crate::model::CarouselSlide],
        w: usize,
        prefix: &[StyledSpan],
    ) {
        if slides.is_empty() {
            return;
        }
        let border_style = Style {
            fg: Some(self.pal.accent),
            ..Default::default()
        };
        let box_w = w.saturating_sub(2).max(24);
        let inner_w = box_w.saturating_sub(2);
        let mut child_prefix = prefix.to_vec();
        child_prefix.push(StyledSpan::plain("│ ", border_style));

        if self.cfg.expand_all_carousels {
            let hdr = format!(" ▣ CAROUSEL #{} ({} slides) ", index + 1, slides.len());
            let fill = box_w.saturating_sub(hdr.width() + 1);
            self.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("╭─", border_style),
                    StyledSpan::plain(
                        hdr,
                        Style {
                            fg: Some(self.pal.accent),
                            bold: true,
                            ..Default::default()
                        },
                    ),
                    StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
                ]),
                prefix,
                Some(index),
            );
            for (si, slide) in slides.iter().enumerate() {
                if si > 0 {
                    self.push_line(
                        RenderedLine::new(vec![StyledSpan::plain(
                            format!("├{}┤", "─".repeat(box_w)),
                            border_style,
                        )]),
                        prefix,
                        Some(index),
                    );
                }
                self.push_line(
                    RenderedLine::new(vec![StyledSpan::plain(
                        format!("Slide {} / {}", si + 1, slides.len()),
                        Style {
                            fg: Some(self.pal.muted),
                            bold: true,
                            ..Default::default()
                        },
                    )]),
                    &child_prefix,
                    Some(index),
                );
                self.render_blocks(&slide.blocks, inner_w, &child_prefix, Some(index));
            }
            self.push_line(
                RenderedLine::new(vec![StyledSpan::plain(
                    format!("╰{}╯", "─".repeat(box_w)),
                    border_style,
                )]),
                prefix,
                Some(index),
            );
        } else {
            let cur = self
                .cfg
                .carousel_slides
                .get(index)
                .copied()
                .unwrap_or(0)
                % slides.len();
            let dots: String = (0..slides.len())
                .map(|i| if i == cur { '●' } else { '○' })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            let hdr = format!(
                " ▣ CAROUSEL #{}  [ {}/{} ]  {}  ([ / ] switch) ",
                index + 1,
                cur + 1,
                slides.len(),
                dots
            );
            let fill = box_w.saturating_sub(hdr.width() + 1);
            self.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("╭─", border_style),
                    StyledSpan::plain(
                        hdr,
                        Style {
                            fg: Some(self.pal.accent),
                            bold: true,
                            ..Default::default()
                        },
                    ),
                    StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
                ]),
                prefix,
                Some(index),
            );
            self.render_blocks(&slides[cur].blocks, inner_w, &child_prefix, Some(index));
            self.push_line(
                RenderedLine::new(vec![StyledSpan::plain(
                    format!("╰{}╯", "─".repeat(box_w)),
                    border_style,
                )]),
                prefix,
                Some(index),
            );
        }
    }

    fn render_table(
        &mut self,
        alignments: &[TableAlignment],
        headers: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
        avail_width: usize,
        prefix: &[StyledSpan],
        carousel_idx: Option<usize>,
    ) {
        let num_cols = headers
            .len()
            .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if num_cols == 0 {
            return;
        }

        let header_style = Style {
            fg: Some(self.pal.h2),
            bold: true,
            ..Default::default()
        };
        let cell_style = Style {
            fg: Some(self.pal.fg),
            ..Default::default()
        };
        let border_style = Style {
            fg: Some(self.pal.border),
            ..Default::default()
        };

        // Flatten all cells first to measure exact Unicode display widths
        let flat_headers: Vec<Vec<StyledSpan>> = (0..num_cols)
            .map(|c| {
                let mut out = Vec::new();
                if let Some(cell) = headers.get(c) {
                    flatten_inlines(cell, header_style, &self.pal, &mut out);
                }
                out
            })
            .collect();

        let flat_rows: Vec<Vec<Vec<StyledSpan>>> = rows
            .iter()
            .map(|r| {
                (0..num_cols)
                    .map(|c| {
                        let mut out = Vec::new();
                        if let Some(cell) = r.get(c) {
                            flatten_inlines(cell, cell_style, &self.pal, &mut out);
                        }
                        out
                    })
                    .collect()
            })
            .collect();

        let mut col_widths = vec![3usize; num_cols];
        for (c, cell) in flat_headers.iter().enumerate() {
            let w: usize = cell.iter().map(StyledSpan::width).sum();
            col_widths[c] = col_widths[c].max(w);
        }
        for row in &flat_rows {
            for (c, cell) in row.iter().enumerate() {
                let w: usize = cell.iter().map(StyledSpan::width).sum();
                col_widths[c] = col_widths[c].max(w);
            }
        }

        // Fit within avail_width: total = sum(col_widths) + 3*num_cols + 1
        let overhead = 3 * num_cols + 1;
        let max_content = avail_width.saturating_sub(overhead).max(num_cols * 4);
        let min_col = if max_content / num_cols >= 8 { 8 } else { 4 };
        while col_widths.iter().sum::<usize>() > max_content {
            if let Some((idx, &max_w)) = col_widths
                .iter()
                .enumerate()
                .max_by_key(|&(_, &val)| val)
            {
                if max_w <= min_col {
                    break;
                }
                col_widths[idx] -= 1;
            } else {
                break;
            }
        }

        // Helper for horizontal border lines
        let make_border = |left: &str, mid: &str, right: &str, fill: &str| -> RenderedLine {
            let mut s = String::new();
            s.push_str(left);
            for (ci, &cw) in col_widths.iter().enumerate() {
                if ci > 0 {
                    s.push_str(mid);
                }
                s.push_str(&fill.repeat(cw + 2));
            }
            s.push_str(right);
            RenderedLine::new(vec![StyledSpan::plain(s, border_style)])
        };

        self.push_line(make_border("┌", "┬", "┐", "─"), prefix, carousel_idx);
        self.push_table_row(&flat_headers, &col_widths, alignments, border_style, prefix, carousel_idx);
        self.push_line(make_border("╞", "╪", "╡", "═"), prefix, carousel_idx);

        for (ri, row) in flat_rows.iter().enumerate() {
            if ri > 0 {
                self.push_line(make_border("├", "┼", "┤", "─"), prefix, carousel_idx);
            }
            self.push_table_row(row, &col_widths, alignments, border_style, prefix, carousel_idx);
        }
        self.push_line(make_border("└", "┴", "┘", "─"), prefix, carousel_idx);
    }

    fn push_table_row(
        &mut self,
        cells: &[Vec<StyledSpan>],
        col_widths: &[usize],
        alignments: &[TableAlignment],
        border_style: Style,
        prefix: &[StyledSpan],
        carousel_idx: Option<usize>,
    ) {
        let wrapped_cols: Vec<Vec<Vec<StyledSpan>>> = cells
            .iter()
            .enumerate()
            .map(|(c, spans)| {
                let w = col_widths[c].max(2);
                let lines = wrap_spans(spans, w);
                if lines.is_empty() {
                    vec![Vec::new()]
                } else {
                    lines
                }
            })
            .collect();

        let max_h = wrapped_cols.iter().map(Vec::len).max().unwrap_or(1);
        for line_i in 0..max_h {
            let mut row_spans = vec![StyledSpan::plain("│", border_style)];
            for (c, col_lines) in wrapped_cols.iter().enumerate() {
                let cw = col_widths[c];
                let cell_line = col_lines.get(line_i).cloned().unwrap_or_default();
                let used_w: usize = cell_line.iter().map(StyledSpan::width).sum();
                let pad = cw.saturating_sub(used_w);
                let align = alignments.get(c).copied().unwrap_or(TableAlignment::None);
                let (lpad, rpad) = match align {
                    TableAlignment::Right => (pad, 0),
                    TableAlignment::Center => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                row_spans.push(StyledSpan::plain(format!(" {}", " ".repeat(lpad)), Style::default()));
                row_spans.extend(cell_line);
                row_spans.push(StyledSpan::plain(format!("{} ", " ".repeat(rpad)), Style::default()));
                row_spans.push(StyledSpan::plain("│", border_style));
            }
            self.push_line(RenderedLine::new(row_spans), prefix, carousel_idx);
        }
    }
}

pub fn render_document_lines(doc: &Document, cfg: &RenderConfig<'_>) -> RenderedDoc {
    let mut builder = LineBuilder::new(cfg);
    let w = cfg.width.max(30);

    if !doc.frontmatter.is_empty() {
        let border_style = Style {
            fg: Some(builder.pal.border),
            ..Default::default()
        };
        let box_w = w.saturating_sub(2).min(76).max(24);
        let hdr = " METADATA ";
        let fill = box_w.saturating_sub(hdr.width() + 1);
        builder.push_line(
            RenderedLine::new(vec![
                StyledSpan::plain("╭─", border_style),
                StyledSpan::plain(
                    hdr,
                    Style {
                        fg: Some(builder.pal.muted),
                        bold: true,
                        ..Default::default()
                    },
                ),
                StyledSpan::plain(format!("{}╮", "─".repeat(fill)), border_style),
            ]),
            &[],
            None,
        );
        for (k, v) in &doc.frontmatter {
            builder.push_line(
                RenderedLine::new(vec![
                    StyledSpan::plain("│ ", border_style),
                    StyledSpan::plain(
                        format!("{}: ", k),
                        Style {
                            fg: Some(builder.pal.accent),
                            bold: true,
                            ..Default::default()
                        },
                    ),
                    StyledSpan::plain(
                        v.clone(),
                        Style {
                            fg: Some(builder.pal.fg),
                            ..Default::default()
                        },
                    ),
                ]),
                &[],
                None,
            );
        }
        builder.push_line(
            RenderedLine::new(vec![StyledSpan::plain(
                format!("╰{}╯", "─".repeat(box_w)),
                border_style,
            )]),
            &[],
            None,
        );
        builder.push_blank(&[], None);
    }

    builder.render_blocks(&doc.blocks, w, &[], None);

    RenderedDoc {
        lines: builder.lines,
        anchor_lines: builder.anchor_lines,
    }
}

pub fn rendered_doc_to_ansi(doc: &RenderedDoc, use_color: bool) -> String {
    let mut out = String::with_capacity(doc.lines.len() * 64);
    for line in &doc.lines {
        if !use_color {
            out.push_str(&line.plain_text);
            out.push('\n');
            continue;
        }
        for span in &line.spans {
            if let Some(ref url) = span.link_url {
                out.push_str(&format!("\x1b]8;;{}\x1b\\", url));
            }
            let has_style = span.style.fg.is_some()
                || span.style.bg.is_some()
                || span.style.bold
                || span.style.italic
                || span.style.underline
                || span.style.dim
                || span.style.strikethrough;
            if has_style {
                out.push_str("\x1b[");
                let mut first = true;
                let mut push_code = |code: &str| {
                    if !first {
                        out.push(';');
                    }
                    out.push_str(code);
                    first = false;
                };
                if span.style.bold {
                    push_code("1");
                }
                if span.style.dim {
                    push_code("2");
                }
                if span.style.italic {
                    push_code("3");
                }
                if span.style.underline {
                    push_code("4");
                }
                if span.style.strikethrough {
                    push_code("9");
                }
                if let Some(fg) = span.style.fg {
                    let s = format!("38;2;{};{};{}", fg.r, fg.g, fg.b);
                    push_code(&s);
                }
                if let Some(bg) = span.style.bg {
                    let s = format!("48;2;{};{};{}", bg.r, bg.g, bg.b);
                    push_code(&s);
                }
                out.push('m');
            }
            out.push_str(&span.text);
            if has_style {
                out.push_str("\x1b[0m");
            }
            if span.link_url.is_some() {
                out.push_str("\x1b]8;;\x1b\\");
            }
        }
        out.push('\n');
    }
    out
}

fn flatten_inlines(inlines: &[Inline], base: Style, pal: &Palette, out: &mut Vec<StyledSpan>) {
    for inline in inlines {
        match inline {
            Inline::Text(s) => out.push(StyledSpan::plain(s.clone(), base)),
            Inline::Code(s) => out.push(StyledSpan::plain(
                format!("`{}`", s),
                Style {
                    fg: Some(pal.code_fg),
                    bg: Some(pal.code_bg),
                    ..base
                },
            )),
            Inline::Math(tex) => out.push(StyledSpan::plain(
                pretty_math(tex),
                Style {
                    fg: Some(pal.math_fg),
                    italic: true,
                    ..base
                },
            )),
            Inline::Strong(c) => {
                let mut st = base;
                st.bold = true;
                flatten_inlines(c, st, pal, out);
            }
            Inline::Emphasis(c) => {
                let mut st = base;
                st.italic = true;
                flatten_inlines(c, st, pal, out);
            }
            Inline::Strikethrough(c) => {
                let mut st = base;
                st.strikethrough = true;
                st.dim = true;
                flatten_inlines(c, st, pal, out);
            }
            Inline::Superscript(c) => {
                out.push(StyledSpan::plain("^", Style { fg: Some(pal.muted), ..base }));
                flatten_inlines(c, base, pal, out);
            }
            Inline::Subscript(c) => {
                out.push(StyledSpan::plain("_", Style { fg: Some(pal.muted), ..base }));
                flatten_inlines(c, base, pal, out);
            }
            Inline::Kbd(s) => out.push(StyledSpan::plain(
                format!("[{}]", s),
                Style {
                    fg: Some(pal.fg),
                    bg: Some(pal.code_bg),
                    bold: true,
                    ..Default::default()
                },
            )),
            Inline::Link {
                url,
                content,
                kind,
                ..
            } => {
                let link_style = Style {
                    fg: Some(pal.link),
                    underline: true,
                    ..base
                };
                let osc_url = match kind {
                    LinkKind::File { path, .. } | LinkKind::MarkdownFile { path, .. } => {
                        if url.starts_with("file://") {
                            Some(url.clone())
                        } else {
                            Some(format!("file://{}", path))
                        }
                    }
                    LinkKind::External => Some(url.clone()),
                    _ => None,
                };
                let start_idx = out.len();
                flatten_inlines(content, link_style, pal, out);
                for sp in &mut out[start_idx..] {
                    sp.link_url = osc_url.clone();
                }
                if let LinkKind::File {
                    line_start: Some(ls),
                    line_end,
                    ..
                } = kind
                {
                    let label_txt = crate::model::inlines_to_plain_text(content);
                    let already_has_line = label_txt.contains(&format!(":{}", ls))
                        || label_txt.contains(&format!("L{}", ls));
                    if !already_has_line {
                        let badge = match line_end {
                            Some(le) => format!(":L{}-{}", ls, le),
                            None => format!(":L{}", ls),
                        };
                        out.push(StyledSpan::plain(
                            badge,
                            Style {
                                fg: Some(pal.muted),
                                ..Default::default()
                            },
                        ));
                    }
                }
            }
            Inline::Image {
                src,
                resolved_path,
                alt,
                ..
            } => {
                let target = resolved_path.as_deref().unwrap_or(src.as_str());
                let exists_tag = match resolved_path {
                    Some(p) if Path::new(p).exists() => "✓",
                    Some(_) => "✗ missing",
                    None => "web",
                };
                let file_name = Path::new(target)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| target.to_string());
                let mut badge = StyledSpan::plain(
                    format!("🖼 [IMG: {} ({})]", file_name, exists_tag),
                    Style {
                        fg: Some(pal.tip),
                        bold: true,
                        ..Default::default()
                    },
                );
                if let Some(p) = resolved_path {
                    badge.link_url = Some(format!("file://{}", p));
                }
                out.push(badge);
                if !alt.is_empty() {
                    out.push(StyledSpan::plain(
                        format!(" {}", alt),
                        Style {
                            fg: Some(pal.muted),
                            italic: true,
                            ..Default::default()
                        },
                    ));
                }
            }
            Inline::FootnoteRef(l) => out.push(StyledSpan::plain(
                format!("[^{}]", l),
                Style {
                    fg: Some(pal.accent),
                    ..Default::default()
                },
            )),
            Inline::SoftBreak => out.push(StyledSpan::plain(" ", base)),
            Inline::HardBreak => out.push(StyledSpan::plain("\n", base)),
            Inline::RawHtml(h) => {
                let cleaned = strip_html_for_tty(h);
                if !cleaned.is_empty() {
                    out.push(StyledSpan::plain(cleaned, base));
                }
            }
        }
    }
}

/// CJK-aware, Unicode-width-exact styled span wrapper.
fn wrap_spans(spans: &[StyledSpan], max_width: usize) -> Vec<Vec<StyledSpan>> {
    let max_w = max_width.max(4);
    // Flatten into atomic tokens: spaces, CJK single chars (breakable anywhere), ASCII words, and hard newlines
    #[derive(Clone)]
    struct Token {
        text: String,
        width: usize,
        style: Style,
        link_url: Option<String>,
        is_space: bool,
        is_newline: bool,
    }

    let mut tokens: Vec<Token> = Vec::new();
    for sp in spans {
        let mut buf = String::new();
        let mut buf_w = 0usize;
        let flush_word = |buf: &mut String, buf_w: &mut usize, tokens: &mut Vec<Token>| {
            if !buf.is_empty() {
                tokens.push(Token {
                    text: std::mem::take(buf),
                    width: *buf_w,
                    style: sp.style,
                    link_url: sp.link_url.clone(),
                    is_space: false,
                    is_newline: false,
                });
                *buf_w = 0;
            }
        };

        for ch in sp.text.chars() {
            if ch == '\n' {
                flush_word(&mut buf, &mut buf_w, &mut tokens);
                tokens.push(Token {
                    text: String::new(),
                    width: 0,
                    style: sp.style,
                    link_url: sp.link_url.clone(),
                    is_space: false,
                    is_newline: true,
                });
            } else if ch == ' ' || ch == '\t' {
                flush_word(&mut buf, &mut buf_w, &mut tokens);
                tokens.push(Token {
                    text: " ".to_string(),
                    width: 1,
                    style: sp.style,
                    link_url: sp.link_url.clone(),
                    is_space: true,
                    is_newline: false,
                });
            } else {
                let cw = ch.width().unwrap_or(0);
                // CJK / fullwidth chars (width == 2) can wrap individually
                if cw >= 2 {
                    flush_word(&mut buf, &mut buf_w, &mut tokens);
                    tokens.push(Token {
                        text: ch.to_string(),
                        width: cw,
                        style: sp.style,
                        link_url: sp.link_url.clone(),
                        is_space: false,
                        is_newline: false,
                    });
                } else {
                    buf.push(ch);
                    buf_w += cw;
                }
            }
        }
        flush_word(&mut buf, &mut buf_w, &mut tokens);
    }

    let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
    let mut cur_line: Vec<StyledSpan> = Vec::new();
    let mut cur_w = 0usize;

    let push_span = |line: &mut Vec<StyledSpan>, text: &str, style: Style, link_url: &Option<String>| {
        if let Some(last) = line.last_mut() {
            if styles_eq(last.style, style) && last.link_url == *link_url {
                last.text.push_str(text);
                return;
            }
        }
        line.push(StyledSpan {
            text: text.to_string(),
            style,
            link_url: link_url.clone(),
        });
    };

    for tok in tokens {
        if tok.is_newline {
            lines.push(std::mem::take(&mut cur_line));
            cur_w = 0;
            continue;
        }
        if tok.is_space && cur_w == 0 {
            continue;
        }
        if cur_w + tok.width <= max_w {
            push_span(&mut cur_line, &tok.text, tok.style, &tok.link_url);
            cur_w += tok.width;
        } else if tok.width > max_w {
            // Break overlong ASCII/URL token by display width
            if cur_w > 0 {
                lines.push(std::mem::take(&mut cur_line));
                cur_w = 0;
            }
            let mut chunk = String::new();
            let mut chunk_w = 0usize;
            for ch in tok.text.chars() {
                let cw = ch.width().unwrap_or(0);
                if chunk_w + cw > max_w && chunk_w > 0 {
                    push_span(&mut cur_line, &chunk, tok.style, &tok.link_url);
                    lines.push(std::mem::take(&mut cur_line));
                    chunk.clear();
                    chunk_w = 0;
                }
                chunk.push(ch);
                chunk_w += cw;
            }
            if !chunk.is_empty() {
                push_span(&mut cur_line, &chunk, tok.style, &tok.link_url);
                cur_w = chunk_w;
            }
        } else {
            lines.push(std::mem::take(&mut cur_line));
            cur_w = 0;
            if !tok.is_space {
                push_span(&mut cur_line, &tok.text, tok.style, &tok.link_url);
                cur_w = tok.width;
            }
        }
    }

    if !cur_line.is_empty() || lines.is_empty() {
        lines.push(cur_line);
    }
    lines
}

/// Hard character-level wrapper for code lines so indentation is strictly preserved.
fn wrap_code_spans(spans: &[StyledSpan], max_width: usize) -> Vec<Vec<StyledSpan>> {
    let max_w = max_width.max(8);
    let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
    let mut cur: Vec<StyledSpan> = Vec::new();
    let mut cur_w = 0usize;

    for sp in spans {
        let mut piece = String::new();
        for ch in sp.text.chars() {
            let cw = ch.width().unwrap_or(0);
            if cur_w + cw > max_w && cur_w > 0 {
                if !piece.is_empty() {
                    cur.push(StyledSpan::plain(std::mem::take(&mut piece), sp.style));
                }
                lines.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            piece.push(ch);
            cur_w += cw;
        }
        if !piece.is_empty() {
            cur.push(StyledSpan::plain(piece, sp.style));
        }
    }
    lines.push(cur);
    lines
}

fn styles_eq(a: Style, b: Style) -> bool {
    let rgb_eq = |x: Option<Rgb>, y: Option<Rgb>| match (x, y) {
        (Some(p), Some(q)) => p.r == q.r && p.g == q.g && p.b == q.b,
        (None, None) => true,
        _ => false,
    };
    rgb_eq(a.fg, b.fg)
        && rgb_eq(a.bg, b.bg)
        && a.bold == b.bold
        && a.italic == b.italic
        && a.underline == b.underline
        && a.dim == b.dim
        && a.strikethrough == b.strikethrough
}

fn strip_html_for_tty(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

pub fn pretty_math(tex: &str) -> String {
    let mut s = tex.to_string();
    let replacements = [
        ("\\leftrightarrow", "↔"),
        ("\\Leftrightarrow", "⇔"),
        ("\\rightarrow", "→"),
        ("\\leftarrow", "←"),
        ("\\Rightarrow", "⇒"),
        ("\\Leftarrow", "⇐"),
        ("\\approx", "≈"),
        ("\\equiv", "≡"),
        ("\\alpha", "α"),
        ("\\beta", "β"),
        ("\\gamma", "γ"),
        ("\\delta", "δ"),
        ("\\epsilon", "ε"),
        ("\\theta", "θ"),
        ("\\lambda", "λ"),
        ("\\sigma", "σ"),
        ("\\omega", "ω"),
        ("\\Delta", "Δ"),
        ("\\Sigma", "Σ"),
        ("\\Omega", "Ω"),
        ("\\Gamma", "Γ"),
        ("\\Theta", "Θ"),
        ("\\Lambda", "Λ"),
        ("\\infty", "∞"),
        ("\\times", "×"),
        ("\\cdot", "·"),
        ("\\sqrt", "√"),
        ("\\forall", "∀"),
        ("\\exists", "∃"),
        ("\\partial", "∂"),
        ("\\nabla", "∇"),
        ("\\notin", "∉"),
        ("\\subset", "⊂"),
        ("\\subseteq", "⊆"),
        ("\\cup", "∪"),
        ("\\cap", "∩"),
        ("\\leq", "≤"),
        ("\\geq", "≥"),
        ("\\neq", "≠"),
        ("\\sum", "∑"),
        ("\\prod", "∏"),
        ("\\int", "∫"),
        ("\\div", "÷"),
        ("\\pm", "±"),
        ("\\mp", "∓"),
        ("\\le", "≤"),
        ("\\ge", "≥"),
        ("\\ne", "≠"),
        ("\\pi", "π"),
        ("\\mu", "μ"),
        ("\\to", "→"),
        ("\\in", "∈"),
        ("\\log", "log"),
        ("\\ln", "ln"),
        ("\\sin", "sin"),
        ("\\cos", "cos"),
        ("\\tan", "tan"),
        ("\\min", "min"),
        ("\\max", "max"),
        ("\\quad", "  "),
        ("\\,", " "),
        ("\\;", " "),
    ];
    for (pat, rep) in replacements {
        s = s.replace(pat, rep);
    }
    s = s.replace("^2", "²").replace("^3", "³").replace("^n", "ⁿ");
    s
}
