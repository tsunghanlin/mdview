use crate::ansi::{render_document_lines, RenderConfig, RenderedDoc, RenderedLine};
use crate::brain::{discover_brain_artifacts, format_relative_time, BrainArtifact};
use crate::model::{Document, LinkKind};
use crate::parser::parse_document;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style as RStyle};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};
use ratatui::Terminal;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Help,
    Links,
    Brain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Doc,
    Toc,
}

struct TuiState {
    doc: Document,
    raw_content: String,
    rendered: RenderedDoc,
    render_width: usize,
    dark: bool,
    scroll: usize,
    viewport_height: usize,
    show_toc: bool,
    focus: Focus,
    toc_state: ListState,
    carousel_slides: Vec<usize>,
    // Search
    searching: bool,
    search_query: String,
    search_matches: Vec<usize>,
    search_idx: usize,
    // Modals
    modal: Modal,
    link_state: ListState,
    brain_items: Vec<BrainArtifact>,
    brain_state: ListState,
    // Navigation history
    history: Vec<(PathBuf, usize)>,
    // Live reload
    watcher: Option<RecommendedWatcher>,
    reload_rx: Option<Receiver<()>>,
    last_reload_check: Instant,
    // Status toast
    status_msg: Option<(String, Instant)>,
    // Pending 'g' for vim 'gg' vs single 'g' (use 'G' bottom, '0'/Home top, 'g' GUI!)
}

impl TuiState {
    fn new(raw_content: String, source_path: Option<PathBuf>, dark: bool, open_brain_modal: bool) -> Self {
        let doc = parse_document(&raw_content, source_path.clone());
        let carousel_slides = vec![0; doc.carousel_count];
        let cfg = RenderConfig {
            width: 80,
            dark,
            carousel_slides: &carousel_slides,
            expand_all_carousels: false,
        };
        let rendered = render_document_lines(&doc, &cfg);
        let mut toc_state = ListState::default();
        if !doc.toc.is_empty() {
            toc_state.select(Some(0));
        }

        let (watcher, reload_rx) = source_path
            .as_deref()
            .and_then(setup_watcher)
            .map(|(w, r)| (Some(w), Some(r)))
            .unwrap_or((None, None));

        let mut st = Self {
            doc,
            raw_content,
            rendered,
            render_width: 80,
            dark,
            scroll: 0,
            viewport_height: 24,
            show_toc: false,
            focus: Focus::Doc,
            toc_state,
            carousel_slides,
            searching: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_idx: 0,
            modal: Modal::None,
            link_state: ListState::default(),
            brain_items: Vec::new(),
            brain_state: ListState::default(),
            history: Vec::new(),
            watcher,
            reload_rx,
            last_reload_check: Instant::now(),
            status_msg: None,
        };

        if open_brain_modal {
            st.open_brain_picker();
        }
        st
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = Some((msg.into(), Instant::now()));
    }

    fn rerender(&mut self, width: usize) {
        let w = width.max(24);
        self.render_width = w;
        let cfg = RenderConfig {
            width: w,
            dark: self.dark,
            carousel_slides: &self.carousel_slides,
            expand_all_carousels: false,
        };
        self.rendered = render_document_lines(&self.doc, &cfg);
        let max_scroll = self.max_scroll();
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        self.recompute_search();
    }

    fn max_scroll(&self) -> usize {
        self.rendered
            .lines
            .len()
            .saturating_sub(self.viewport_height.max(1))
    }

