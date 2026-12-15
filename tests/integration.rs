use mdview::ansi::{render_document_lines, rendered_doc_to_ansi, RenderConfig};
use mdview::html::{render_html_document, HtmlAssetMode, HtmlTheme};
use mdview::mermaid_ascii::render_mermaid_ascii;
use mdview::model::{AlertKind, Block, Inline, LinkKind};
use mdview::parser::parse_document;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

const KITCHEN_SINK: &str = include_str!("fixtures/kitchen_sink.md");

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kitchen_sink.md")
}

#[test]
fn parses_frontmatter_toc_alerts_carousel_mermaid_and_math() {
    let doc = parse_document(KITCHEN_SINK, Some(fixture_path()));

    assert_eq!(doc.title, "mdview Full Feature Stress Test");
    assert_eq!(doc.frontmatter.len(), 3);
    assert_eq!(doc.carousel_count, 1);
    assert_eq!(doc.mermaid_count, 2);
    assert!(doc.toc.len() >= 6);
    assert_eq!(doc.toc[0].id, "mdview-syntax-compatibility-test");

    // Check currency vs inline math in first paragraph
    let first_para = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Paragraph { content } => Some(content),
            _ => None,
        })
        .expect("has intro paragraph");

    let math_exprs: Vec<&str> = first_para
        .iter()
        .filter_map(|i| match i {
            Inline::Math(m) => Some(m.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        math_exprs.iter().any(|m| m.contains("O(n")),
        "expected O(n log n) math, got {:?}",
        math_exprs
    );
    assert!(
        math_exprs.iter().any(|m| m.contains("\\alpha")),
        "expected alpha+beta math, got {:?}",
        math_exprs
    );
    assert!(
        !math_exprs.iter().any(|m| m.contains("100") || m.contains("200")),
        "currency $100..$200 must NOT be misparsed as math: {:?}",
        math_exprs
    );

    // Check all 5 GitHub Alerts (including single-line [!NOTE])
    let alert_kinds: Vec<AlertKind> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Alert { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        alert_kinds,
        vec![
            AlertKind::Note,
            AlertKind::Tip,
            AlertKind::Important,
            AlertKind::Warning,
            AlertKind::Caution
        ]
    );

    // Check Carousel has 3 slides and slide 1 contains a nested Rust CodeBlock
    let carousel = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Carousel { slides, .. } => Some(slides),
            _ => None,
        })
        .expect("has carousel");
    assert_eq!(carousel.len(), 3);
    assert!(matches!(
        carousel[0].blocks.first(),
        Some(Block::CodeBlock { lang, .. }) if lang == "rust"
    ));

    // Check file:// line range classification
    assert!(doc.links.iter().any(|l| matches!(
        &l.kind,
        LinkKind::File {
            line_start: Some(1),
            line_end: Some(15),
            ..
        }
    )));
}

#[test]
fn html_sanitizes_scripts_and_avoids_duplicate_line_badge() {
    let doc = parse_document(KITCHEN_SINK, Some(fixture_path()));
    let html = render_html_document(&doc, HtmlTheme::Dark, &HtmlAssetMode::GuiScheme);

    assert!(!html.contains("xss"), "inline <script> payload must be completely stripped");
    assert!(!html.contains("onclick=\"evil()\""), "inline on* handler must be stripped");
    assert!(html.contains("mdview-asset:///mermaid.min.js"));
    assert!(html.contains("mdview-asset:///katex/katex.min.js"));
    let expected_svg = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets/mdview.svg")
        .canonicalize()
        .expect("assets/mdview.svg exists");
    let expected_uri = format!("mdview-local://{}", expected_svg.to_string_lossy());
    assert!(
        html.contains(&expected_uri),
        "expected resolved SVG URI {} in HTML",
        expected_uri
    );
    assert!(html.contains("<span class=\"line-badge\">L1-15</span>"));
    // main.rs:10 already has :10 in link label, so should NOT append duplicate L10 badge
    assert!(!html.contains("main.rs:10<span class=\"line-badge\">L10</span>"));
}

#[test]
fn ansi_table_borders_align_to_exact_unicode_width() {
    let doc = parse_document(KITCHEN_SINK, None);
    let cfg = RenderConfig {
        width: 88,
        dark: true,
        carousel_slides: &[],
        expand_all_carousels: true,
    };
    let rendered = render_document_lines(&doc, &cfg);

    let table_lines: Vec<&str> = rendered
        .lines
        .iter()
        .map(|l| l.plain_text.as_str())
        .filter(|s| {
            (s.starts_with('┌') && s.contains('┬'))
                || (s.starts_with('╞') && s.contains('╪'))
                || (s.starts_with('├') && s.contains('┼'))
                || (s.starts_with('└') && s.contains('┴'))
                || (s.starts_with('│') && s.ends_with('│') && s.matches('│').count() >= 5)
        })
        .collect();
    assert!(table_lines.len() >= 5, "expected rendered GFM table lines");
    let expected_w = table_lines[0].width();
    for line in &table_lines {
        assert_eq!(
            line.width(),
            expected_w,
            "misaligned table row (got {}, expected {}): {}",
            line.width(),
            expected_w,
            line
        );
    }

    // No duplicate :L10 on main.rs:10
    let plain = rendered_doc_to_ansi(&rendered, false);
    assert!(!plain.contains("main.rs:10:L10"));
    assert!(plain.contains("Cargo.toml:L1-15"));
}

#[test]
fn mermaid_ascii_renders_flowchart_and_sequence() {
    let flow = "flowchart LR\n  A[\"Start\"] -->|\"Transfer\"| B[\"End\"]";
    let diag = render_mermaid_ascii(flow, 80).expect("flowchart should render");
    let joined = diag.lines.join("\n");
    assert!(joined.contains("Start") && joined.contains("End") && joined.contains("Transfer"));

    let seq = "sequenceDiagram\n  participant U as User\n  participant S as System\n  U->>S: Request\n  S-->>U: Response";
    let sdiag = render_mermaid_ascii(seq, 80).expect("sequence should render");
    let sjoined = sdiag.lines.join("\n");
    assert!(sjoined.contains("User") && sjoined.contains("System") && sjoined.contains("Request"));
}
