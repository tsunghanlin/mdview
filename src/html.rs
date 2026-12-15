use crate::highlight::{highlight_html, push_html_escaped};
use crate::model::{
    AlertKind, Block, Document, Inline, LinkKind, TableAlignment,
};
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlTheme {
    Dark,
    Light,
    Sepia,
}

impl HtmlTheme {
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "sepia" => Self::Sepia,
            _ => Self::Dark,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Sepia => "sepia",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

#[derive(Debug, Clone)]
pub enum HtmlAssetMode {
    /// Custom WebKit2 URI schemes (`mdview-asset://` and `mdview-local://`) for zero-copy GUI loading
    GuiScheme,
    /// `file://` links to local vendor assets for standalone `--html` export
    StandaloneFile { vendor_dir: String },
}

pub fn render_html_document(doc: &Document, theme: HtmlTheme, assets: &HtmlAssetMode) -> String {
    let mut body = String::with_capacity(16384);

    if !doc.frontmatter.is_empty() {
        body.push_str("<div class=\"frontmatter-card\"><div class=\"fm-header\">METADATA</div><dl class=\"fm-grid\">");
        for (k, v) in &doc.frontmatter {
            body.push_str("<dt>");
            push_html_escaped(&mut body, k);
            body.push_str("</dt><dd>");
            push_html_escaped(&mut body, v);
            body.push_str("</dd>");
        }
        body.push_str("</dl></div>\n");
    }

    render_blocks(&doc.blocks, &mut body, theme.is_dark(), assets);

    let (katex_css_url, katex_js_url, mermaid_js_url) = match assets {
        HtmlAssetMode::GuiScheme => (
            "mdview-asset:///katex/katex.min.css".to_string(),
            "mdview-asset:///katex/katex.min.js".to_string(),
            "mdview-asset:///mermaid.min.js".to_string(),
        ),
        HtmlAssetMode::StandaloneFile { vendor_dir } => {
            let base = encode_file_uri(vendor_dir);
            (
                format!("{}/katex/katex.min.css", base),
                format!("{}/katex/katex.min.js", base),
                format!("{}/mermaid.min.js", base),
            )
        }
    };

    let mut page_title = String::new();
    push_html_escaped(&mut page_title, &doc.title);

    let mermaid_theme = if theme.is_dark() { "dark" } else { "default" };
    let needs_mermaid = doc.mermaid_count > 0;

    let mermaid_script_tag = if needs_mermaid {
        format!("<script src=\"{}\"></script>", mermaid_js_url)
    } else {
        String::new()
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-Hant" data-theme="{theme}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{page_title}</title>
<link rel="stylesheet" href="{katex_css_url}">
<style>
{css}
</style>
</head>
<body>
<main id="mdview-content" class="markdown-body">
{body}
</main>

<!-- Lightbox modal for images & expanded Mermaid SVGs -->
<div id="mdview-lightbox" class="lightbox" hidden>
  <div class="lightbox-backdrop"></div>
  <div class="lightbox-stage">
    <button class="lightbox-close" title="Close (Esc)">✕</button>
    <div id="mdview-lightbox-body" class="lightbox-body"></div>
    <div id="mdview-lightbox-caption" class="lightbox-caption"></div>
  </div>
</div>

<script src="{katex_js_url}"></script>
{mermaid_script_tag}
<script>
window.__MDVIEW_MERMAID_THEME__ = "{mermaid_theme}";
{js}
</script>
</body>
</html>
"#,
        theme = theme.as_str(),
        page_title = page_title,
        katex_css_url = katex_css_url,
        css = HTML_CSS,
        body = body,
        katex_js_url = katex_js_url,
        mermaid_script_tag = mermaid_script_tag,
        mermaid_theme = mermaid_theme,
        js = HTML_JS,
    )
}

fn encode_file_uri(path: &str) -> String {
    let encoded = utf8_percent_encode(path, PATH_ENCODE_SET).to_string();
    if encoded.starts_with('/') {
        format!("file://{}", encoded)
    } else {
        format!("file:///{}", encoded)
    }
}

fn encode_local_media_uri(resolved_path: &str, assets: &HtmlAssetMode) -> String {
    let encoded = utf8_percent_encode(resolved_path, PATH_ENCODE_SET).to_string();
    match assets {
        HtmlAssetMode::GuiScheme => {
            if encoded.starts_with('/') {
                format!("mdview-local://{}", encoded)
            } else {
                format!("mdview-local:///{}", encoded)
            }
        }
        HtmlAssetMode::StandaloneFile { .. } => encode_file_uri(resolved_path),
    }
}

fn render_blocks(blocks: &[Block], out: &mut String, dark: bool, assets: &HtmlAssetMode) {
    for block in blocks {
        match block {
            Block::Heading { level, id, content } => {
                let lvl = (*level).clamp(1, 6);
                out.push_str(&format!("<h{} id=\"", lvl));
                push_html_escaped(out, id);
                out.push_str("\" class=\"md-heading\">");
                render_inlines(content, out, assets);
                out.push_str("<a class=\"anchor-link\" href=\"#");
                push_html_escaped(out, id);
                out.push_str("\" aria-hidden=\"true\">#</a>");
                out.push_str(&format!("</h{}>\n", lvl));
            }
            Block::Paragraph { content } => {
                // If paragraph consists solely of a single image, render as a <figure> with caption!
                if content.len() == 1 {
                    if let Inline::Image {
                        src,
                        resolved_path,
                        alt,
                        title,
                    } = &content[0]
                    {
                        render_figure_media(src, resolved_path.as_deref(), alt, title, out, assets);
                        continue;
                    }
                }
                out.push_str("<p>");
                render_inlines(content, out, assets);
                out.push_str("</p>\n");
            }
            Block::CodeBlock { lang, code } => {
                let lang_label = if lang.is_empty() { "text" } else { lang.as_str() };
                let highlighted = highlight_html(lang, code, dark);
                out.push_str("<div class=\"code-card\"><div class=\"code-header\"><span class=\"code-lang\">");
                push_html_escaped(out, lang_label);
                out.push_str("</span><button class=\"copy-btn\" type=\"button\" data-copy=\"1\">Copy</button></div><pre class=\"code-pre\"><code>");
                out.push_str(&highlighted);
                out.push_str("</code></pre></div>\n");
            }
            Block::Mermaid { code, index } => {
                out.push_str(&format!(
                    "<div class=\"mermaid-card\" data-mermaid-idx=\"{}\"><div class=\"mermaid-toolbar\"><span class=\"mermaid-badge\">Mermaid</span><div class=\"mermaid-actions\"><button type=\"button\" class=\"mermaid-btn mermaid-zoom\">Expand</button><button type=\"button\" class=\"mermaid-btn mermaid-toggle-src\">Source</button></div></div><div class=\"mermaid-render\"><pre class=\"mermaid\">",
                    index
                ));
                push_html_escaped(out, code);
                out.push_str("</pre></div><pre class=\"mermaid-source\" hidden><code>");
                push_html_escaped(out, code);
                out.push_str("</code></pre></div>\n");
            }
            Block::MathBlock { tex } => {
                out.push_str("<div class=\"math-block\" data-tex=\"");
                push_html_escaped(out, tex);
                out.push_str("\">");
                push_html_escaped(out, tex);
                out.push_str("</div>\n");
            }
            Block::Alert { kind, blocks } => {
                let cls = match kind {
                    AlertKind::Note => "alert-note",
                    AlertKind::Tip => "alert-tip",
                    AlertKind::Important => "alert-important",
                    AlertKind::Warning => "alert-warning",
                    AlertKind::Caution => "alert-caution",
                };
                out.push_str(&format!(
                    "<div class=\"md-alert {}\"><div class=\"md-alert-title\">{}<span>{}</span></div><div class=\"md-alert-body\">",
                    cls,
                    alert_svg(*kind),
                    kind.label()
                ));
                render_blocks(blocks, out, dark, assets);
                out.push_str("</div></div>\n");
            }
            Block::BlockQuote { blocks } => {
                out.push_str("<blockquote>\n");
                render_blocks(blocks, out, dark, assets);
                out.push_str("</blockquote>\n");
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                let has_task = items.iter().any(|i| i.checked.is_some());
                if *ordered {
                    if *start != 1 {
                        out.push_str(&format!("<ol start=\"{}\">\n", start));
                    } else {
                        out.push_str("<ol>\n");
                    }
                } else if has_task {
                    out.push_str("<ul class=\"task-list\">\n");
                } else {
                    out.push_str("<ul>\n");
                }
                for item in items {
                    if let Some(checked) = item.checked {
                        out.push_str("<li class=\"task-item\"><input type=\"checkbox\" disabled");
                        if checked {
                            out.push_str(" checked");
                        }
                        out.push_str("> <div class=\"task-content\">");
                        render_blocks(&item.blocks, out, dark, assets);
                        out.push_str("</div></li>\n");
                    } else {
                        out.push_str("<li>");
                        render_blocks(&item.blocks, out, dark, assets);
                        out.push_str("</li>\n");
                    }
                }
                if *ordered {
                    out.push_str("</ol>\n");
                } else {
                    out.push_str("</ul>\n");
                }
            }
            Block::Table {
                alignments,
                headers,
                rows,
            } => {
                out.push_str("<div class=\"table-wrap\"><table><thead><tr>");
                for (col, cell) in headers.iter().enumerate() {
                    let align = align_attr(alignments.get(col).copied().unwrap_or(TableAlignment::None));
                    out.push_str(&format!("<th{}>", align));
                    render_inlines(cell, out, assets);
                    out.push_str("</th>");
                }
                out.push_str("</tr></thead><tbody>\n");
                for row in rows {
                    out.push_str("<tr>");
                    for (col, cell) in row.iter().enumerate() {
                        let align = align_attr(alignments.get(col).copied().unwrap_or(TableAlignment::None));
                        out.push_str(&format!("<td{}>", align));
                        render_inlines(cell, out, assets);
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</tbody></table></div>\n");
            }
            Block::Carousel { index, slides } => {
                let total = slides.len();
                out.push_str(&format!(
                    "<div class=\"carousel-card\" data-carousel-idx=\"{}\" tabindex=\"0\"><div class=\"carousel-bar\"><span class=\"carousel-badge\">CAROUSEL</span><span class=\"carousel-counter\">1 / {}</span><div class=\"carousel-controls\"><button type=\"button\" class=\"carousel-prev\" title=\"Previous slide (←)\">◀ Prev</button><button type=\"button\" class=\"carousel-next\" title=\"Next slide (→)\">Next ▶</button></div></div><div class=\"carousel-viewport\">",
                    index, total
                ));
                for (si, slide) in slides.iter().enumerate() {
                    let active = if si == 0 { " active" } else { "" };
                    out.push_str(&format!("<div class=\"carousel-slide{}\" data-slide=\"{}\">", active, si));
                    render_blocks(&slide.blocks, out, dark, assets);
                    out.push_str("</div>");
                }
                out.push_str("</div><div class=\"carousel-dots\">");
                for si in 0..total {
                    let active = if si == 0 { " active" } else { "" };
                    out.push_str(&format!(
                        "<button type=\"button\" class=\"carousel-dot{}\" data-goto=\"{}\" aria-label=\"Slide {}\"></button>",
                        active,
                        si,
                        si + 1
                    ));
                }
                out.push_str("</div></div>\n");
            }
            Block::Details {
                summary,
                open,
                blocks,
            } => {
                out.push_str("<details class=\"md-details\"");
                if *open {
                    out.push_str(" open");
                }
                out.push_str("><summary>");
                push_html_escaped(out, summary);
                out.push_str("</summary><div class=\"md-details-body\">");
                render_blocks(blocks, out, dark, assets);
                out.push_str("</div></details>\n");
            }
            Block::HtmlBlock { html } => {
                out.push_str(&sanitize_html(html));
                out.push('\n');
            }
            Block::ThematicBreak => {
                out.push_str("<hr>\n");
            }
            Block::FootnoteDef { label, blocks } => {
                out.push_str("<div class=\"footnote-def\" id=\"fn-");
                push_html_escaped(out, label);
                out.push_str("\"><span class=\"footnote-label\">[");
                push_html_escaped(out, label);
                out.push_str("]</span><div class=\"footnote-body\">");
                render_blocks(blocks, out, dark, assets);
                out.push_str("</div></div>\n");
            }
        }
    }
}

fn render_figure_media(
    src: &str,
    resolved_path: Option<&str>,
    alt: &str,
    title: &str,
    out: &mut String,
    assets: &HtmlAssetMode,
) {
    let media_url = match resolved_path {
        Some(p) => encode_local_media_uri(p, assets),
        None => src.to_string(),
    };
    let lower = src.to_ascii_lowercase();
    let is_video = lower.ends_with(".mp4") || lower.ends_with(".webm") || lower.ends_with(".mov");

    out.push_str("<figure class=\"md-figure\">");
    if is_video {
        out.push_str("<video controls preload=\"metadata\" src=\"");
        push_html_escaped(out, &media_url);
        out.push_str("\"></video>");
    } else {
        out.push_str("<img class=\"md-img zoomable\" src=\"");
        push_html_escaped(out, &media_url);
        out.push_str("\" alt=\"");
        push_html_escaped(out, alt);
        out.push('"');
        if !title.is_empty() {
            out.push_str(" title=\"");
            push_html_escaped(out, title);
            out.push('"');
        }
        if let Some(p) = resolved_path {
            out.push_str(" data-local-path=\"");
            push_html_escaped(out, p);
            out.push('"');
        }
        out.push('>');
    }
    let caption = if !alt.is_empty() { alt } else { title };
    if !caption.is_empty() {
        out.push_str("<figcaption>");
        push_html_escaped(out, caption);
        out.push_str("</figcaption>");
    }
    out.push_str("</figure>\n");
}

fn render_inlines(inlines: &[Inline], out: &mut String, assets: &HtmlAssetMode) {
    for inline in inlines {
        match inline {
            Inline::Text(s) => push_html_escaped(out, s),
            Inline::Code(s) => {
                out.push_str("<code>");
                push_html_escaped(out, s);
                out.push_str("</code>");
            }
            Inline::Math(tex) => {
                out.push_str("<span class=\"math-inline\" data-tex=\"");
                push_html_escaped(out, tex);
                out.push_str("\">");
                push_html_escaped(out, tex);
                out.push_str("</span>");
            }
            Inline::Strong(c) => {
                out.push_str("<strong>");
                render_inlines(c, out, assets);
                out.push_str("</strong>");
            }
            Inline::Emphasis(c) => {
                out.push_str("<em>");
                render_inlines(c, out, assets);
                out.push_str("</em>");
            }
            Inline::Strikethrough(c) => {
                out.push_str("<del>");
                render_inlines(c, out, assets);
                out.push_str("</del>");
            }
            Inline::Superscript(c) => {
                out.push_str("<sup>");
                render_inlines(c, out, assets);
                out.push_str("</sup>");
            }
            Inline::Subscript(c) => {
                out.push_str("<sub>");
                render_inlines(c, out, assets);
                out.push_str("</sub>");
            }
            Inline::Kbd(s) => {
                out.push_str("<kbd>");
                push_html_escaped(out, s);
                out.push_str("</kbd>");
            }
            Inline::Link {
                url,
                title,
                content,
                kind,
            } => {
                out.push_str("<a href=\"");
                push_html_escaped(out, url);
                out.push('"');
                if !title.is_empty() {
                    out.push_str(" title=\"");
                    push_html_escaped(out, title);
                    out.push('"');
                }
                match kind {
                    LinkKind::File {
                        path,
                        line_start,
                        line_end,
                    } => {
                        out.push_str(" class=\"md-link-file\" data-mdview-kind=\"file\" data-path=\"");
                        push_html_escaped(out, path);
                        out.push('"');
                        if let Some(ls) = line_start {
                            out.push_str(&format!(" data-line-start=\"{}\"", ls));
                        }
                        if let Some(le) = line_end {
                            out.push_str(&format!(" data-line-end=\"{}\"", le));
                        }
                        let tip = match (line_start, line_end) {
                            (Some(s), Some(e)) => format!("{}:L{}-L{}", path, s, e),
                            (Some(s), None) => format!("{}:L{}", path, s),
                            _ => path.clone(),
                        };
                        if title.is_empty() {
                            out.push_str(" title=\"");
                            push_html_escaped(out, &tip);
                            out.push('"');
                        }
                    }
                    LinkKind::MarkdownFile { path, anchor } => {
                        out.push_str(" class=\"md-link-md\" data-mdview-kind=\"markdown\" data-path=\"");
                        push_html_escaped(out, path);
                        out.push('"');
                        if let Some(a) = anchor {
                            out.push_str(" data-anchor=\"");
                            push_html_escaped(out, a);
                            out.push('"');
                        }
                    }
                    LinkKind::Anchor(_) => {
                        out.push_str(" class=\"md-link-anchor\"");
                    }
                    LinkKind::External => {
                        out.push_str(" class=\"md-link-ext\" data-mdview-kind=\"external\"");
                    }
                    LinkKind::Image { path } => {
                        out.push_str(" class=\"md-link-file\" data-mdview-kind=\"file\" data-path=\"");
                        push_html_escaped(out, path);
                        out.push('"');
                    }
                }
                out.push('>');
                render_inlines(content, out, assets);
                // Show subtle line badge for file://#L12-L34 links if label doesn't already contain line info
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
                            Some(le) => format!("L{}-{}", ls, le),
                            None => format!("L{}", ls),
                        };
                        out.push_str(&format!("<span class=\"line-badge\">{}</span>", badge));
                    }
                }
                out.push_str("</a>");
            }
            Inline::Image {
                src,
                resolved_path,
                alt,
                title,
            } => {
                let media_url = match resolved_path {
                    Some(p) => encode_local_media_uri(p, assets),
                    None => src.to_string(),
                };
                out.push_str("<img class=\"md-img-inline zoomable\" src=\"");
                push_html_escaped(out, &media_url);
                out.push_str("\" alt=\"");
                push_html_escaped(out, alt);
                out.push('"');
                if !title.is_empty() {
                    out.push_str(" title=\"");
                    push_html_escaped(out, title);
                    out.push('"');
                }
                out.push('>');
            }
            Inline::FootnoteRef(label) => {
                out.push_str("<sup class=\"footnote-ref\"><a href=\"#fn-");
                push_html_escaped(out, label);
                out.push_str("\">[");
                push_html_escaped(out, label);
                out.push_str("]</a></sup>");
            }
            Inline::SoftBreak => out.push('\n'),
            Inline::HardBreak => out.push_str("<br>\n"),
            Inline::RawHtml(html) => out.push_str(&sanitize_html(html)),
        }
    }
}