    fn load_file(&mut self, path: PathBuf, push_history: bool) {
        match fs::read_to_string(&path) {
            Ok(content) => {
                if push_history {
                    if let Some(cur) = self.doc.source_path.clone() {
                        self.history.push((cur, self.scroll));
                    }
                }
                let abs = path.canonicalize().unwrap_or(path);
                self.raw_content = content;
                self.doc = parse_document(&self.raw_content, Some(abs.clone()));
                self.carousel_slides = vec![0; self.doc.carousel_count];
                self.scroll = 0;
                self.toc_state.select(if self.doc.toc.is_empty() { None } else { Some(0) });
                let (w, r) = setup_watcher(&abs)
                    .map(|(w, r)| (Some(w), Some(r)))
                    .unwrap_or((None, None));
                self.watcher = w;
                self.reload_rx = r;
                let rw = self.render_width;
                self.rerender(rw);
                self.set_status(format!(
                    "Opened {}",
                    abs.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| abs.display().to_string())
                ));
            }
            Err(e) => {
                self.set_status(format!("Failed to open {}: {}", path.display(), e));
            }
        }
    }

    fn reload_current(&mut self) {
        let Some(path) = self.doc.source_path.clone() else {
            return;
        };
        if let Ok(content) = fs::read_to_string(&path) {
            if content == self.raw_content {
                return;
            }
            self.raw_content = content;
            self.doc = parse_document(&self.raw_content, Some(path));
            self.carousel_slides.resize(self.doc.carousel_count, 0);
            let rw = self.render_width;
            self.rerender(rw);
            self.set_status("Reloaded (file updated)");
        }
    }

    fn recompute_search(&mut self) {
        self.search_matches.clear();
        if self.search_query.is_empty() {
            self.search_idx = 0;
            return;
        }
        let needle = self.search_query.to_ascii_lowercase();
        for (idx, line) in self.rendered.lines.iter().enumerate() {
            if line.plain_text.to_ascii_lowercase().contains(&needle) {
                self.search_matches.push(idx);
            }
        }
        if self.search_idx >= self.search_matches.len() {
            self.search_idx = 0;
        }
    }

    fn jump_search(&mut self, forward: bool) {
        if self.search_matches.is_empty() {
            self.set_status(format!("No matches for '{}'", self.search_query));
            return;
        }
        if forward {
            self.search_idx = (self.search_idx + 1) % self.search_matches.len();
        } else {
            self.search_idx =
                (self.search_idx + self.search_matches.len() - 1) % self.search_matches.len();
        }
        let target = self.search_matches[self.search_idx];
        self.scroll = target.saturating_sub(3).min(self.max_scroll());
    }

    fn cycle_carousel(&mut self, delta: isize) {
        if self.doc.carousel_count == 0 {
            self.set_status("No carousel blocks in document");
            return;
        }
        // Pick first carousel visible in viewport, else carousel 0
        let end = (self.scroll + self.viewport_height).min(self.rendered.lines.len());
        let target_idx = self.rendered.lines[self.scroll..end]
            .iter()
            .find_map(|l| l.carousel_idx)
            .unwrap_or(0);

        if let Some(cur) = self.carousel_slides.get_mut(target_idx) {
            // Find total slides for this carousel
            let total = find_carousel_slide_count(&self.doc.blocks, target_idx).max(1);
            let next = ((*cur as isize + delta).rem_euclid(total as isize)) as usize;
            *cur = next;
            let rw = self.render_width;
            self.rerender(rw);
            self.set_status(format!(
                "Carousel #{} → Slide {}/{}",
                target_idx + 1,
                next + 1,
                total
            ));
        }
    }

    fn open_brain_picker(&mut self) {
        self.brain_items = discover_brain_artifacts(80);
        self.brain_state.select(if self.brain_items.is_empty() {
            None
        } else {
            Some(0)
        });
        self.modal = Modal::Brain;
    }

    fn open_gui(&mut self) {
        let target = if let Some(ref path) = self.doc.source_path {
            path.clone()
        } else {
            // Dump stdin content to ~/scratch/tmp/mdview_stdin.md
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            let dir = PathBuf::from(home).join("scratch/tmp");
            let _ = fs::create_dir_all(&dir);
            let tmp = dir.join("mdview_stdin.md");
            if fs::write(&tmp, &self.raw_content).is_err() {
                self.set_status("Failed to write temp file for GUI");
                return;
            }
            tmp
        };

        let gui_bin = resolve_gui_binary();
        match Command::new(&gui_bin)
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => self.set_status(format!("Launched GUI ({})", target.display())),
            Err(e) => self.set_status(format!("GUI launch failed ({}): {}", gui_bin, e)),
        }
    }
}

