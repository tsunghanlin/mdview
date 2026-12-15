# mdview / mdview-gui

Fast native Linux Markdown viewer (CLI + interactive TUI + GTK3/WebKit2 GUI + GtkSourceView 4 source peek) powered by a single Rust AST engine with full GFM, GitHub Alerts, offline Mermaid & KaTeX, and Antigravity Markdown dialect support.

## Features

- **Full GFM**: Automatic heading anchors (Unicode-aware), tables (with exact `unicode-width` alignment and wrapping in CLI/TUI), task lists, strikethrough, footnotes, and syntax highlighting (`syntect`).
- **GitHub Alerts**: `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, and `[!CAUTION]` (both multi-line and single-line forms).
- **Antigravity Carousels**: ```` ````carousel ```` + `<!-- slide -->` with images and nested fenced code blocks (interactive slide deck in GUI, `[` / `]` switching in TUI, expanded in `--plain`).
- **100% Offline Mermaid & KaTeX**: Bundled `mermaid@11.4.1` and `katex@0.16.21` with local `woff2` math fonts served over a custom `mdview-asset://` scheme (zero network requests). CLI/TUI includes ASCII/Unicode box-drawing rendering for `flowchart`, `sequenceDiagram`, and `stateDiagram`, plus currency-safe inline math parsing (`$100..$200` is not misparsed as math).
- **`file:///` Links & Line Ranges (`#L123-L145`)**:
  - In-document links to source files open a **Source Peek** preview highlighting the target line range; `.md` links navigate in-place with `Alt+←` / `Alt+→` history.
  - Standalone **`mdview-gui --peek`** mode opens any source or config file directly in a fast GTK3 + **GtkSourceView 4** window (bypassing WebKit2 startup) with syntax highlighting, shebang detection, full-width `#L10-L20` range highlighting, auto-scroll, `Ctrl+F` search, live hot-reload, and one-click external editing (`Ctrl+E`). Users can choose their preferred editor directly from the **`Edit ▾`** dropdown (saved locally in `~/.config/mdview/config.json`) or via `MDVIEW_EDITOR`, with automatic `#L` line-jump support for `gvim`, `code`, `codium`, `cursor`, `zed`, `subl`, `geany`, `kate`, and `emacs`, falling back to `xdg-open` by default.
- **Live Hot-Reload**: Watches open files in both TUI (`notify`) and GUI (`Gio.FileMonitor`), preserving scroll position on updates.
- **Antigravity Brain Browser**: `mdview --brain` or the GUI **Brain** sidebar tab lists recent artifacts under `~/.gemini/antigravity*/brain/`.

## Build & Install

### System dependencies (Ubuntu / Debian)

```bash
sudo apt install python3-gi gir1.2-gtk-3.0 gir1.2-webkit2-4.1 gir1.2-gtksource-4
```

### Build from source

```bash
./install.sh
```

`install.sh` builds the release binary, symlinks `mdview` and `mdview-gui` into `~/.local/bin/`, installs the desktop icon (`org.mdview.App.svg`) and launcher (`org.mdview.App.desktop`), and registers `mdview` as the default `text/markdown` handler.

Or manually:

```bash
cargo build --release
mkdir -p ~/.local/bin
ln -sf "$(pwd)/target/release/mdview" ~/.local/bin/mdview
ln -sf "$(pwd)/gui/mdview_gui.py" ~/.local/bin/mdview-gui
```

## Usage

```bash
# Interactive terminal TUI reader (default on TTY)
mdview doc.md

# Direct ANSI output (pipes or --plain)
mdview --plain doc.md
cat doc.md | mdview

# Launch GTK3 / WebKit2 desktop viewer
mdview-gui doc.md
mdview --gui doc.md

# Standalone syntax-highlighted Source Peek with line range jump
mdview-gui --peek "file:///path/to/file.py#L10-L25"
mdview-gui --peek src/main.rs --line 10 --end-line 25

# Browse recent Antigravity Brain artifacts
mdview --brain
mdview-gui --brain

# Export standalone offline HTML
mdview --html doc.md > doc.html
```

## TUI Keybindings

| Key | Action |
| :--- | :--- |
| `j` / `k` / `Space` / `PgUp` / `PgDn` / `0` / `G` | Scroll |
| `t` / `Tab` | Toggle outline sidebar / switch focus |
| `/` + `n` / `N` | Incremental search & jump |
| `[` / `]` or `←` / `→` | Switch carousel slide |
| `l` | Open link / image picker (in-place `.md` navigation, `Backspace` to go back) |
| `b` | Open Antigravity Brain artifact picker |
| `g` | Open current file in `mdview-gui` |
| `d` | Toggle dark / light theme |
| `r` | Reload file |
| `?` / `q` | Help / Quit |

## Project Layout

- `src/`: Rust core (`parser.rs`, `model.rs`, `highlight.rs`, `mermaid_ascii.rs`, `html.rs`, `ansi.rs`, `tui.rs`, `brain.rs`, `main.rs`)
- `gui/mdview_gui.py`: GTK3 + WebKit2 4.1 Markdown viewer and GtkSourceView 4 standalone `--peek` source viewer
- `assets/`: Application SVG icon, Freedesktop `.desktop` entry (`org.mdview.App.desktop`), and offline vendored JS/CSS/fonts (`mermaid@11.4.1`, `katex@0.16.21`)
- `install.sh`: Build & user-space installer (CLI/GUI symlinks, hicolor icon, desktop launcher, MIME association)
- `tests/`: Integration tests and Markdown fixture

## Third-Party Assets

- [Mermaid](https://mermaid.js.org/) (`assets/vendor/mermaid.min.js`) — MIT License
- [KaTeX](https://katex.org/) (`assets/vendor/katex/`) — MIT License

## Credits

Designed and implemented with Google Antigravity powered by **Gemini 4 Neon**.