fn align_attr(align: TableAlignment) -> &'static str {
    match align {
        TableAlignment::Left => " style=\"text-align:left\"",
        TableAlignment::Center => " style=\"text-align:center\"",
        TableAlignment::Right => " style=\"text-align:right\"",
        TableAlignment::None => "",
    }
}

fn sanitize_html(raw: &str) -> String {
    static SCRIPT_RE: OnceLock<Regex> = OnceLock::new();
    static IFRAME_RE: OnceLock<Regex> = OnceLock::new();
    static ON_ATTR_RE: OnceLock<Regex> = OnceLock::new();
    static JS_HREF_RE: OnceLock<Regex> = OnceLock::new();

    let script_re = SCRIPT_RE.get_or_init(|| {
        Regex::new(r"(?is)<script\b[^>]*>.*?</script>|<script\b[^>]*>").unwrap()
    });
    let iframe_re = IFRAME_RE.get_or_init(|| {
        Regex::new(r"(?is)<(iframe|object|embed)\b[^>]*>.*?</(iframe|object|embed)>|<(iframe|object|embed)\b[^>]*>").unwrap()
    });
    let on_attr_re = ON_ATTR_RE.get_or_init(|| {
        Regex::new(r#"(?i)\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#).unwrap()
    });
    let js_href_re = JS_HREF_RE.get_or_init(|| {
        Regex::new(r#"(?i)(href|src)\s*=\s*["']\s*javascript:[^"']*["']"#).unwrap()
    });

    let s1 = script_re.replace_all(raw, "");
    let s2 = iframe_re.replace_all(&s1, "");
    let s3 = on_attr_re.replace_all(&s2, "");
    js_href_re.replace_all(&s3, "").to_string()
}

fn alert_svg(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Note => r#"<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor"><path d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8Zm8-6.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM6.5 7.75A.75.75 0 0 1 7.25 7h1a.75.75 0 0 1 .75.75v2.75h.25a.75.75 0 0 1 0 1.5h-2a.75.75 0 0 1 0-1.5h.25v-2h-.25a.75.75 0 0 1-.75-.75ZM8 6a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"/></svg>"#,
        AlertKind::Tip => r#"<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor"><path d="M8 1.5c-2.363 0-4 1.69-4 3.75 0 .984.424 1.625.984 2.304l.214.253c.223.264.47.556.673.848.284.411.537.896.621 1.49a.75.75 0 0 1-1.484.211c-.04-.282-.163-.547-.37-.847a8.456 8.456 0 0 0-.542-.68c-.084-.1-.173-.205-.268-.32C3.201 7.75 2.5 6.766 2.5 5.25 2.5 2.31 4.863 0 8 0s5.5 2.31 5.5 5.25c0 1.516-.701 2.5-1.328 3.259-.095.115-.184.22-.268.319-.207.245-.383.453-.541.681-.208.3-.33.565-.37.847a.751.751 0 0 1-1.485-.212c.084-.593.337-1.078.621-1.489.203-.292.45-.584.673-.848.075-.088.147-.173.213-.253.561-.679.985-1.32.985-2.304 0-2.06-1.637-3.75-4-3.75ZM5.75 12h4.5a.75.75 0 0 1 0 1.5h-4.5a.75.75 0 0 1 0-1.5ZM6 15.25a.75.75 0 0 1 .75-.75h2.5a.75.75 0 0 1 0 1.5h-2.5a.75.75 0 0 1-.75-.75Z"/></svg>"#,
        AlertKind::Important => r#"<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor"><path d="M0 1.75C0 .784.784 0 1.75 0h12.5C15.216 0 16 .784 16 1.75v9.5A1.75 1.75 0 0 1 14.25 13H8.06l-2.573 2.573A1.458 1.458 0 0 1 3 14.543V13H1.75A1.75 1.75 0 0 1 0 11.25Zm1.75-.25a.25.25 0 0 0-.25.25v9.5c0 .138.112.25.25.25h2a.75.75 0 0 1 .75.75v2.19l2.72-2.72a.749.749 0 0 1 .53-.22h6.5a.25.25 0 0 0 .25-.25v-9.5a.25.25 0 0 0-.25-.25Zm7 2.25v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 9a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"/></svg>"#,
        AlertKind::Warning => r#"<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor"><path d="M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"/></svg>"#,
        AlertKind::Caution => r#"<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor"><path d="M4.47.22A.749.749 0 0 1 5 0h6c.199 0 .389.079.53.22l4.25 4.25c.141.14.22.331.22.53v6a.749.749 0 0 1-.22.53l-4.25 4.25A.749.749 0 0 1 11 16H5a.749.749 0 0 1-.53-.22L.22 11.53A.749.749 0 0 1 0 11V5c0-.199.079-.389.22-.53Zm.84 1.28L1.5 5.31v5.38l3.81 3.81h5.38l3.81-3.81V5.31L10.69 1.5ZM8 4a.75.75 0 0 1 .75.75v3.5a.75.75 0 0 1-1.5 0v-3.5A.75.75 0 0 1 8 4Zm0 8a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"/></svg>"#,
    }
}

pub fn default_vendor_dir() -> String {
    if let Ok(exe) = std::env::current_exe() {
        // Resolve symlinks (e.g. ~/.local/bin/mdview -> <repo>/target/release/mdview)
        let real = exe.canonicalize().unwrap_or(exe);
        for anc in real.ancestors() {
            let candidate = anc.join("assets/vendor");
            if candidate.is_dir() {
                return candidate.to_string_lossy().to_string();
            }
        }
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        let p = Path::new(&data_home).join("mdview/vendor");
        if p.is_dir() {
            return p.to_string_lossy().to_string();
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = Path::new(&home).join(".local/share/mdview/vendor");
        if p.is_dir() {
            return p.to_string_lossy().to_string();
        }
    }
    "assets/vendor".to_string()
}

const HTML_CSS: &str = r#"
:root, :root[data-theme="dark"] {
  --bg: #0f1419;
  --surface: #161c24;
  --surface-2: #1d2530;
  --border: #2b3544;
  --text: #e6edf3;
  --text-muted: #8b949e;
  --accent: #58a6ff;
  --accent-soft: rgba(88, 166, 255, 0.14);
  --code-bg: #161b22;
  --inline-code-bg: rgba(110, 118, 129, 0.24);
  --quote-border: #3b4656;
  --table-stripe: rgba(255, 255, 255, 0.025);
  --shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
  --note: #58a6ff;
  --tip: #3fb950;
  --important: #a371f7;
  --warning: #d29922;
  --caution: #f85149;
}
:root[data-theme="light"] {
  --bg: #ffffff;
  --surface: #f6f8fa;
  --surface-2: #eef2f6;
  --border: #d0d7de;
  --text: #1f2328;
  --text-muted: #59636e;
  --accent: #0969da;
  --accent-soft: rgba(9, 105, 218, 0.10);
  --code-bg: #f6f8fa;
  --inline-code-bg: rgba(175, 184, 193, 0.28);
  --quote-border: #d0d7de;
  --table-stripe: #f6f8fa;
  --shadow: 0 6px 20px rgba(31, 35, 40, 0.10);
  --note: #0969da;
  --tip: #1a7f37;
  --important: #8250df;
  --warning: #9a6700;
  --caution: #cf222e;
}
:root[data-theme="sepia"] {
  --bg: #f6f1e7;
  --surface: #ede5d6;
  --surface-2: #e4dac7;
  --border: #cfc2ab;
  --text: #322a21;
  --text-muted: #6d5f4e;
  --accent: #9a4c18;
  --accent-soft: rgba(154, 76, 24, 0.12);
  --code-bg: #ebe2d2;
  --inline-code-bg: rgba(120, 96, 68, 0.16);
  --quote-border: #bfa98b;
  --table-stripe: rgba(80, 60, 35, 0.04);
  --shadow: 0 6px 20px rgba(50, 42, 33, 0.12);
  --note: #2c6aa0;
  --tip: #2d7a46;
  --important: #7347a8;
  --warning: #a06400;
  --caution: #b83232;
}

* { box-sizing: border-box; }
html { scroll-behavior: smooth; }
body {
  margin: 0;
  padding: 0;
  background: var(--bg);
  color: var(--text);
  font-family: "Noto Sans CJK TC", "Noto Sans TC", "Noto Sans", "Ubuntu", system-ui, -apple-system, sans-serif;
  font-size: 16px;
  line-height: 1.72;
  -webkit-font-smoothing: antialiased;
}
.markdown-body {
  max-width: 960px;
  margin: 0 auto;
  padding: 32px 36px 96px;
  word-wrap: break-word;
}
@media (max-width: 720px) {
  .markdown-body { padding: 20px 18px 64px; }
}

/* Frontmatter */
.frontmatter-card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 14px 18px;
  margin-bottom: 24px;
}
.fm-header {
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.08em;
  color: var(--text-muted);
  margin-bottom: 8px;
}
.fm-grid {
  display: grid;
  grid-template-columns: max-content 1fr;
  gap: 4px 16px;
  margin: 0;
  font-size: 13.5px;
}
.fm-grid dt { color: var(--text-muted); font-weight: 600; }
.fm-grid dd { margin: 0; color: var(--text); }

/* Headings */
.md-heading {
  position: relative;
  font-weight: 700;
  line-height: 1.32;
  margin-top: 1.65em;
  margin-bottom: 0.65em;
}
.md-heading:first-child { margin-top: 0; }
h1.md-heading { font-size: 1.95em; padding-bottom: 0.32em; border-bottom: 1px solid var(--border); }
h2.md-heading { font-size: 1.48em; padding-bottom: 0.25em; border-bottom: 1px solid var(--border); }
h3.md-heading { font-size: 1.22em; }
h4.md-heading { font-size: 1.06em; }
.anchor-link {
  margin-left: 8px;
  color: var(--text-muted);
  text-decoration: none;
  opacity: 0;
  font-weight: 400;
  transition: opacity 0.15s;
}
.md-heading:hover .anchor-link { opacity: 0.85; }

p { margin: 0 0 1em; }
hr {
  border: 0;
  height: 1px;
  background: var(--border);
  margin: 28px 0;
}

/* Links */
a {
  color: var(--accent);
  text-decoration: none;
}
a:hover { text-decoration: underline; }
a.md-link-file {
  background: var(--accent-soft);
  padding: 1px 6px;
  border-radius: 5px;
  font-family: "JetBrains Mono", "DejaVu Sans Mono", "Noto Mono", monospace;
  font-size: 0.9em;
}
.line-badge {
  display: inline-block;
  margin-left: 4px;
  padding: 0 5px;
  font-size: 0.8em;
  border-radius: 4px;
  background: var(--surface-2);
  color: var(--text-muted);
  border: 1px solid var(--border);
}

/* Inline code & kbd */
code {
  font-family: "JetBrains Mono", "DejaVu Sans Mono", "Noto Mono", monospace;
  font-size: 0.88em;
  background: var(--inline-code-bg);
  padding: 0.15em 0.42em;
  border-radius: 5px;
}
kbd {
  display: inline-block;
  padding: 2px 6px;
  font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace;
  font-size: 0.82em;
  line-height: 1.2;
  color: var(--text);
  background: var(--surface-2);
  border: 1px solid var(--border);
  border-bottom-width: 2px;
  border-radius: 5px;
}

/* Code blocks */
.code-card {
  margin: 16px 0;
  border: 1px solid var(--border);
  border-radius: 10px;
  overflow: hidden;
  background: var(--code-bg);
}
.code-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 6px 12px;
  background: var(--surface-2);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.code-lang {
  font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.05em;
  font-weight: 600;
}
.copy-btn, .mermaid-btn, .carousel-controls button {
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 3px 10px;
  font-size: 12px;
  cursor: pointer;
  transition: background 0.15s, border-color 0.15s;
}
.copy-btn:hover, .mermaid-btn:hover, .carousel-controls button:hover {
  border-color: var(--accent);
  color: var(--accent);
}
.code-pre {
  margin: 0;
  padding: 14px 16px;
  overflow-x: auto;
  font-size: 13.5px;
  line-height: 1.55;
}
.code-pre code {
  background: transparent;
  padding: 0;
  font-size: inherit;
}

/* Blockquote & GitHub Alerts */
blockquote {
  margin: 14px 0;
  padding: 4px 16px;
  border-left: 4px solid var(--quote-border);
  color: var(--text-muted);
}
blockquote > :last-child { margin-bottom: 0; }

.md-alert {
  margin: 16px 0;
  padding: 12px 16px;
  border-radius: 8px;
  border: 1px solid var(--border);
  border-left-width: 4px;
  background: var(--surface);
}
.md-alert-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-weight: 700;
  font-size: 13.5px;
  letter-spacing: 0.03em;
  margin-bottom: 6px;
}
.md-alert-body > :last-child { margin-bottom: 0; }
.alert-note { border-left-color: var(--note); }
.alert-note .md-alert-title { color: var(--note); }
.alert-tip { border-left-color: var(--tip); }
.alert-tip .md-alert-title { color: var(--tip); }
.alert-important { border-left-color: var(--important); }
.alert-important .md-alert-title { color: var(--important); }
.alert-warning { border-left-color: var(--warning); }
.alert-warning .md-alert-title { color: var(--warning); }
.alert-caution { border-left-color: var(--caution); }
.alert-caution .md-alert-title { color: var(--caution); }