pub fn resolve_gui_binary() -> String {
    if let Ok(exe) = std::env::current_exe() {
        let real = exe.canonicalize().unwrap_or(exe);
        for anc in real.ancestors() {
            let py = anc.join("gui/mdview_gui.py");
            if py.is_file() {
                return py.to_string_lossy().to_string();
            }
        }
    }
    "mdview-gui".to_string()
}

fn find_carousel_slide_count(blocks: &[crate::model::Block], target: usize) -> usize {
    for b in blocks {
        match b {
            crate::model::Block::Carousel { index, slides } if *index == target => {
                return slides.len();
            }
            crate::model::Block::Alert { blocks, .. }
            | crate::model::Block::BlockQuote { blocks }
            | crate::model::Block::Details { blocks, .. }
            | crate::model::Block::FootnoteDef { blocks, .. } => {
                let n = find_carousel_slide_count(blocks, target);
                if n > 0 {
                    return n;
                }
            }
            _ => {}
        }
    }
    0
}

fn setup_watcher(path: &Path) -> Option<(RecommendedWatcher, Receiver<()>)> {
    let parent = path.parent()?.to_path_buf();
    let target_name = path.file_name()?.to_os_string();
    let (tx, rx) = mpsc::channel();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let relevant = matches!(
                ev.kind,
                EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
            );
            if relevant
                && ev
                    .paths
                    .iter()
                    .any(|p| p.file_name() == Some(target_name.as_os_str()))
            {
                let _ = tx.send(());
            }
        }
    })
    .ok()?;

    watcher.watch(&parent, RecursiveMode::NonRecursive).ok()?;
    Some((watcher, rx))
}

pub fn run_tui(
    raw_content: String,
    source_path: Option<PathBuf>,
    dark: bool,
    open_brain_modal: bool,
) -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = run_tui_loop(&mut terminal, raw_content, source_path, dark, open_brain_modal);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    res
}

