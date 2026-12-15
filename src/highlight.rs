use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static THEME_SET: OnceLock<ThemeSet> = OnceLock::new();

pub fn syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

pub fn theme_set() -> &'static ThemeSet {
    THEME_SET.get_or_init(ThemeSet::load_defaults)
}

pub fn pick_theme(dark: bool) -> &'static Theme {
    let ts = theme_set();
    if dark {
        ts.themes
            .get("base16-ocean.dark")
            .or_else(|| ts.themes.values().next())
            .expect("syntect has built-in themes")
    } else {
        ts.themes
            .get("InspiredGitHub")
            .or_else(|| ts.themes.get("base16-ocean.light"))
            .or_else(|| ts.themes.values().next())
            .expect("syntect has built-in themes")
    }
}

pub fn resolve_syntax<'a>(ss: &'a SyntaxSet, lang: &str) -> &'a SyntaxReference {
    let raw = lang.trim().split_whitespace().next().unwrap_or("");
    let lowered = raw.to_ascii_lowercase();
    let normalized = match lowered.as_str() {
        "rs" => "rust",
        "py" | "python3" => "py",
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "typescript" => "js",
        "sh" | "bash" | "zsh" | "shell" | "console" => "sh",
        "yml" => "yaml",
        "c++" | "cxx" | "cc" | "hpp" => "cpp",
        "h" => "c",
        "md" | "markdown" => "md",
        "jsonc" | "json5" => "json",
        "dockerfile" => "sh",
        "toml" | "ini" | "conf" | "cfg" => "ini",
        "diff" | "patch" => "diff",
        other => other,
    };

    if normalized.is_empty() {
        return ss.find_syntax_plain_text();
    }

    ss.find_syntax_by_token(normalized)
        .or_else(|| ss.find_syntax_by_name(normalized))
        .or_else(|| ss.find_syntax_by_extension(normalized))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

#[derive(Debug, Clone, Copy)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<Color> for Rgb {
    fn from(c: Color) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

pub fn highlight_lines(lang: &str, code: &str, dark: bool) -> Vec<Vec<(Rgb, String)>> {
    let ss = syntax_set();
    let syntax = resolve_syntax(ss, lang);
    let theme = pick_theme(dark);
    let mut h = HighlightLines::new(syntax, theme);

    let mut out = Vec::new();
    for line in LinesWithEndings::from(code) {
        let stripped = line.trim_end_matches(&['\r', '\n'][..]);
        match h.highlight_line(line, ss) {
            Ok(ranges) => {
                let mut row = Vec::with_capacity(ranges.len());
                for (style, text) in ranges {
                    let clean = text.trim_end_matches(&['\r', '\n'][..]);
                    if !clean.is_empty() {
                        row.push((Rgb::from(style.foreground), clean.to_string()));
                    }
                }
                if row.is_empty() && !stripped.is_empty() {
                    row.push((default_fg(dark), stripped.to_string()));
                }
                out.push(row);
            }
            Err(_) => {
                out.push(vec![(default_fg(dark), stripped.to_string())]);
            }
        }
    }
    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}

fn default_fg(dark: bool) -> Rgb {
    if dark {
        Rgb {
            r: 226,
            g: 232,
            b: 240,
        }
    } else {
        Rgb {
            r: 36,
            g: 41,
            b: 47,
        }
    }
}

pub fn highlight_html(lang: &str, code: &str, dark: bool) -> String {
    let lines = highlight_lines(lang, code, dark);
    let mut html = String::with_capacity(code.len() * 2);
    for (idx, spans) in lines.iter().enumerate() {
        if idx > 0 {
            html.push('\n');
        }
        for (rgb, text) in spans {
            html.push_str(&format!(
                "<span style=\"color:#{:02x}{:02x}{:02x}\">",
                rgb.r, rgb.g, rgb.b
            ));
            push_html_escaped(&mut html, text);
            html.push_str("</span>");
        }
    }
    html
}

pub fn push_html_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}