/* Lists & Task lists */
ul, ol { padding-left: 1.7em; margin: 0 0 1em; }
li { margin: 0.25em 0; }
li > p { margin-bottom: 0.45em; }
ul.task-list { list-style: none; padding-left: 0.4em; }
li.task-item { display: flex; align-items: flex-start; gap: 8px; }
li.task-item input[type="checkbox"] { margin-top: 0.36em; accent-color: var(--accent); }
li.task-item .task-content { flex: 1; }
li.task-item .task-content > :last-child { margin-bottom: 0; }

/* Tables */
.table-wrap {
  width: 100%;
  overflow-x: auto;
  margin: 16px 0;
  border: 1px solid var(--border);
  border-radius: 9px;
}
table {
  width: 100%;
  border-collapse: collapse;
  font-size: 14.5px;
}
th, td {
  padding: 9px 13px;
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border);
  vertical-align: top;
}
th:last-child, td:last-child { border-right: none; }
tr:last-child td { border-bottom: none; }
thead th {
  background: var(--surface-2);
  font-weight: 700;
  text-align: left;
}
tbody tr:nth-child(even) { background: var(--table-stripe); }

/* Figures, Images, Videos */
.md-figure {
  margin: 18px 0;
  padding: 10px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  text-align: center;
}
.md-figure img, .md-figure video {
  max-width: 100%;
  max-height: 76vh;
  height: auto;
  border-radius: 6px;
  display: block;
  margin: 0 auto;
}
.md-img.zoomable, .md-img-inline.zoomable { cursor: zoom-in; }
.md-img-inline { max-width: 100%; height: auto; border-radius: 6px; vertical-align: middle; }
.md-figure figcaption {
  margin-top: 9px;
  font-size: 13.5px;
  color: var(--text-muted);
  text-align: left;
  line-height: 1.5;
  padding: 0 4px;
}

