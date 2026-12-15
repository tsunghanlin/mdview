use clap::{Parser as ClapParser, ValueEnum};
use mdview::ansi::{render_document_lines, rendered_doc_to_ansi, RenderConfig};
use mdview::brain::{discover_brain_artifacts, format_relative_time};
use mdview::html::{default_vendor_dir, render_html_document, HtmlAssetMode, HtmlTheme};
use mdview::parser::parse_document;
use mdview::tui::{resolve_gui_binary, run_tui};
use serde::Serialize;
use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ColorChoice {
    Auto,
    Always,
    Never,
}

#[derive(Debug, ClapParser)]
#[command(
    name = "mdview",
    version,
    about = "Fast Linux Markdown viewer (CLI/TUI + GTK3/WebKit2 GUI) with GFM, Alerts, Mermaid, KaTeX, and Antigravity Carousel support"
)]
struct Cli {
    /// Markdown file to open (reads stdin if omitted or '-')
    file: Option<PathBuf>,

    /// Dump styled ANSI output directly to stdout instead of launching TUI pager
    #[arg(short = 'p', long = "plain")]
    plain: bool,

    /// Force interactive TUI pager mode
    #[arg(long = "tui")]
    tui: bool,

    /// Open in GTK3/WebKit2 GUI window (mdview-gui)
    #[arg(short = 'g', long = "gui")]
    gui: bool,

    /// Browse recent Antigravity brain artifacts (~/.gemini/antigravity*/brain)
    #[arg(short = 'b', long = "brain")]
    brain: bool,

    /// Export standalone offline HTML to stdout
    #[arg(long = "html")]
    html: bool,

    /// Machine IPC: render JSON payload (TOC + HTML) for mdview-gui
    #[arg(long = "render-json", hide = true)]
    render_json: bool,

    /// Machine IPC: output JSON list of Antigravity brain artifacts
    #[arg(long = "brain-json", hide = true)]
    brain_json: bool,

    /// Theme: dark, light, or sepia
    #[arg(short = 't', long = "theme", default_value = "dark")]
    theme: String,

    /// Override terminal wrap width
    #[arg(short = 'w', long = "width")]
    width: Option<usize>,

    /// Control ANSI color output in --plain mode
    #[arg(long = "color", value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,

    /// Disable ANSI colors (shorthand for --color never)
    #[arg(long = "no-color")]
    no_color: bool,
}

#[derive(Serialize)]
struct GuiRenderPayload {
    title: String,
    source_path: Option<String>,
    base_dir: String,
    toc: Vec<mdview::model::TocEntry>,
    links: Vec<mdview::model::LinkRef>,
    carousel_count: usize,
    mermaid_count: usize,
    html: String,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.brain_json {
        let items = discover_brain_artifacts(100);
        match serde_json::to_string(&items) {
            Ok(s) => {
                println!("{}", s);
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("mdview: JSON error: {}", e);
                return ExitCode::FAILURE;
            }
        }
    }

    if cli.gui {
        return launch_gui(&cli);
    }

    let html_theme = HtmlTheme::from_str(&cli.theme);
    let is_dark = html_theme.is_dark();

