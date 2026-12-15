use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct Document {
    pub title: String,
    pub source_path: Option<PathBuf>,
    pub base_dir: PathBuf,
    pub frontmatter: Vec<(String, String)>,
    pub blocks: Vec<Block>,
    pub toc: Vec<TocEntry>,
    pub links: Vec<LinkRef>,
    pub carousel_count: usize,
    pub mermaid_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TocEntry {
    pub level: u8,
    pub title: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    File {
        path: String,
        line_start: Option<usize>,
        line_end: Option<usize>,
    },
    MarkdownFile {
        path: String,
        anchor: Option<String>,
    },
    Anchor(String),
    External,
    Image {
        path: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkRef {
    pub label: String,
    pub url: String,
    pub kind: LinkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag.to_ascii_uppercase().as_str() {
            "NOTE" => Some(Self::Note),
            "TIP" => Some(Self::Tip),
            "IMPORTANT" => Some(Self::Important),
            "WARNING" => Some(Self::Warning),
            "CAUTION" => Some(Self::Caution),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Note => "ℹ",
            Self::Tip => "💡",
            Self::Important => "⚑",
            Self::Warning => "⚠",
            Self::Caution => "⛔",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CarouselSlide {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Heading {
        level: u8,
        id: String,
        content: Vec<Inline>,
    },
    Paragraph {
        content: Vec<Inline>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    Mermaid {
        code: String,
        index: usize,
    },
    MathBlock {
        tex: String,
    },
    Alert {
        kind: AlertKind,
        blocks: Vec<Block>,
    },
    BlockQuote {
        blocks: Vec<Block>,
    },
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<TableAlignment>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Carousel {
        index: usize,
        slides: Vec<CarouselSlide>,
    },
    Details {
        summary: String,
        open: bool,
        blocks: Vec<Block>,
    },
    HtmlBlock {
        html: String,
    },
    ThematicBreak,
    FootnoteDef {
        label: String,
        blocks: Vec<Block>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Inline {
    Text(String),
    Code(String),
    Math(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Superscript(Vec<Inline>),
    Subscript(Vec<Inline>),
    Kbd(String),
    Link {
        url: String,
        title: String,
        content: Vec<Inline>,
        kind: LinkKind,
    },
    Image {
        src: String,
        resolved_path: Option<String>,
        alt: String,
        title: String,
    },
    FootnoteRef(String),
    SoftBreak,
    HardBreak,
    RawHtml(String),
}

pub fn inlines_to_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text(s) | Inline::Code(s) | Inline::Math(s) | Inline::Kbd(s) => {
                out.push_str(s)
            }
            Inline::Strong(c)
            | Inline::Emphasis(c)
            | Inline::Strikethrough(c)
            | Inline::Superscript(c)
            | Inline::Subscript(c) => out.push_str(&inlines_to_plain_text(c)),
            Inline::Link { content, .. } => out.push_str(&inlines_to_plain_text(content)),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::FootnoteRef(l) => {
                out.push('[');
                out.push('^');
                out.push_str(l);
                out.push(']');
            }
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
            Inline::RawHtml(_) => {}
        }
    }
    out
}