/* Antigravity Carousel */
.carousel-card {
  margin: 20px 0;
  border: 1px solid var(--border);
  border-radius: 12px;
  background: var(--surface);
  overflow: hidden;
  box-shadow: var(--shadow);
  outline: none;
}
.carousel-card:focus { border-color: var(--accent); }
.carousel-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 14px;
  background: var(--surface-2);
  border-bottom: 1px solid var(--border);
  font-size: 12.5px;
}
.carousel-badge {
  font-weight: 700;
  letter-spacing: 0.08em;
  color: var(--accent);
  font-size: 11px;
}
.carousel-counter { color: var(--text-muted); font-variant-numeric: tabular-nums; }
.carousel-controls { display: flex; gap: 6px; }
.carousel-viewport { padding: 14px; }
.carousel-slide { display: none; }
.carousel-slide.active { display: block; animation: fadeIn 0.16s ease-out; }
.carousel-slide .md-figure { margin: 0; border: none; background: transparent; padding: 0; }
.carousel-slide .code-card { margin: 0; }
.carousel-dots {
  display: flex;
  justify-content: center;
  gap: 8px;
  padding: 10px 14px 12px;
  border-top: 1px solid var(--border);
  background: var(--surface-2);
}
.carousel-dot {
  width: 9px;
  height: 9px;
  border-radius: 999px;
  border: none;
  padding: 0;
  background: var(--border);
  cursor: pointer;
  transition: transform 0.15s, background 0.15s;
}
.carousel-dot.active { background: var(--accent); transform: scale(1.25); }
@keyframes fadeIn { from { opacity: 0.35; } to { opacity: 1; } }