    // Handle --brain without an explicit file
    if cli.brain && cli.file.is_none() {
        let artifacts = discover_brain_artifacts(80);
        if cli.plain || !io::stdout().is_terminal() {
            for (idx, a) in artifacts.iter().enumerate() {
                let tag = if a.is_scratch { "scratch " } else { "artifact" };
                println!(
                    "{:>2}. [{}] {:>7}  {}  ({})",
                    idx + 1,
                    tag,
                    format_relative_time(a.modified_epoch),
                    a.title,
                    a.path
                );
            }
            return ExitCode::SUCCESS;
        }
        let (content, path) = if let Some(first) = artifacts.first() {
            let p = PathBuf::from(&first.path);
            let txt = fs::read_to_string(&p).unwrap_or_default();
            (txt, Some(p))
        } else {
            ("# No Antigravity Brain Artifacts Found\n".to_string(), None)
        };
        return match run_tui(content, path, is_dark, true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mdview: TUI error: {}", e);
                ExitCode::FAILURE
            }
        };
    }

    // Read input from file or stdin
    let (raw_content, source_path) = match load_input(&cli.file) {
        Ok(pair) => pair,
        Err(msg) => {
            eprintln!("mdview: {}", msg);
            return ExitCode::FAILURE;
        }
    };

    if cli.render_json {
        let doc = parse_document(&raw_content, source_path);
        let html = render_html_document(&doc, html_theme, &HtmlAssetMode::GuiScheme);
        let payload = GuiRenderPayload {
            title: doc.title,
            source_path: doc.source_path.map(|p| p.to_string_lossy().to_string()),
            base_dir: doc.base_dir.to_string_lossy().to_string(),
            toc: doc.toc,
            links: doc.links,
            carousel_count: doc.carousel_count,
            mermaid_count: doc.mermaid_count,
            html,
        };
        match serde_json::to_string(&payload) {
            Ok(json) => {
                println!("{}", json);
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("mdview: JSON serialization failed: {}", e);
                return ExitCode::FAILURE;
            }
        }
    }

    if cli.html {
        let doc = parse_document(&raw_content, source_path);
        let assets = HtmlAssetMode::StandaloneFile {
            vendor_dir: default_vendor_dir(),
        };
        print!("{}", render_html_document(&doc, html_theme, &assets));
        return ExitCode::SUCCESS;
    }

    let stdin_is_tty = io::stdin().is_terminal();
    let stdout_is_tty = io::stdout().is_terminal();
    let use_tui = if cli.plain {
        false
    } else if cli.tui {
        true
    } else {
        // Hybrid default: interactive TUI when user runs `mdview file.md` in a real TTY;
        // dump styled ANSI cleanly when piped in or piped out.
        stdout_is_tty && stdin_is_tty && source_path.is_some()
    };

    if use_tui {
        match run_tui(raw_content, source_path, is_dark, cli.brain) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mdview: TUI error: {}", e);
                ExitCode::FAILURE
            }
        }
    } else {
        let doc = parse_document(&raw_content, source_path);
        let width = cli.width.unwrap_or_else(|| {
            crossterm::terminal::size()
                .map(|(w, _)| (w as usize).saturating_sub(1).clamp(40, 120))
                .unwrap_or(100)
        });
        let use_color = if cli.no_color || std::env::var_os("NO_COLOR").is_some() {
            false
        } else {
            match cli.color {
                ColorChoice::Always => true,
                ColorChoice::Never => false,
                ColorChoice::Auto => stdout_is_tty,
            }
        };
        let cfg = RenderConfig {
            width,
            dark: is_dark,
            carousel_slides: &[],
            expand_all_carousels: true,
        };
        let rendered = render_document_lines(&doc, &cfg);
        print!("{}", rendered_doc_to_ansi(&rendered, use_color));
        ExitCode::SUCCESS
    }
}

fn load_input(file: &Option<PathBuf>) -> Result<(String, Option<PathBuf>), String> {
    match file {
        Some(p) if p.to_string_lossy() != "-" => {
            let abs = p.canonicalize().unwrap_or_else(|_| p.clone());
            let content = fs::read_to_string(&abs)
                .map_err(|e| format!("cannot read '{}': {}", abs.display(), e))?;
            Ok((content, Some(abs)))
        }
        _ => {
            if io::stdin().is_terminal() {
                return Err(
                    "no input file provided. Usage: mdview <file.md> | mdview --brain | cat doc.md | mdview"
                        .to_string(),
                );
            }
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("failed to read stdin: {}", e))?;
            Ok((buf, None))
        }
    }
}

fn launch_gui(cli: &Cli) -> ExitCode {
    let gui_bin = resolve_gui_binary();
    let mut cmd = Command::new(&gui_bin);
    cmd.arg("--theme").arg(&cli.theme);
    if cli.brain {
        cmd.arg("--brain");
    }

    if let Some(ref f) = cli.file {
        if f.to_string_lossy() != "-" {
            cmd.arg(f);
        }
    } else if !io::stdin().is_terminal() {
        let mut buf = String::new();
        if io::stdin().read_to_string(&mut buf).is_ok() {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            let dir = PathBuf::from(home).join("scratch/tmp");
            let _ = fs::create_dir_all(&dir);
            let tmp = dir.join("mdview_stdin.md");
            if fs::write(&tmp, &buf).is_ok() {
                cmd.arg(&tmp);
            }
        }
    }

    match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mdview: failed to launch GUI ({}): {}", gui_bin, e);
            ExitCode::FAILURE
        }
    }
}