fn run_tui_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    raw_content: String,
    source_path: Option<PathBuf>,
    dark: bool,
    open_brain_modal: bool,
) -> io::Result<()> {
    let mut state = TuiState::new(raw_content, source_path, dark, open_brain_modal);

    // Auto-enable TOC if terminal is wide and document has >= 3 headings
    if let Ok(sz) = terminal.size() {
        if sz.width >= 115 && state.doc.toc.len() >= 3 {
            state.show_toc = true;
        }
    }

    loop {
        // Check live-reload channel (debounced)
        if let Some(ref rx) = state.reload_rx {
            let mut dirty = false;
            while rx.try_recv().is_ok() {
                dirty = true;
            }
            if dirty && state.last_reload_check.elapsed() >= Duration::from_millis(120) {
                state.last_reload_check = Instant::now();
                state.reload_current();
            }
        }

        // Expire status toast after 3.5s
        if let Some((_, ts)) = state.status_msg {
            if ts.elapsed() > Duration::from_secs(3) {
                state.status_msg = None;
            }
        }

        terminal.draw(|f| draw_ui(f, &mut state))?;

        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if handle_key(&mut state, key.code, key.modifiers) {
                        break;
                    }
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown => {
                        state.scroll = (state.scroll + 3).min(state.max_scroll());
                    }
                    MouseEventKind::ScrollUp => {
                        state.scroll = state.scroll.saturating_sub(3);
                    }
                    _ => {}
                },
                Event::Resize(_, _) => {
                    // Draw loop will detect new doc pane width and rerender
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn handle_key(state: &mut TuiState, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        return true;
    }

    // Search input mode
    if state.searching {
        match code {
            KeyCode::Esc => {
                state.searching = false;
                state.search_query.clear();
                state.search_matches.clear();
            }
            KeyCode::Enter => {
                state.searching = false;
                state.recompute_search();
                if let Some(&line) = state.search_matches.first() {
                    state.search_idx = 0;
                    state.scroll = line.saturating_sub(3).min(state.max_scroll());
                } else if !state.search_query.is_empty() {
                    state.set_status(format!("No matches for '{}'", state.search_query));
                }
            }
            KeyCode::Backspace => {
                state.search_query.pop();
                state.recompute_search();
            }
            KeyCode::Char(c) => {
                state.search_query.push(c);
                state.recompute_search();
                if let Some(&line) = state.search_matches.first() {
                    state.search_idx = 0;
                    state.scroll = line.saturating_sub(3).min(state.max_scroll());
                }
            }
            _ => {}
        }
        return false;
    }

    // Active modal handling
    match state.modal {
        Modal::Help => {
            if matches!(code, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter)
            {
                state.modal = Modal::None;
            }
            return false;
        }
        Modal::Links => {
            match code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('l') => {
                    state.modal = Modal::None;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    move_list_selection(&mut state.link_state, state.doc.links.len(), 1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    move_list_selection(&mut state.link_state, state.doc.links.len(), -1);
                }
                KeyCode::Enter => {
                    if let Some(idx) = state.link_state.selected() {
                        if let Some(link) = state.doc.links.get(idx).cloned() {
                            state.modal = Modal::None;
                            activate_link(state, &link.url, &link.kind);
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        Modal::Brain => {
            match code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('b') => {
                    state.modal = Modal::None;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    move_list_selection(&mut state.brain_state, state.brain_items.len(), 1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    move_list_selection(&mut state.brain_state, state.brain_items.len(), -1);
                }
                KeyCode::Enter => {
                    if let Some(idx) = state.brain_state.selected() {
                        if let Some(art) = state.brain_items.get(idx).cloned() {
                            state.modal = Modal::None;
                            state.load_file(PathBuf::from(art.path), true);
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        Modal::None => {}
    }

    // TOC sidebar focused
    if state.focus == Focus::Toc && state.show_toc {
        match code {
            KeyCode::Tab | KeyCode::Esc => state.focus = Focus::Doc,
            KeyCode::Char('q') => return true,
            KeyCode::Char('j') | KeyCode::Down => {
                move_list_selection(&mut state.toc_state, state.doc.toc.len(), 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                move_list_selection(&mut state.toc_state, state.doc.toc.len(), -1);
            }
            KeyCode::Enter => {
                if let Some(idx) = state.toc_state.selected() {
                    if let Some(entry) = state.doc.toc.get(idx) {
                        if let Some(&line_no) = state.rendered.anchor_lines.get(&entry.id) {
                            state.scroll = line_no.min(state.max_scroll());
                            state.focus = Focus::Doc;
                        }
                    }
                }
            }
            KeyCode::Char('t') => {
                state.show_toc = false;
                state.focus = Focus::Doc;
            }
            _ => {}
        }
        return false;
    }

    // Normal document reading mode
    let page = state.viewport_height.saturating_sub(2).max(5);
    match code {
        KeyCode::Char('q') | KeyCode::Esc => return true,
        KeyCode::Char('j') | KeyCode::Down => {
            state.scroll = (state.scroll + 1).min(state.max_scroll());
        }
        KeyCode::Char('k') | KeyCode::Up => {
            state.scroll = state.scroll.saturating_sub(1);
        }
        KeyCode::Char(' ') | KeyCode::PageDown => {
            state.scroll = (state.scroll + page).min(state.max_scroll());
        }
        KeyCode::PageUp => {
            state.scroll = state.scroll.saturating_sub(page);
        }
        KeyCode::Char('d') if mods.contains(KeyModifiers::CONTROL) => {
            state.scroll = (state.scroll + page / 2).min(state.max_scroll());
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            state.scroll = state.scroll.saturating_sub(page / 2);
        }
        KeyCode::Home | KeyCode::Char('0') => {
            state.scroll = 0;
        }
        KeyCode::End | KeyCode::Char('G') => {
            state.scroll = state.max_scroll();
        }
        KeyCode::Char('t') => {
            state.show_toc = !state.show_toc;
            if !state.show_toc {
                state.focus = Focus::Doc;
            }
        }
        KeyCode::Tab => {
            if state.show_toc && !state.doc.toc.is_empty() {
                state.focus = if state.focus == Focus::Doc {
                    Focus::Toc
                } else {
                    Focus::Doc
                };
            }
        }
        KeyCode::Char('/') => {
            state.searching = true;
            state.search_query.clear();
        }
        KeyCode::Char('n') => state.jump_search(true),
        KeyCode::Char('N') => state.jump_search(false),
        KeyCode::Char('[') | KeyCode::Left => state.cycle_carousel(-1),
        KeyCode::Char(']') | KeyCode::Right => state.cycle_carousel(1),
        KeyCode::Char('l') => {
            if state.doc.links.is_empty() {
                state.set_status("No links or images in document");
            } else {
                state.link_state.select(Some(0));
                state.modal = Modal::Links;
            }
        }
        KeyCode::Char('b') => {
            state.open_brain_picker();
        }
        KeyCode::Backspace => {
            if let Some((prev_path, prev_scroll)) = state.history.pop() {
                state.load_file(prev_path, false);
                state.scroll = prev_scroll.min(state.max_scroll());
            }
        }
        KeyCode::Char('d') => {
            state.dark = !state.dark;
            let rw = state.render_width;
            state.rerender(rw);
            state.set_status(if state.dark {
                "Theme: Dark"
            } else {
                "Theme: Light"
            });
        }
        KeyCode::Char('r') => {
            state.reload_current();
        }
        KeyCode::Char('g') => {
            state.open_gui();
        }
        KeyCode::Char('?') => {
            state.modal = Modal::Help;
        }
        _ => {}
    }
    false
}

fn activate_link(state: &mut TuiState, url: &str, kind: &LinkKind) {
    match kind {
        LinkKind::MarkdownFile { path, anchor } => {
            state.load_file(PathBuf::from(path), true);
            if let Some(a) = anchor {
                if let Some(&ln) = state.rendered.anchor_lines.get(a) {
                    state.scroll = ln.min(state.max_scroll());
                }
            }
        }
        LinkKind::Anchor(id) => {
            if let Some(&ln) = state.rendered.anchor_lines.get(id) {
                state.scroll = ln.min(state.max_scroll());
            } else {
                state.set_status(format!("Anchor #{} not found", id));
            }
        }
        LinkKind::File { path, .. } | LinkKind::Image { path } => {
            let _ = Command::new("xdg-open")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            state.set_status(format!("Opened via xdg-open: {}", path));
        }
        LinkKind::External => {
            let _ = Command::new("xdg-open")
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            state.set_status(format!("Opened URL: {}", url));
        }
    }
}

fn move_list_selection(ls: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        ls.select(None);
        return;
    }
    let cur = ls.selected().unwrap_or(0) as isize;
    let next = (cur + delta).rem_euclid(len as isize) as usize;
    ls.select(Some(next));
}

fn draw_ui(f: &mut ratatui::Frame<'_>, state: &mut TuiState) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(area);

    let bg = if state.dark {
        Color::Rgb(15, 20, 25)
    } else {
        Color::Rgb(250, 251, 252)
    };
    let bar_bg = if state.dark {
        Color::Rgb(26, 33, 44)
    } else {
        Color::Rgb(230, 236, 242)
    };
    let bar_fg = if state.dark {
        Color::Rgb(226, 232, 240)
    } else {
        Color::Rgb(31, 35, 40)
    };
    let accent = if state.dark {
        Color::Rgb(88, 166, 255)
    } else {
        Color::Rgb(9, 105, 218)
    };

    // Main horizontal split (optional TOC + Doc)
    let (toc_area, doc_area) = if state.show_toc && chunks[1].width >= 70 {
        let toc_w = (chunks[1].width / 4).clamp(24, 34);
        let h = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(toc_w), Constraint::Min(30)])
            .split(chunks[1]);
        (Some(h[0]), h[1])
    } else {
        (None, chunks[1])
    };

    // Dynamic re-layout if doc pane width changed
    let content_width = doc_area.width.saturating_sub(4) as usize;
    if content_width >= 20 && content_width != state.render_width {
        state.rerender(content_width);
    }
    state.viewport_height = doc_area.height.saturating_sub(2).max(1) as usize;

    // Header bar
    let total_lines = state.rendered.lines.len().max(1);
    let pct = if state.max_scroll() == 0 {
        100
    } else {
        ((state.scroll * 100) / state.max_scroll()).min(100)
    };
    let watch_badge = if state.watcher.is_some() {
        " ● WATCH"
    } else {
        " STDIN"
    };
    let mut header_spans = vec![
        Span::styled(
            " MDVIEW ",
            RStyle::default()
                .bg(accent)
                .fg(Color::Rgb(15, 20, 25))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {} ", state.doc.title), RStyle::default().fg(bar_fg).add_modifier(Modifier::BOLD)),
        Span::styled(watch_badge, RStyle::default().fg(Color::Rgb(63, 185, 80))),
    ];
    if state.doc.carousel_count > 0 {
        header_spans.push(Span::styled(
            format!("  ▣×{}", state.doc.carousel_count),
            RStyle::default().fg(accent),
        ));
    }
    if state.doc.mermaid_count > 0 {
        header_spans.push(Span::styled(
            format!("  ◆×{}", state.doc.mermaid_count),
            RStyle::default().fg(Color::Rgb(163, 113, 247)),
        ));
    }
    let right_info = format!(
        " L {}/{} ({}%) ",
        (state.scroll + 1).min(total_lines),
        total_lines,
        pct
    );
    let hdr_block = Paragraph::new(Line::from(header_spans))
        .style(RStyle::default().bg(bar_bg).fg(bar_fg));
    f.render_widget(hdr_block, chunks[0]);
    let right_w = right_info.len() as u16;
    if chunks[0].width > right_w + 10 {
        let r_rect = Rect::new(chunks[0].x + chunks[0].width - right_w, chunks[0].y, right_w, 1);
        f.render_widget(
            Paragraph::new(right_info).style(RStyle::default().bg(bar_bg).fg(bar_fg)),
            r_rect,
        );
    }

    // TOC sidebar
    if let Some(t_rect) = toc_area {
        let border_col = if state.focus == Focus::Toc {
            accent
        } else {
            Color::Rgb(68, 79, 96)
        };
        let items: Vec<ListItem<'_>> = state
            .doc
            .toc
            .iter()
            .map(|e| {
                let indent = "  ".repeat(e.level.saturating_sub(1) as usize);
                ListItem::new(format!("{}{}", indent, e.title))
            })
            .collect();
        let toc_list = List::new(items)
            .block(
                Block::default()
                    .title(" Outline (Tab) ")
                    .borders(Borders::ALL)
                    .border_style(RStyle::default().fg(border_col))
                    .style(RStyle::default().bg(bg).fg(bar_fg)),
            )
            .highlight_style(
                RStyle::default()
                    .bg(accent)
                    .fg(Color::Rgb(15, 20, 25))
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(toc_list, t_rect, &mut state.toc_state);
    }

    // Document viewport
    let inner_h = state.viewport_height;
    let start = state.scroll.min(state.rendered.lines.len());
    let end = (start + inner_h).min(state.rendered.lines.len());
    let query_lower = state.search_query.to_ascii_lowercase();

    let visible_lines: Vec<Line<'_>> = state.rendered.lines[start..end]
        .iter()
        .map(|rl| rendered_line_to_ratatui(rl, &query_lower))
        .collect();

    let doc_border = if state.focus == Focus::Doc {
        Color::Rgb(68, 79, 96)
    } else {
        Color::Rgb(45, 55, 68)
    };
    let doc_widget = Paragraph::new(visible_lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(RStyle::default().fg(doc_border))
            .style(RStyle::default().bg(bg)),
    );
    f.render_widget(doc_widget, doc_area);

    // Scrollbar
    let mut sb_state = ScrollbarState::new(state.max_scroll().max(1)).position(state.scroll);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight),
        doc_area,
        &mut sb_state,
    );

    // Footer bar
    let footer_text = if state.searching {
        format!(
            " /{}█   ({} matches — Enter to jump, Esc to cancel)",
            state.search_query,
            state.search_matches.len()
        )
    } else if let Some((ref msg, _)) = state.status_msg {
        format!(" {} ", msg)
    } else if !state.search_query.is_empty() && !state.search_matches.is_empty() {
        format!(
            " Search '{}': {}/{} (n/N next/prev, / new) | t:TOC l:Links b:Brain g:GUI ?:Help q:Quit",
            state.search_query,
            state.search_idx + 1,
            state.search_matches.len()
        )
    } else {
        " j/k:Scroll  t:TOC  /:Search  [/]:Carousel  l:Links  b:Brain  g:GUI  d:Theme  ?:Help  q:Quit".to_string()
    };
    f.render_widget(
        Paragraph::new(footer_text).style(RStyle::default().bg(bar_bg).fg(bar_fg)),
        chunks[2],
    );

    // Overlays / Modals
    match state.modal {
        Modal::Help => draw_help_modal(f, area, bg, bar_fg, accent),
        Modal::Links => draw_links_modal(f, area, state, bg, bar_fg, accent),
        Modal::Brain => draw_brain_modal(f, area, state, bg, bar_fg, accent),
        Modal::None => {}
    }
}

fn rendered_line_to_ratatui<'a>(rl: &'a RenderedLine, query_lower: &str) -> Line<'a> {
    let mut out_spans: Vec<Span<'a>> = Vec::with_capacity(rl.spans.len());
    for sp in &rl.spans {
        let mut st = RStyle::default();
        if let Some(fg) = sp.style.fg {
            st = st.fg(Color::Rgb(fg.r, fg.g, fg.b));
        }
        if let Some(bg) = sp.style.bg {
            st = st.bg(Color::Rgb(bg.r, bg.g, bg.b));
        }
        let mut mods = Modifier::empty();
        if sp.style.bold {
            mods |= Modifier::BOLD;
        }
        if sp.style.italic {
            mods |= Modifier::ITALIC;
        }
        if sp.style.underline {
            mods |= Modifier::UNDERLINED;
        }
        if sp.style.dim {
            mods |= Modifier::DIM;
        }
        if sp.style.strikethrough {
            mods |= Modifier::CROSSED_OUT;
        }
        st = st.add_modifier(mods);

        if !query_lower.is_empty() {
            let lower = sp.text.to_ascii_lowercase();
            if lower.contains(query_lower) && lower.len() == sp.text.len() {
                let mut last = 0;
                for (pos, _) in lower.match_indices(query_lower) {
                    if pos > last {
                        out_spans.push(Span::styled(sp.text[last..pos].to_string(), st));
                    }
                    out_spans.push(Span::styled(
                        sp.text[pos..pos + query_lower.len()].to_string(),
                        RStyle::default()
                            .bg(Color::Rgb(234, 179, 8))
                            .fg(Color::Rgb(15, 20, 25))
                            .add_modifier(Modifier::BOLD),
                    ));
                    last = pos + query_lower.len();
                }
                if last < sp.text.len() {
                    out_spans.push(Span::styled(sp.text[last..].to_string(), st));
                }
                continue;
            }
        }
        out_spans.push(Span::styled(sp.text.as_str(), st));
    }
    Line::from(out_spans)
}

fn centered_rect(pct_x: u16, pct_y: u16, r: Rect) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - pct_y) / 2),
            Constraint::Percentage(pct_y),
            Constraint::Percentage((100 - pct_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - pct_x) / 2),
            Constraint::Percentage(pct_x),
            Constraint::Percentage((100 - pct_x) / 2),
        ])
        .split(v[1])[1]
}

fn draw_help_modal(f: &mut ratatui::Frame<'_>, area: Rect, bg: Color, fg: Color, accent: Color) {
    let rect = centered_rect(64, 64, area);
    f.render_widget(Clear, rect);
    let help_lines = vec![
        Line::from(Span::styled("Navigation", RStyle::default().fg(accent).add_modifier(Modifier::BOLD))),
        Line::from("  j / k / ↑ / ↓         Scroll one line"),
        Line::from("  Space / PgDn / PgUp   Scroll page"),
        Line::from("  Ctrl+d / Ctrl+u       Scroll half page"),
        Line::from("  0 / Home / G / End    Top / Bottom"),
        Line::from("  Backspace             Go back to previous Markdown file"),
        Line::from(""),
        Line::from(Span::styled("Features", RStyle::default().fg(accent).add_modifier(Modifier::BOLD))),
        Line::from("  t / Tab               Toggle Outline TOC / Switch focus"),
        Line::from("  /  then  n / N        Search text / Next & Prev match"),
        Line::from("  [ / ]  or  ← / →      Switch active Carousel slide"),
        Line::from("  l                     Open Links & Images navigator"),
        Line::from("  b                     Open Antigravity Brain artifact picker"),
        Line::from("  g                     Launch GTK3/WebKit2 GUI (full Mermaid/Images)"),
        Line::from("  d                     Toggle Dark / Light theme"),
        Line::from("  r                     Force reload file (auto-watches by default)"),
        Line::from("  q / Esc               Quit"),
    ];
    let p = Paragraph::new(help_lines).block(
        Block::default()
            .title(" mdview Keybindings (Esc to close) ")
            .borders(Borders::ALL)
            .border_style(RStyle::default().fg(accent))
            .style(RStyle::default().bg(bg).fg(fg)),
    );
    f.render_widget(p, rect);
}

fn draw_links_modal(
    f: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut TuiState,
    bg: Color,
    fg: Color,
    accent: Color,
) {
    let rect = centered_rect(80, 70, area);
    f.render_widget(Clear, rect);
    let items: Vec<ListItem<'_>> = state
        .doc
        .links
        .iter()
        .map(|l| {
            let tag = match &l.kind {
                LinkKind::MarkdownFile { .. } => "[MD]  ",
                LinkKind::File { line_start: Some(ls), .. } => {
                    return ListItem::new(format!("[FILE:L{}] {}  →  {}", ls, l.label, l.url));
                }
                LinkKind::File { .. } => "[FILE]",
                LinkKind::Image { .. } => "[IMG] ",
                LinkKind::Anchor(_) => "[#]   ",
                LinkKind::External => "[WEB] ",
            };
            ListItem::new(format!("{} {}  →  {}", tag, l.label, l.url))
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .title(" Links & Images (Enter to open, Esc to close) ")
                .borders(Borders::ALL)
                .border_style(RStyle::default().fg(accent))
                .style(RStyle::default().bg(bg).fg(fg)),
        )
        .highlight_style(
            RStyle::default()
                .bg(accent)
                .fg(Color::Rgb(15, 20, 25))
                .add_modifier(Modifier::BOLD),
        );
    f.render_stateful_widget(list, rect, &mut state.link_state);
}

fn draw_brain_modal(
    f: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut TuiState,
    bg: Color,
    fg: Color,
    accent: Color,
) {
    let rect = centered_rect(84, 74, area);
    f.render_widget(Clear, rect);
    let items: Vec<ListItem<'_>> = if state.brain_items.is_empty() {
        vec![ListItem::new("No Antigravity brain .md artifacts found.")]
    } else {
        state
            .brain_items
            .iter()
            .map(|a| {
                let tag = if a.is_scratch { "[scratch]" } else { "[artifact]" };
                let age = format_relative_time(a.modified_epoch);
                ListItem::new(format!(
                    "{:<10} {:>8}  {}  ({})",
                    tag, age, a.title, a.filename
                ))
            })
            .collect()
    };
    let list = List::new(items)
        .block(
            Block::default()
                .title(" Antigravity Brain Artifacts (Enter to open, Esc to close) ")
                .borders(Borders::ALL)
                .border_style(RStyle::default().fg(accent))
                .style(RStyle::default().bg(bg).fg(fg)),
        )
        .highlight_style(
            RStyle::default()
                .bg(accent)
                .fg(Color::Rgb(15, 20, 25))
                .add_modifier(Modifier::BOLD),
        );
    f.render_stateful_widget(list, rect, &mut state.brain_state);
}