/* Mermaid */
.mermaid-card {
  margin: 18px 0;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--surface);
  overflow: hidden;
}
.mermaid-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 6px 12px;
  background: var(--surface-2);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.mermaid-badge { font-weight: 700; color: var(--important); letter-spacing: 0.05em; }
.mermaid-actions { display: flex; gap: 6px; }
.mermaid-render {
  padding: 18px;
  overflow-x: auto;
  text-align: center;
}
.mermaid-render svg { max-width: 100%; height: auto; }
.mermaid-source {
  margin: 0;
  padding: 14px 16px;
  background: var(--code-bg);
  border-top: 1px solid var(--border);
  overflow-x: auto;
  font-size: 13px;
}
.mermaid-source code { background: transparent; padding: 0; }

/* Details */
.md-details {
  margin: 14px 0;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--surface);
  padding: 8px 14px;
}
.md-details > summary {
  cursor: pointer;
  font-weight: 600;
  user-select: none;
}
.md-details-body { margin-top: 10px; }
.md-details-body > :last-child { margin-bottom: 0; }

/* Math */
.math-block {
  margin: 16px 0;
  padding: 12px;
  overflow-x: auto;
  text-align: center;
}

/* Footnotes */
.footnote-def {
  display: flex;
  gap: 10px;
  margin: 8px 0;
  font-size: 14px;
  color: var(--text-muted);
}
.footnote-label { font-weight: 700; color: var(--accent); }
.footnote-body > :last-child { margin-bottom: 0; }

/* Lightbox */
.lightbox {
  position: fixed;
  inset: 0;
  z-index: 9999;
  display: flex;
  align-items: center;
  justify-content: center;
}
.lightbox[hidden] { display: none; }
.lightbox-backdrop {
  position: absolute;
  inset: 0;
  background: rgba(0, 0, 0, 0.84);
  backdrop-filter: blur(4px);
}
.lightbox-stage {
  position: relative;
  z-index: 1;
  max-width: 94vw;
  max-height: 92vh;
  display: flex;
  flex-direction: column;
  align-items: center;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 14px;
  box-shadow: 0 20px 60px rgba(0, 0, 0, 0.6);
}
.lightbox-close {
  position: absolute;
  top: 10px;
  right: 10px;
  width: 30px;
  height: 30px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface-2);
  color: var(--text);
  cursor: pointer;
  font-size: 14px;
}
.lightbox-body {
  overflow: auto;
  max-width: 90vw;
  max-height: 80vh;
}
.lightbox-body img { max-width: 88vw; max-height: 78vh; display: block; border-radius: 6px; }
.lightbox-body svg { min-width: 60vw; max-width: 88vw; max-height: 78vh; height: auto; background: var(--surface); }
.lightbox-caption {
  margin-top: 10px;
  max-width: 84vw;
  font-size: 13.5px;
  color: var(--text-muted);
  text-align: center;
}

/* Search highlight helper */
mark.mdview-hl { background: #eab308; color: #111; border-radius: 3px; padding: 0 2px; }
"#;

const HTML_JS: &str = r#"
(function() {
  // 1. Copy buttons on code blocks
  document.querySelectorAll('.copy-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      const pre = btn.closest('.code-card').querySelector('pre code');
      if (!pre) return;
      const text = pre.innerText;
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(() => flashCopied(btn)).catch(() => fallbackCopy(text, btn));
      } else {
        fallbackCopy(text, btn);
      }
    });
  });
  function fallbackCopy(text, btn) {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand('copy'); flashCopied(btn); } catch (e) {}
    document.body.removeChild(ta);
  }
  function flashCopied(btn) {
    const orig = btn.textContent;
    btn.textContent = 'Copied!';
    setTimeout(() => { btn.textContent = orig; }, 1200);
  }

  // 2. Interactive Antigravity Carousels
  document.querySelectorAll('.carousel-card').forEach(card => {
    const slides = Array.from(card.querySelectorAll('.carousel-slide'));
    const dots = Array.from(card.querySelectorAll('.carousel-dot'));
    const counter = card.querySelector('.carousel-counter');
    let cur = 0;
    function show(idx) {
      if (!slides.length) return;
      cur = ((idx % slides.length) + slides.length) % slides.length;
      slides.forEach((s, i) => s.classList.toggle('active', i === cur));
      dots.forEach((d, i) => d.classList.toggle('active', i === cur));
      if (counter) counter.textContent = (cur + 1) + ' / ' + slides.length;
    }
    const prevBtn = card.querySelector('.carousel-prev');
    const nextBtn = card.querySelector('.carousel-next');
    if (prevBtn) prevBtn.addEventListener('click', () => show(cur - 1));
    if (nextBtn) nextBtn.addEventListener('click', () => show(cur + 1));
    dots.forEach(d => d.addEventListener('click', () => show(parseInt(d.dataset.goto, 10) || 0)));
    card.addEventListener('keydown', e => {
      if (e.key === 'ArrowLeft') { e.preventDefault(); show(cur - 1); }
      else if (e.key === 'ArrowRight') { e.preventDefault(); show(cur + 1); }
    });
  });

  // 3. Lightbox for images & Mermaid SVGs
  const lb = document.getElementById('mdview-lightbox');
  const lbBody = document.getElementById('mdview-lightbox-body');
  const lbCap = document.getElementById('mdview-lightbox-caption');
  function openLightbox(node, caption) {
    lbBody.innerHTML = '';
    lbBody.appendChild(node);
    lbCap.textContent = caption || '';
    lb.hidden = false;
  }
  function closeLightbox() { lb.hidden = true; lbBody.innerHTML = ''; }
  if (lb) {
    lb.querySelector('.lightbox-backdrop').addEventListener('click', closeLightbox);
    lb.querySelector('.lightbox-close').addEventListener('click', closeLightbox);
    document.addEventListener('keydown', e => { if (e.key === 'Escape' && !lb.hidden) closeLightbox(); });
  }
  document.querySelectorAll('img.zoomable').forEach(img => {
    img.addEventListener('click', () => {
      const clone = document.createElement('img');
      clone.src = img.src;
      clone.alt = img.alt || '';
      openLightbox(clone, img.alt || img.title || '');
    });
  });

  // 4. Offline KaTeX math rendering
  if (window.katex) {
    document.querySelectorAll('.math-inline').forEach(el => {
      const tex = el.dataset.tex || el.textContent;
      try {
        window.katex.render(tex, el, { displayMode: false, throwOnError: false });
      } catch (e) {}
    });
    document.querySelectorAll('.math-block').forEach(el => {
      const tex = el.dataset.tex || el.textContent;
      try {
        window.katex.render(tex, el, { displayMode: true, throwOnError: false });
      } catch (e) {}
    });
  }

  // 5. Offline Mermaid rendering + source toggle + expand lightbox
  if (window.mermaid) {
    try {
      window.mermaid.initialize({
        startOnLoad: false,
        theme: window.__MDVIEW_MERMAID_THEME__ || 'dark',
        securityLevel: 'loose',
        fontFamily: '"Noto Sans CJK TC", "Noto Sans", sans-serif'
      });
      window.mermaid.run({ querySelector: '.mermaid' }).catch(() => {});
    } catch (e) {}
  }
  document.querySelectorAll('.mermaid-card').forEach(card => {
    const srcBtn = card.querySelector('.mermaid-toggle-src');
    const zoomBtn = card.querySelector('.mermaid-zoom');
    const srcPre = card.querySelector('.mermaid-source');
    if (srcBtn && srcPre) {
      srcBtn.addEventListener('click', () => {
        srcPre.hidden = !srcPre.hidden;
        srcBtn.textContent = srcPre.hidden ? 'Source' : 'Hide Source';
      });
    }
    if (zoomBtn) {
      zoomBtn.addEventListener('click', () => {
        const svg = card.querySelector('.mermaid-render svg');
        if (!svg) return;
        const clone = svg.cloneNode(true);
        openLightbox(clone, 'Mermaid Diagram');
      });
    }
  });

  // 6. GUI bridge for clickable file:// / .md / external links + active heading tracking
  if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.mdview) {
    document.addEventListener('click', e => {
      const a = e.target.closest('a[data-mdview-kind]');
      if (!a) return;
      e.preventDefault();
      window.webkit.messageHandlers.mdview.postMessage({
        action: 'open_link',
        kind: a.dataset.mdviewKind,
        href: a.getAttribute('href') || '',
        path: a.dataset.path || '',
        anchor: a.dataset.anchor || '',
        lineStart: a.dataset.lineStart ? parseInt(a.dataset.lineStart, 10) : null,
        lineEnd: a.dataset.lineEnd ? parseInt(a.dataset.lineEnd, 10) : null
      });
    });

    // Track scroll heading for TOC highlight
    const headings = Array.from(document.querySelectorAll('.md-heading[id]'));
    if (headings.length && 'IntersectionObserver' in window) {
      let lastId = '';
      const io = new IntersectionObserver(entries => {
        for (const ent of entries) {
          if (ent.isIntersecting && ent.target.id !== lastId) {
            lastId = ent.target.id;
            window.webkit.messageHandlers.mdview.postMessage({
              action: 'active_heading',
              id: lastId
            });
            break;
          }
        }
      }, { rootMargin: '0px 0px -75% 0px', threshold: 0 });
      headings.forEach(h => io.observe(h));
    }
  }
})();
"#;
