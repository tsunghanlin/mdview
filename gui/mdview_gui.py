#!/usr/bin/env python3
"""
mdview-gui — Native Linux GTK3 + WebKit2 4.1 Markdown Viewer
Powered by the Rust `mdview` core engine for single-AST parity with the CLI/TUI.
Supports full GFM, GitHub Alerts, Antigravity Carousels, offline Mermaid & KaTeX,
live file watching, TOC sync, Source Peek for file://#L123-L145 links, and
Antigravity brain artifact browsing.
"""
import argparse
import html as html_lib
import json
import mimetypes
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import quote, unquote, urlparse

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gdk, Gio, GLib, Gtk, Pango, WebKit2

try:
    gi.require_version("GtkSource", "4")
    from gi.repository import GtkSource

    HAS_GTKSOURCE = True
except Exception:
    GtkSource = None
    HAS_GTKSOURCE = False


PROJECT_ROOT = Path(__file__).resolve().parent.parent
VENDOR_DIR = PROJECT_ROOT / "assets" / "vendor"
CONFIG_PATH = Path.home() / ".config" / "mdview" / "config.json"


def find_mdview_bin() -> str:
    candidates = [
        PROJECT_ROOT / "target" / "release" / "mdview",
        PROJECT_ROOT / "target" / "debug" / "mdview",
        Path.home() / ".local" / "bin" / "mdview",
    ]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return str(c)
    return "mdview"


MDVIEW_BIN = find_mdview_bin()


def load_config() -> dict:
    try:
        if CONFIG_PATH.is_file():
            return json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    except Exception:
        pass
    return {"theme": "dark", "zoom": 1.0, "sidebar_visible": True, "sidebar_width": 270}


def save_config(cfg: dict) -> None:
    try:
        CONFIG_PATH.parent.mkdir(parents=True, exist_ok=True)
        CONFIG_PATH.write_text(json.dumps(cfg, indent=2), encoding="utf-8")
    except Exception:
        pass


def format_relative_age(epoch: int) -> str:
    diff = max(0, int(time.time()) - int(epoch))
    if diff < 60:
        return f"{diff}s ago"
    if diff < 3600:
        return f"{diff // 60}m ago"
    if diff < 86400:
        return f"{diff // 3600}h ago"
    return f"{diff // 86400}d ago"


def guess_mime(path: Path) -> str:
    ext = path.suffix.lower()
    overrides = {
        ".js": "application/javascript; charset=utf-8",
        ".css": "text/css; charset=utf-8",
        ".woff2": "font/woff2",
        ".woff": "font/woff",
        ".ttf": "font/ttf",
        ".svg": "image/svg+xml",
        ".png": "image/png",
        ".jpg": "image/jpeg",
        ".jpeg": "image/jpeg",
        ".webp": "image/webp",
        ".gif": "image/gif",
        ".mp4": "video/mp4",
        ".webm": "video/webm",
    }
    if ext in overrides:
        return overrides[ext]
    mime, _ = mimetypes.guess_type(str(path))
    return mime or "application/octet-stream"


def register_custom_schemes() -> WebKit2.WebContext:
    ctx = WebKit2.WebContext.get_default()
    sec = ctx.get_security_manager()
    for scheme in ("mdview-asset", "mdview-local"):
        try:
            sec.register_uri_scheme_as_cors_enabled(scheme)
            sec.register_uri_scheme_as_local(scheme)
            sec.register_uri_scheme_as_secure(scheme)
        except Exception:
            pass

    def handle_asset(request: WebKit2.URISchemeRequest) -> None:
        raw_path = unquote(request.get_path() or "").lstrip("/")
        target = (VENDOR_DIR / raw_path).resolve()
        try:
            if os.path.commonpath([str(VENDOR_DIR.resolve()), str(target)]) != str(
                VENDOR_DIR.resolve()
            ) or not target.is_file():
                request.finish_error(GLib.Error(f"Asset not found: {raw_path}"))
                return
            data = target.read_bytes()
            stream = Gio.MemoryInputStream.new_from_bytes(GLib.Bytes.new(data))
            request.finish(stream, len(data), guess_mime(target))
        except Exception as exc:
            request.finish_error(GLib.Error(str(exc)))

    def handle_local(request: WebKit2.URISchemeRequest) -> None:
        parsed = urlparse(request.get_uri())
        raw_path = unquote(parsed.path or "")
        target = Path(raw_path)
        try:
            if not target.is_file():
                request.finish_error(GLib.Error(f"File not found: {raw_path}"))
                return
            size = target.stat().st_size
            gfile = Gio.File.new_for_path(str(target))
            stream = gfile.read(None)
            request.finish(stream, size, guess_mime(target))
        except Exception as exc:
            request.finish_error(GLib.Error(str(exc)))

    ctx.register_uri_scheme("mdview-asset", handle_asset)
    ctx.register_uri_scheme("mdview-local", handle_local)
    return ctx


WELCOME_MARKDOWN = """# mdview — Linux Markdown Viewer

Powered by a native **Rust parser** and **GTK3 / WebKit2 4.1**, sharing a single AST with the terminal CLI/TUI (`mdview`).

> [!TIP]
> Pick a recent document from the **Brain** sidebar tab, or drag and drop any `.md` file into this window.

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| <kbd>Ctrl</kbd>+<kbd>O</kbd> | Open a local `.md` file |
| <kbd>Ctrl</kbd>+<kbd>E</kbd> | Edit current file in configured external editor |
| <kbd>Ctrl</kbd>+<kbd>B</kbd> | Toggle sidebar (Outline / Folder / Brain) |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Find in document |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>-</kbd> / <kbd>0</kbd> | Adjust / reset zoom level |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>→</kbd> | Back / Forward across `.md` navigation history |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Reload document (file changes also hot-reload automatically) |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | Print or export to PDF |
"""


class SourcePeekDialog(Gtk.Dialog):
    """Modal preview for `file:///path/to/file#L123-L145` links."""

    def __init__(
        self,
        parent: Gtk.Window,
        file_path: str,
        line_start: int | None,
        line_end: int | None,
    ) -> None:
        p = Path(file_path)
        title = p.name
        if line_start:
            title += f":L{line_start}" + (f"-L{line_end}" if line_end else "")
        super().__init__(title=f"Source Peek — {title}", transient_for=parent, flags=0)
        self.set_default_size(860, 560)
        self.file_path = file_path

        self.add_button("Copy Path", 101)
        self.add_button("Open Folder", 102)
        self.add_button("Edit", 104)
        self.add_button("Open Default App", 103)
        self.add_button("Close", Gtk.ResponseType.CLOSE)

        box = self.get_content_area()
        box.set_spacing(8)
        box.set_margin_top(10)
        box.set_margin_bottom(10)
        box.set_margin_start(12)
        box.set_margin_end(12)

        path_lbl = Gtk.Label(label=file_path)
        path_lbl.set_xalign(0)
        path_lbl.set_selectable(True)
        path_lbl.set_ellipsize(Pango.EllipsizeMode.MIDDLE)
        box.pack_start(path_lbl, False, False, 0)

        scrolled = Gtk.ScrolledWindow()
        scrolled.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.AUTOMATIC)
        scrolled.set_shadow_type(Gtk.ShadowType.IN)
        box.pack_start(scrolled, True, True, 0)

        tv = Gtk.TextView()
        tv.set_editable(False)
        tv.set_monospace(True)
        tv.set_left_margin(10)
        tv.set_right_margin(10)
        tv.set_top_margin(8)
        tv.set_bottom_margin(8)
        scrolled.add(tv)

        buf = tv.get_buffer()
        hl_tag = buf.create_tag("hl", background="#3b4d2a", foreground="#f8fafc")
        ln_tag = buf.create_tag("ln", foreground="#7d8590")

        try:
            raw = p.read_bytes()
            if b"\x00" in raw[:4096]:
                buf.set_text(f"[Binary file: {len(raw):,} bytes — click 'Open Default App' to launch]")
            else:
                lines = raw.decode("utf-8", errors="replace").splitlines()
                start_idx = max(0, (line_start - 15)) if line_start else 0
                end_idx = (
                    min(len(lines), (line_end or line_start) + 25)
                    if line_start
                    else min(len(lines), 400)
                )
                l_lo = line_start or -1
                l_hi = line_end or line_start or -1

                for idx in range(start_idx, end_idx):
                    lineno = idx + 1
                    is_hl = l_lo <= lineno <= l_hi
                    it_end = buf.get_end_iter()
                    buf.insert_with_tags(it_end, f"{lineno:>5} │ ", ln_tag)
                    it_end = buf.get_end_iter()
                    line_txt = lines[idx] + "\n"
                    if is_hl:
                        buf.insert_with_tags(it_end, line_txt, hl_tag)
                    else:
                        buf.insert(it_end, line_txt)
                if end_idx < len(lines):
                    buf.insert(
                        buf.get_end_iter(),
                        f"\n... ({len(lines) - end_idx} more lines omitted) ...\n",
                    )
        except Exception as exc:
            buf.set_text(f"Cannot read file: {exc}")

        self.show_all()

        def on_response(dlg, resp):
            if resp == 101:
                clip = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
                clip_val = file_path + (
                    f":L{line_start}" + (f"-L{line_end}" if line_end else "")
                    if line_start
                    else ""
                )
                clip.set_text(clip_val, -1)
            elif resp == 102:
                subprocess.Popen(
                    ["xdg-open", str(Path(file_path).parent)],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
            elif resp == 104:
                launch_external_editor(Path(file_path), line_start)
            elif resp == 103:
                subprocess.Popen(
                    ["xdg-open", file_path],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
            else:
                dlg.destroy()

        self.connect("response", on_response)


KNOWN_GUI_EDITORS: list[tuple[str, str]] = [
    ("gvim", "GVim (vim-gtk3)"),
    ("code", "VS Code"),
    ("codium", "VSCodium"),
    ("cursor", "Cursor"),
    ("zed", "Zed"),
    ("zeditor", "Zed"),
    ("subl", "Sublime Text"),
    ("geany", "Geany"),
    ("kate", "Kate"),
    ("emacsclient", "Emacs"),
    ("gnome-text-editor", "GNOME Text Editor"),
    ("gedit", "gedit"),
]


def detect_installed_editors() -> list[tuple[str, str]]:
    """Return installed GUI editors as [(command, label), ...]."""
    found: list[tuple[str, str]] = []
    seen_labels: set[str] = set()
    for cmd, label in KNOWN_GUI_EDITORS:
        if label in seen_labels:
            continue
        if shutil.which(cmd):
            found.append((cmd, label))
            seen_labels.add(label)
    return found


def active_editor_value(cfg: dict | None = None) -> str:
    val = os.environ.get("MDVIEW_EDITOR") or (cfg or {}).get("editor") or ""
    return str(val).strip()


def active_editor_label(cfg: dict | None = None) -> str:
    val = active_editor_value(cfg)
    if not val or val == "auto":
        return "system default"
    return val


def build_editor_command(
    file_path: Path,
    line_start: int | None = None,
    cfg: dict | None = None,
) -> list[str]:
    """Build external editor command from MDVIEW_EDITOR / config.json, defaulting to xdg-open."""
    target = str(file_path.expanduser().resolve())
    custom = active_editor_value(cfg)
    if not custom or custom == "auto":
        return ["xdg-open", target]

    if "{file}" in custom or "{line}" in custom:
        rendered = custom.replace("{file}", target).replace("{line}", str(line_start or 1))
        parts = shlex.split(rendered)
        if parts:
            parts[0] = shutil.which(parts[0]) or parts[0]
            return parts

    parts = shlex.split(custom)
    if not parts:
        return ["xdg-open", target]

    exe = shutil.which(parts[0]) or parts[0]
    rest = parts[1:]
    name = Path(parts[0]).name.lower()

    if name in ("gvim", "vim.gtk3"):
        cmd = [exe, *rest]
        if not any(a.startswith("--remote") for a in rest):
            cmd.append("--remote-tab-silent")
        if line_start:
            cmd.append(f"+{line_start}|normal! zz")
        cmd.append(target)
        return cmd

    if name in ("code", "code-insiders", "codium", "cursor"):
        if line_start:
            return [exe, *rest, "--goto", f"{target}:{line_start}"]
        return [exe, *rest, target]

    if name in ("zed", "zeditor", "subl", "sublime_text"):
        if line_start:
            return [exe, *rest, f"{target}:{line_start}"]
        return [exe, *rest, target]

    if name in ("geany", "kate"):
        if line_start:
            return [exe, *rest, "--line", str(line_start), target]
        return [exe, *rest, target]

    if name in ("emacs", "emacsclient"):
        if line_start:
            return [exe, *rest, f"+{line_start}", target]
        return [exe, *rest, target]

    return [exe, *rest, target]


def launch_external_editor(
    file_path: Path,
    line_start: int | None = None,
    cfg: dict | None = None,
) -> None:
    effective_cfg = load_config()
    if cfg and "editor" in cfg:
        effective_cfg["editor"] = cfg["editor"]
    cmd = build_editor_command(file_path, line_start=line_start, cfg=effective_cfg)
    subprocess.Popen(
        cmd,
        start_new_session=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def build_editor_split_button(
    cfg: dict,
    on_edit,
    on_editor_changed=None,
    icon_only: bool = False,
) -> tuple[Gtk.Box, Gtk.Button, Gtk.MenuButton]:
    """Create a linked [Edit | v] button with a popover to pick & persist the external editor."""
    box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
    box.get_style_context().add_class("linked")

    if icon_only:
        btn_edit = Gtk.Button.new_from_icon_name("document-edit-symbolic", Gtk.IconSize.BUTTON)
    else:
        btn_edit = Gtk.Button(label="Edit")

    def refresh_tooltip() -> None:
        btn_edit.set_tooltip_text(f"Edit in {active_editor_label(cfg)} (Ctrl+E)")

    refresh_tooltip()
    btn_edit.connect("clicked", lambda *_: on_edit())
    box.pack_start(btn_edit, False, False, 0)

    btn_menu = Gtk.MenuButton()
    btn_menu.set_image(Gtk.Image.new_from_icon_name("pan-down-symbolic", Gtk.IconSize.MENU))
    btn_menu.set_tooltip_text("Choose external editor")

    popover = Gtk.Popover.new(btn_menu)
    pop_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
    pop_box.set_margin_top(8)
    pop_box.set_margin_bottom(8)
    pop_box.set_margin_start(8)
    pop_box.set_margin_end(8)
    popover.add(pop_box)

    def select_editor(value: str) -> None:
        latest = load_config()
        if not value or value == "auto":
            latest.pop("editor", None)
            cfg.pop("editor", None)
        else:
            latest["editor"] = value
            cfg["editor"] = value
        save_config(latest)
        refresh_tooltip()
        if on_editor_changed:
            on_editor_changed()
        popover.popdown()

    def populate_popover(*_args) -> None:
        for child in pop_box.get_children():
            pop_box.remove(child)
        current = active_editor_value(load_config())

        hdr = Gtk.Label()
        hdr.set_xalign(0)
        hdr.set_markup("<b>External Editor</b>")
        pop_box.pack_start(hdr, False, False, 2)

        options: list[tuple[str, str]] = [("auto", "System Default (xdg-open)")]
        options.extend(detect_installed_editors())

        for cmd_val, label in options:
            is_active = (cmd_val == "auto" and not current) or (cmd_val == current)
            prefix = "✓ " if is_active else "   "
            item = Gtk.ModelButton()
            item.set_property("text", f"{prefix}{label}")
            item.connect("clicked", lambda _b, v=cmd_val: select_editor(v))
            pop_box.pack_start(item, False, False, 0)

        pop_box.pack_start(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL), False, False, 4)

        custom_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        entry = Gtk.Entry()
        entry.set_placeholder_text("Custom command (e.g. code, gvim)")
        entry.set_width_chars(24)
        if current and current != "auto":
            entry.set_text(current)
        entry.connect("activate", lambda e: select_editor(e.get_text().strip()))
        btn_apply = Gtk.Button(label="Set")
        btn_apply.connect("clicked", lambda _b: select_editor(entry.get_text().strip()))
        custom_row.pack_start(entry, True, True, 0)
        custom_row.pack_start(btn_apply, False, False, 0)
        pop_box.pack_start(custom_row, False, False, 0)

        pop_box.show_all()

    btn_menu.set_popover(popover)
    btn_menu.connect("clicked", populate_popover)
    box.pack_start(btn_menu, False, False, 0)
    return box, btn_edit, btn_menu


def parse_source_target(
    raw: str,
    line_start: int | None = None,
    line_end: int | None = None,
) -> tuple[str, int | None, int | None]:
    """Parse a local path or file:///path#L10-L20 URI into (path, line_start, line_end)."""
    if raw.startswith("file://"):
        parsed = urlparse(raw)
        path_str = unquote(parsed.path or "")
        frag = unquote(parsed.fragment or "")
        m = re.match(r"^L(\d+)(?:-L?(\d+))?$", frag)
        if m:
            if line_start is None:
                line_start = int(m.group(1))
            if m.group(2) and line_end is None:
                line_end = int(m.group(2))
    else:
        path_str = os.path.expanduser(raw)
        if not Path(path_str).exists():
            m = re.match(r"^(.*):L?(\d+)(?:-L?(\d+))?$", path_str)
            if m and Path(m.group(1)).exists():
                path_str = m.group(1)
                if line_start is None:
                    line_start = int(m.group(2))
                if m.group(3) and line_end is None:
                    line_end = int(m.group(3))
    if line_start is not None and line_end is not None and line_end < line_start:
        line_start, line_end = line_end, line_start
    return path_str, line_start, line_end


def detect_gtksource_language(path: Path, first_line: str = ""):
    """Best-effort GtkSource.Language detection including shebang fallback."""
    if not HAS_GTKSOURCE:
        return None
    lm = GtkSource.LanguageManager.get_default()
    lang = lm.guess_language(path.name, None)
    if lang is not None:
        return lang

    ext_map = {
        ".pbtxt": "protobuf",
        ".tsx": "typescript-jsx",
        ".jsx": "jsx",
        ".conf": "ini",
        ".service": "ini",
        ".timer": "ini",
        ".socket": "ini",
        ".target": "ini",
        ".jsonl": "json",
    }
    ext_id = ext_map.get(path.suffix.lower())
    if ext_id:
        lang = lm.get_language(ext_id)
        if lang is not None:
            return lang

    if first_line.startswith("#!"):
        shebang = first_line.lower()
        for token, lang_id in (
            ("python", "python3"),
            ("bash", "sh"),
            ("zsh", "sh"),
            ("/sh", "sh"),
            (" sh", "sh"),
            ("node", "js"),
            ("deno", "js"),
            ("bun", "js"),
            ("ruby", "ruby"),
            ("perl", "perl"),
        ):
            if token in shebang:
                return lm.get_language(lang_id) or (
                    lm.get_language("python") if lang_id == "python3" else None
                )
    return None


class SourcePeekWindow(Gtk.ApplicationWindow):
    """Standalone GTK3 + GtkSourceView 4 code/text viewer with #L10-L20 highlighting & jump."""

    MAX_FULL_BYTES = 5 * 1024 * 1024  # 5 MiB safety cap

    def __init__(
        self,
        app: Gtk.Application,
        raw_target: str,
        line_start: int | None = None,
        line_end: int | None = None,
        theme_override: str | None = None,
    ) -> None:
        file_path, line_start, line_end = parse_source_target(raw_target, line_start, line_end)
        self.file_path = Path(file_path).expanduser().resolve()
        self.line_start = line_start
        self.line_end = line_end
        self.cfg = load_config()
        if theme_override:
            self.cfg["theme"] = theme_override
        self.font_size_pt = 11
        self.file_monitor: Gio.FileMonitor | None = None
        self.reload_timer_id: int | None = None
        self.target_mark: Gtk.TextMark | None = None
        self.search_settings = None
        self.search_context = None

        title = self.file_path.name
        if self.line_start:
            title += f":L{self.line_start}" + (f"-L{self.line_end}" if self.line_end else "")
        super().__init__(application=app, title=title)
        self.set_default_size(1060, 760)

        icon_path = PROJECT_ROOT / "assets" / "mdview.svg"
        if icon_path.is_file():
            try:
                self.set_icon_from_file(str(icon_path))
            except Exception:
                pass

        settings = Gtk.Settings.get_default()
        if settings:
            settings.set_property(
                "gtk-application-prefer-dark-theme", self.cfg.get("theme", "dark") == "dark"
            )

        self._build_ui()
        self._setup_shortcuts()
        self._load_file(scroll_to_target=True)
        self._watch_file()
        self.connect("destroy", lambda *_: self._stop_watch())

    def _build_ui(self) -> None:
        hb = Gtk.HeaderBar()
        hb.set_show_close_button(True)
        title = self.file_path.name
        if self.line_start:
            title += f"  (L{self.line_start}" + (f"-L{self.line_end}" if self.line_end else "") + ")"
        hb.set_title(title)
        hb.set_subtitle(str(self.file_path.parent))
        self.header_bar = hb
        self.set_titlebar(hb)

        # Right-side action buttons
        btn_search = Gtk.ToggleButton()
        btn_search.set_image(
            Gtk.Image.new_from_icon_name("edit-find-symbolic", Gtk.IconSize.BUTTON)
        )
        btn_search.set_tooltip_text("Find (Ctrl+F)")
        btn_search.connect("toggled", self._on_toggle_search)
        self.btn_search = btn_search
        hb.pack_end(btn_search)

        edit_box, self.btn_edit, _edit_menu = build_editor_split_button(
            self.cfg,
            on_edit=lambda: self._on_edit(None),
            icon_only=False,
        )
        hb.pack_end(edit_box)

        if self.file_path.suffix.lower() in (".md", ".markdown", ".mdx"):
            btn_md = Gtk.Button(label="Render MD")
            btn_md.set_tooltip_text("Open rendered Markdown in mdview-gui")
            btn_md.connect("clicked", self._on_render_md)
            hb.pack_end(btn_md)

        btn_folder = Gtk.Button(label="Folder")
        btn_folder.set_tooltip_text("Open containing folder")
        btn_folder.connect("clicked", self._on_open_folder)
        hb.pack_end(btn_folder)

        btn_copy = Gtk.Button(label="Copy Path")
        btn_copy.set_tooltip_text("Copy file path (with line range)")
        btn_copy.connect("clicked", self._on_copy_path)
        hb.pack_end(btn_copy)

        vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.add(vbox)

        # Search bar
        self.search_bar = Gtk.SearchBar()
        self.search_bar.set_show_close_button(True)
        sbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.search_entry = Gtk.SearchEntry()
        self.search_entry.set_width_chars(32)
        self.search_entry.connect("search-changed", self._on_search_changed)
        self.search_entry.connect("activate", lambda *_: self._find_next())
        sbox.pack_start(self.search_entry, False, False, 0)

        btn_prev = Gtk.Button.new_from_icon_name("go-up-symbolic", Gtk.IconSize.BUTTON)
        btn_prev.connect("clicked", lambda *_: self._find_prev())
        btn_next = Gtk.Button.new_from_icon_name("go-down-symbolic", Gtk.IconSize.BUTTON)
        btn_next.connect("clicked", lambda *_: self._find_next())
        sbox.pack_start(btn_prev, False, False, 0)
        sbox.pack_start(btn_next, False, False, 0)

        self.search_status = Gtk.Label(label="")
        sbox.pack_start(self.search_status, False, False, 6)
        self.search_bar.add(sbox)
        self.search_bar.connect_entry(self.search_entry)
        vbox.pack_start(self.search_bar, False, False, 0)

        # Code viewer
        scrolled = Gtk.ScrolledWindow()
        scrolled.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.AUTOMATIC)
        vbox.pack_start(scrolled, True, True, 0)

        if HAS_GTKSOURCE:
            self.buffer = GtkSource.Buffer()
            self.view = GtkSource.View.new_with_buffer(self.buffer)
            self.view.set_show_line_numbers(True)
            self.view.set_highlight_current_line(True)
            self.view.set_tab_width(4)
            self.search_settings = GtkSource.SearchSettings()
            self.search_settings.set_case_sensitive(False)
            self.search_settings.set_wrap_around(True)
            self.search_context = GtkSource.SearchContext.new(self.buffer, self.search_settings)
            self.search_context.set_highlight(True)
        else:
            self.buffer = Gtk.TextBuffer()
            self.view = Gtk.TextView.new_with_buffer(self.buffer)

        self.view.set_editable(False)
        self.view.set_cursor_visible(True)
        self.view.set_monospace(True)
        self.view.set_left_margin(8)
        self.view.set_right_margin(12)
        self.view.set_top_margin(8)
        self.view.set_bottom_margin(12)
        scrolled.add(self.view)

        self.css_provider = Gtk.CssProvider()
        self.view.get_style_context().add_provider(
            self.css_provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )
        self._apply_font_css()

        # Status bar
        status_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        status_box.set_margin_start(10)
        status_box.set_margin_end(10)
        status_box.set_margin_top(4)
        status_box.set_margin_bottom(4)
        self.status_left = Gtk.Label(label=str(self.file_path))
        self.status_left.set_xalign(0)
        self.status_left.set_selectable(True)
        self.status_left.set_ellipsize(Pango.EllipsizeMode.MIDDLE)
        self.status_right = Gtk.Label(label="")
        self.status_right.set_xalign(1)
        status_box.pack_start(self.status_left, True, True, 0)
        status_box.pack_end(self.status_right, False, False, 0)
        vbox.pack_end(status_box, False, False, 0)

    def _apply_font_css(self) -> None:
        css = f"textview {{ font-size: {self.font_size_pt}pt; }}"
        self.css_provider.load_from_data(css.encode("utf-8"))

    def _apply_style_scheme(self) -> None:
        if not HAS_GTKSOURCE:
            return
        sm = GtkSource.StyleSchemeManager.get_default()
        theme = self.cfg.get("theme", "dark")
        candidates = (
            ("Yaru-dark", "oblivion", "solarized-dark")
            if theme == "dark"
            else ("solarized-light", "Yaru", "tango")
            if theme == "sepia"
            else ("Yaru", "tango", "classic")
        )
        for cid in candidates:
            scheme = sm.get_scheme(cid)
            if scheme is not None:
                self.buffer.set_style_scheme(scheme)
                return

    def _setup_shortcuts(self) -> None:
        self.connect("key-press-event", self._on_key_press)

    def _on_key_press(self, _win, event) -> bool:
        ctrl = bool(event.state & Gdk.ModifierType.CONTROL_MASK)
        shift = bool(event.state & Gdk.ModifierType.SHIFT_MASK)
        kv = event.keyval

        if kv == Gdk.KEY_Escape:
            if self.search_bar.get_search_mode():
                self.btn_search.set_active(False)
                self.view.grab_focus()
            else:
                self.close()
            return True
        if ctrl and kv in (Gdk.KEY_w, Gdk.KEY_q):
            self.close()
            return True
        if ctrl and kv == Gdk.KEY_f:
            self.btn_search.set_active(True)
            self.search_entry.grab_focus()
            return True
        if ctrl and kv == Gdk.KEY_e:
            self._on_edit(None)
            return True
        if kv == Gdk.KEY_F3:
            if shift:
                self._find_prev()
            else:
                self._find_next()
            return True
        if (ctrl and kv == Gdk.KEY_r) or kv == Gdk.KEY_F5:
            self._load_file(scroll_to_target=False)
            return True
        if ctrl and kv in (Gdk.KEY_plus, Gdk.KEY_equal, Gdk.KEY_KP_Add):
            self.font_size_pt = min(24, self.font_size_pt + 1)
            self._apply_font_css()
            return True
        if ctrl and kv in (Gdk.KEY_minus, Gdk.KEY_KP_Subtract):
            self.font_size_pt = max(8, self.font_size_pt - 1)
            self._apply_font_css()
            return True
        if ctrl and kv in (Gdk.KEY_0, Gdk.KEY_KP_0):
            self.font_size_pt = 11
            self._apply_font_css()
            return True
        return False

    def _load_file(self, scroll_to_target: bool = True) -> None:
        self._apply_style_scheme()
        if not self.file_path.exists():
            self.buffer.set_text(f"File not found: {self.file_path}\n")
            self.status_right.set_text("Missing")
            return
        if self.file_path.is_dir():
            self.buffer.set_text(f"Directory: {self.file_path}\nClick 'Folder' to open.\n")
            self.status_right.set_text("Directory")
            return

        try:
            st = self.file_path.stat()
            with self.file_path.open("rb") as f:
                head = f.read(4096)
                if b"\x00" in head:
                    self.buffer.set_text(
                        f"[Binary file: {st.st_size:,} bytes]\n"
                        "Click 'Folder' or open with default system application."
                    )
                    self.status_right.set_text(f"Binary · {st.st_size:,} B")
                    return
                if st.st_size <= self.MAX_FULL_BYTES:
                    raw = head + f.read()
                    truncated = False
                else:
                    raw = head + f.read(self.MAX_FULL_BYTES - len(head))
                    truncated = True
        except Exception as exc:
            self.buffer.set_text(f"Cannot read file: {exc}\n")
            self.status_right.set_text("Error")
            return

        text = raw.decode("utf-8", errors="replace")
        if truncated:
            text += f"\n\n... [truncated at {self.MAX_FULL_BYTES // (1024 * 1024)} MiB; file size {st.st_size:,} bytes] ...\n"

        first_line = text.splitlines()[0] if text else ""
        lang = detect_gtksource_language(self.file_path, first_line)
        if HAS_GTKSOURCE:
            self.buffer.set_language(lang)
            self.buffer.set_highlight_syntax(lang is not None)

        self.buffer.set_text(text)
        total_lines = self.buffer.get_line_count()

        # Highlight target line range (#L10-L20)
        tag_table = self.buffer.get_tag_table()
        old_tag = tag_table.lookup("hl_range")
        if old_tag is not None:
            tag_table.remove(old_tag)
        if self.target_mark is not None:
            self.buffer.delete_mark(self.target_mark)
            self.target_mark = None

        if self.line_start and total_lines > 0:
            lo = max(1, min(self.line_start, total_lines))
            hi = max(lo, min(self.line_end or lo, total_lines))
            hl_bg = "#2c3d22" if self.cfg.get("theme", "dark") == "dark" else "#fff3b0"
            hl_tag = self.buffer.create_tag("hl_range", paragraph_background=hl_bg)

            start_iter = self.buffer.get_iter_at_line(lo - 1)
            if hi < total_lines:
                end_iter = self.buffer.get_iter_at_line(hi)
            else:
                end_iter = self.buffer.get_end_iter()
            self.buffer.apply_tag(hl_tag, start_iter, end_iter)
            self.buffer.place_cursor(start_iter)
            self.target_mark = self.buffer.create_mark("target_line", start_iter, True)
            if scroll_to_target:
                GLib.idle_add(self._scroll_to_target)
                GLib.timeout_add(70, self._scroll_to_target)

        lang_label = lang.get_name() if lang is not None else "Plain Text"
        range_label = (
            f"L{self.line_start}" + (f"-L{self.line_end}" if self.line_end else "")
            if self.line_start
            else ""
        )
        parts = [p for p in (range_label, lang_label, f"{total_lines:,} lines") if p]
        self.status_right.set_text(" · ".join(parts))

    def _scroll_to_target(self) -> bool:
        if self.target_mark is not None:
            self.view.scroll_to_mark(self.target_mark, 0.0, True, 0.0, 0.25)
        return False

    def _watch_file(self) -> None:
        self._stop_watch()
        if not self.file_path.is_file():
            return
        try:
            mon = Gio.File.new_for_path(str(self.file_path)).monitor_file(
                Gio.FileMonitorFlags.NONE, None
            )
            mon.connect("changed", self._on_file_changed)
            self.file_monitor = mon
        except Exception:
            self.file_monitor = None

    def _stop_watch(self) -> None:
        if self.reload_timer_id is not None:
            GLib.source_remove(self.reload_timer_id)
            self.reload_timer_id = None
        if self.file_monitor is not None:
            try:
                self.file_monitor.cancel()
            except Exception:
                pass
            self.file_monitor = None

    def _on_file_changed(self, _mon, _f, _other, event_type) -> None:
        if event_type in (
            Gio.FileMonitorEvent.CHANGED,
            Gio.FileMonitorEvent.CHANGES_DONE_HINT,
            Gio.FileMonitorEvent.CREATED,
            Gio.FileMonitorEvent.RENAMED,
        ):
            if self.reload_timer_id is not None:
                GLib.source_remove(self.reload_timer_id)
            self.reload_timer_id = GLib.timeout_add(180, self._debounced_reload)

    def _debounced_reload(self) -> bool:
        self.reload_timer_id = None
        self._load_file(scroll_to_target=False)
        return False

    def _on_toggle_search(self, btn: Gtk.ToggleButton) -> None:
        active = btn.get_active()
        self.search_bar.set_search_mode(active)
        if active:
            self.search_entry.grab_focus()
        else:
            if self.search_settings is not None:
                self.search_settings.set_search_text(None)
            self.search_status.set_text("")

    def _on_search_changed(self, entry: Gtk.SearchEntry) -> None:
        text = entry.get_text()
        if self.search_settings is None or self.search_context is None:
            return
        self.search_settings.set_search_text(text or None)
        if not text:
            self.search_status.set_text("")
            return
        self._find_next(from_cursor=False)

    def _find_next(self, from_cursor: bool = True) -> None:
        if self.search_context is None:
            return
        if from_cursor:
            sel = self.buffer.get_selection_bounds()
            start = sel[1] if sel else self.buffer.get_iter_at_mark(self.buffer.get_insert())
        else:
            start = self.buffer.get_start_iter()
        found, m_start, m_end, _wrapped = self.search_context.forward(start)
        if found:
            self.buffer.select_range(m_start, m_end)
            self.view.scroll_to_iter(m_start, 0.15, False, 0.0, 0.5)
            cnt = self.search_context.get_occurrences_count()
            self.search_status.set_text(f"{cnt} matches" if cnt > 0 else "Found")
        else:
            self.search_status.set_text("No matches")

    def _find_prev(self) -> None:
        if self.search_context is None:
            return
        sel = self.buffer.get_selection_bounds()
        start = sel[0] if sel else self.buffer.get_iter_at_mark(self.buffer.get_insert())
        found, m_start, m_end, _wrapped = self.search_context.backward(start)
        if found:
            self.buffer.select_range(m_start, m_end)
            self.view.scroll_to_iter(m_start, 0.15, False, 0.0, 0.5)
            cnt = self.search_context.get_occurrences_count()
            self.search_status.set_text(f"{cnt} matches" if cnt > 0 else "Found")
        else:
            self.search_status.set_text("No matches")

    def _on_copy_path(self, _btn) -> None:
        clip = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
        val = str(self.file_path) + (
            f":L{self.line_start}" + (f"-L{self.line_end}" if self.line_end else "")
            if self.line_start
            else ""
        )
        clip.set_text(val, -1)
        self.status_left.set_text(f"Copied: {val}")
        GLib.timeout_add(1800, lambda: (self.status_left.set_text(str(self.file_path)), False)[1])

    def _on_open_folder(self, _btn) -> None:
        subprocess.Popen(
            ["xdg-open", str(self.file_path.parent)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

    def _on_edit(self, _btn) -> None:
        launch_external_editor(self.file_path, self.line_start, self.cfg)

    def _on_render_md(self, _btn) -> None:
        subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), str(self.file_path)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )


_SIDEBAR_CSS_INSTALLED = False


def install_sidebar_css() -> None:
    global _SIDEBAR_CSS_INSTALLED
    if _SIDEBAR_CSS_INSTALLED:
        return
    screen = Gdk.Screen.get_default()
    if screen is None:
        return
    provider = Gtk.CssProvider()
    provider.load_from_data(
        b"""
        stackswitcher.mdview-sidebar-switcher button.text-button {
            min-width: 0;
            padding-left: 8px;
            padding-right: 8px;
        }
        entry.mdview-sidebar-filter {
            min-width: 0;
        }
        button.mdview-sidebar-icon-btn {
            min-width: 0;
            padding-left: 4px;
            padding-right: 4px;
        }
        """
    )
    Gtk.StyleContext.add_provider_for_screen(
        screen, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    )
    _SIDEBAR_CSS_INSTALLED = True


class MdViewWindow(Gtk.ApplicationWindow):
    def __init__(
        self,
        app: Gtk.Application,
        web_ctx: WebKit2.WebContext,
        initial_file: str | None = None,
        theme_override: str | None = None,
        open_brain: bool = False,
        initial_anchor: str | None = None,
    ) -> None:
        super().__init__(application=app, title="mdview")
        self.cfg = load_config()
        if theme_override:
            self.cfg["theme"] = theme_override

        self.set_default_size(1280, 860)
        icon_path = PROJECT_ROOT / "assets" / "mdview.svg"
        if icon_path.is_file():
            try:
                self.set_icon_from_file(str(icon_path))
            except Exception:
                pass

        self.current_file: Path | None = None
        self.history_back: list[Path] = []
        self.history_fwd: list[Path] = []
        self.file_monitor: Gio.FileMonitor | None = None
        self.reload_timer_id: int | None = None
        self.pending_scroll_y: float | None = None
        self.pending_anchor: str | None = None
        self.toc_rows: dict[str, Gtk.ListBoxRow] = {}
        self.brain_all_items: list[dict] = []

        self._apply_gtk_theme()
        self._build_ui(web_ctx)
        self._setup_shortcuts()
        self._setup_drag_drop()

        self.refresh_brain_list()
        if open_brain:
            self.sidebar_stack.set_visible_child_name("brain")
            self.sidebar_revealer.set_reveal_child(True)

        if initial_file:
            p = Path(initial_file).expanduser().resolve()
            if p.is_file():
                self.open_file(p, record_history=False, anchor=initial_anchor)
            else:
                self.render_markdown_string(
                    f"# File Not Found\n\n`{initial_file}` does not exist.\n",
                    title="File Not Found",
                )
        elif open_brain and self.brain_all_items:
            first_path = Path(self.brain_all_items[0]["path"])
            if first_path.is_file():
                self.open_file(first_path, record_history=False)
            else:
                self.render_markdown_string(WELCOME_MARKDOWN, title="mdview")
        else:
            self.render_markdown_string(WELCOME_MARKDOWN, title="mdview")
            self.sidebar_stack.set_visible_child_name("brain")

    def _apply_gtk_theme(self) -> None:
        settings = Gtk.Settings.get_default()
        if settings:
            settings.set_property(
                "gtk-application-prefer-dark-theme", self.cfg.get("theme", "dark") == "dark"
            )

    def _build_ui(self, web_ctx: WebKit2.WebContext) -> None:
        # HeaderBar
        hb = Gtk.HeaderBar()
        hb.set_show_close_button(True)
        hb.set_title("mdview")
        self.header_bar = hb
        self.set_titlebar(hb)

        # Left Header controls
        btn_sidebar = Gtk.ToggleButton()
        btn_sidebar.set_image(
            Gtk.Image.new_from_icon_name("sidebar-show-symbolic", Gtk.IconSize.BUTTON)
        )
        btn_sidebar.set_tooltip_text("Toggle Sidebar (Ctrl+B)")
        btn_sidebar.set_active(bool(self.cfg.get("sidebar_visible", True)))
        btn_sidebar.connect("toggled", self._on_toggle_sidebar)
        self.btn_sidebar = btn_sidebar
        hb.pack_start(btn_sidebar)

        nav_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
        nav_box.get_style_context().add_class("linked")
        self.btn_back = Gtk.Button.new_from_icon_name("go-previous-symbolic", Gtk.IconSize.BUTTON)
        self.btn_back.set_tooltip_text("Back (Alt+←)")
        self.btn_back.set_sensitive(False)
        self.btn_back.connect("clicked", lambda *_: self.go_back())
        self.btn_fwd = Gtk.Button.new_from_icon_name("go-next-symbolic", Gtk.IconSize.BUTTON)
        self.btn_fwd.set_tooltip_text("Forward (Alt+→)")
        self.btn_fwd.set_sensitive(False)
        self.btn_fwd.connect("clicked", lambda *_: self.go_forward())
        nav_box.pack_start(self.btn_back, False, False, 0)
        nav_box.pack_start(self.btn_fwd, False, False, 0)
        hb.pack_start(nav_box)

        btn_open = Gtk.Button.new_from_icon_name("document-open-symbolic", Gtk.IconSize.BUTTON)
        btn_open.set_tooltip_text("Open Markdown File (Ctrl+O)")
        btn_open.connect("clicked", lambda *_: self.show_open_dialog())
        hb.pack_start(btn_open)

        btn_brain = Gtk.Button(label="Brain")
        btn_brain.set_tooltip_text("Browse Antigravity Brain Artifacts")
        btn_brain.connect("clicked", self._on_brain_btn)
        hb.pack_start(btn_brain)

        # Right Header controls
        btn_print = Gtk.Button.new_from_icon_name("document-print-symbolic", Gtk.IconSize.BUTTON)
        btn_print.set_tooltip_text("Print / Export PDF (Ctrl+P)")
        btn_print.connect("clicked", lambda *_: self.print_document())
        hb.pack_end(btn_print)

        edit_box, self.btn_edit, _edit_menu = build_editor_split_button(
            self.cfg,
            on_edit=self.edit_current,
            icon_only=True,
        )
        self.btn_edit.set_sensitive(False)
        hb.pack_end(edit_box)

        btn_reload = Gtk.Button.new_from_icon_name("view-refresh-symbolic", Gtk.IconSize.BUTTON)
        btn_reload.set_tooltip_text("Reload (Ctrl+R)")
        btn_reload.connect("clicked", lambda *_: self.reload_current(preserve_scroll=True))
        hb.pack_end(btn_reload)

        zoom_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
        zoom_box.get_style_context().add_class("linked")
        b_zout = Gtk.Button.new_from_icon_name("zoom-out-symbolic", Gtk.IconSize.BUTTON)
        b_zout.set_tooltip_text("Zoom Out (Ctrl+-)")
        b_zout.connect("clicked", lambda *_: self.adjust_zoom(-0.1))
        b_zrst = Gtk.Button(label="100%")
        b_zrst.set_tooltip_text("Reset Zoom (Ctrl+0)")
        b_zrst.connect("clicked", lambda *_: self.set_zoom(1.0))
        self.btn_zoom_reset = b_zrst
        b_zin = Gtk.Button.new_from_icon_name("zoom-in-symbolic", Gtk.IconSize.BUTTON)
        b_zin.set_tooltip_text("Zoom In (Ctrl++)")
        b_zin.connect("clicked", lambda *_: self.adjust_zoom(0.1))
        zoom_box.pack_start(b_zout, False, False, 0)
        zoom_box.pack_start(b_zrst, False, False, 0)
        zoom_box.pack_start(b_zin, False, False, 0)
        hb.pack_end(zoom_box)

        self.theme_combo = Gtk.ComboBoxText()
        for tid, label in [("dark", "Dark"), ("light", "Light"), ("sepia", "Sepia")]:
            self.theme_combo.append(tid, label)
        self.theme_combo.set_active_id(self.cfg.get("theme", "dark"))
        self.theme_combo.set_tooltip_text("Color Theme")
        self.theme_combo.connect("changed", self._on_theme_changed)
        hb.pack_end(self.theme_combo)

        self.btn_search = Gtk.ToggleButton()
        self.btn_search.set_image(
            Gtk.Image.new_from_icon_name("edit-find-symbolic", Gtk.IconSize.BUTTON)
        )
        self.btn_search.set_tooltip_text("Find in Page (Ctrl+F)")
        self.btn_search.connect("toggled", self._on_toggle_search)
        hb.pack_end(self.btn_search)

        # Root container
        root_vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.add(root_vbox)

        # Find bar
        self.search_bar = Gtk.SearchBar()
        search_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.search_entry = Gtk.SearchEntry()
        self.search_entry.set_width_chars(32)
        self.search_entry.set_placeholder_text("Find in document...")
        self.search_entry.connect("search-changed", self._on_search_changed)
        self.search_entry.connect("activate", lambda *_: self._find_next())
        self.search_entry.connect("stop-search", lambda *_: self.btn_search.set_active(False))
        search_box.pack_start(self.search_entry, False, False, 0)

        btn_prev = Gtk.Button.new_from_icon_name("go-up-symbolic", Gtk.IconSize.BUTTON)
        btn_prev.connect("clicked", lambda *_: self._find_prev())
        btn_next = Gtk.Button.new_from_icon_name("go-down-symbolic", Gtk.IconSize.BUTTON)
        btn_next.connect("clicked", lambda *_: self._find_next())
        self.search_count_lbl = Gtk.Label(label="")
        search_box.pack_start(btn_prev, False, False, 0)
        search_box.pack_start(btn_next, False, False, 0)
        search_box.pack_start(self.search_count_lbl, False, False, 6)

        self.search_bar.add(search_box)
        self.search_bar.connect_entry(self.search_entry)
        root_vbox.pack_start(self.search_bar, False, False, 0)

        # Main Paned: Sidebar | WebView
        install_sidebar_css()
        self.paned = Gtk.Paned(orientation=Gtk.Orientation.HORIZONTAL)
        root_vbox.pack_start(self.paned, True, True, 0)

        # Sidebar inside Revealer
        self.sidebar_revealer = Gtk.Revealer()
        self.sidebar_revealer.set_transition_type(Gtk.RevealerTransitionType.SLIDE_RIGHT)
        self.sidebar_revealer.set_transition_duration(140)
        self.sidebar_revealer.set_reveal_child(bool(self.cfg.get("sidebar_visible", True)))

        sb_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)

        self.sidebar_stack = Gtk.Stack()
        self.sidebar_stack.set_hhomogeneous(False)
        self.sidebar_stack.set_transition_type(Gtk.StackTransitionType.CROSSFADE)
        self.sidebar_stack.set_transition_duration(100)

        self.switcher_scroll = Gtk.ScrolledWindow()
        self.switcher_scroll.set_policy(Gtk.PolicyType.EXTERNAL, Gtk.PolicyType.NEVER)
        self.switcher_scroll.set_propagate_natural_height(True)
        self.switcher_scroll.set_shadow_type(Gtk.ShadowType.NONE)
        self.switcher_scroll.add_events(
            Gdk.EventMask.SCROLL_MASK | Gdk.EventMask.SMOOTH_SCROLL_MASK
        )
        self.switcher_scroll.connect("scroll-event", self._on_switcher_scroll)

        self.sidebar_switcher = Gtk.StackSwitcher()
        self.sidebar_switcher.get_style_context().add_class("mdview-sidebar-switcher")
        self.sidebar_switcher.set_stack(self.sidebar_stack)
        self.sidebar_switcher.set_homogeneous(False)
        self.sidebar_switcher.set_halign(Gtk.Align.CENTER)
        self.sidebar_switcher.set_margin_top(6)
        self.sidebar_switcher.set_margin_bottom(4)
        self.switcher_scroll.add(self.sidebar_switcher)
        self.sidebar_stack.connect("notify::visible-child", self._on_sidebar_tab_changed)
        sb_box.pack_start(self.switcher_scroll, False, False, 0)
        sb_box.pack_start(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL), False, False, 0)

        # Tab 1: Outline (TOC)
        self.toc_list = Gtk.ListBox()
        self.toc_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self.toc_list.connect("row-activated", self._on_toc_activated)
        self.toc_scroll = self._make_sidebar_scroll(self.toc_list)
        self.sidebar_stack.add_titled(self.toc_scroll, "toc", "Outline")

        # Tab 2: Sibling Files
        self.files_list = Gtk.ListBox()
        self.files_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self.files_list.connect("row-activated", self._on_file_row_activated)
        self.files_scroll = self._make_sidebar_scroll(self.files_list)
        self.sidebar_stack.add_titled(self.files_scroll, "files", "Files")

        # Tab 3: Antigravity Brain
        brain_vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        brain_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        brain_hdr.set_margin_start(4)
        brain_hdr.set_margin_end(4)
        brain_hdr.set_margin_top(4)
        self.brain_filter = Gtk.SearchEntry()
        self.brain_filter.get_style_context().add_class("mdview-sidebar-filter")
        self.brain_filter.set_width_chars(1)
        self.brain_filter.set_placeholder_text("Filter brain artifacts...")
        self.brain_filter.connect("search-changed", lambda *_: self._populate_brain_list())
        btn_bref = Gtk.Button.new_from_icon_name("view-refresh-symbolic", Gtk.IconSize.SMALL_TOOLBAR)
        btn_bref.get_style_context().add_class("mdview-sidebar-icon-btn")
        btn_bref.set_tooltip_text("Refresh Brain List")
        btn_bref.connect("clicked", lambda *_: self.refresh_brain_list())
        brain_hdr.pack_start(self.brain_filter, True, True, 0)
        brain_hdr.pack_start(btn_bref, False, False, 0)
        brain_vbox.pack_start(brain_hdr, False, False, 0)

        self.brain_list = Gtk.ListBox()
        self.brain_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self.brain_list.connect("row-activated", self._on_brain_row_activated)
        self.brain_scroll = self._make_sidebar_scroll(self.brain_list)
        brain_vbox.pack_start(self.brain_scroll, True, True, 0)
        self.sidebar_stack.add_titled(brain_vbox, "brain", "Brain")

        sb_box.pack_start(self.sidebar_stack, True, True, 0)
        self.sidebar_revealer.add(sb_box)

        # WebKit2 WebView with JS bridge
        ucm = WebKit2.UserContentManager()
        ucm.register_script_message_handler("mdview")
        ucm.connect("script-message-received::mdview", self._on_js_message)

        self.webview = WebKit2.WebView(web_context=web_ctx, user_content_manager=ucm)
        wsettings = self.webview.get_settings()
        wsettings.set_enable_javascript(True)
        wsettings.set_enable_developer_extras(True)
        wsettings.set_allow_file_access_from_file_urls(True)
        wsettings.set_allow_universal_access_from_file_urls(True)
        wsettings.set_enable_smooth_scrolling(True)

        self.webview.connect("load-changed", self._on_load_changed)
        self.webview.connect("decide-policy", self._on_decide_policy)

        fc = self.webview.get_find_controller()
        fc.connect("counted-matches", self._on_find_counted)
        fc.connect("failed-to-find-text", self._on_find_failed)

        self.paned.pack1(self.sidebar_revealer, resize=False, shrink=False)
        self.paned.pack2(self.webview, resize=True, shrink=False)
        self.paned.set_position(int(self.cfg.get("sidebar_width", 270)))
        self.set_zoom(float(self.cfg.get("zoom", 1.0)))

        # Status bar
        self.status_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        self.status_bar.set_margin_start(10)
        self.status_bar.set_margin_end(10)
        self.status_bar.set_margin_top(3)
        self.status_bar.set_margin_bottom(3)
        self.status_left = Gtk.Label(label="Ready")
        self.status_left.set_xalign(0)
        self.status_left.set_ellipsize(Pango.EllipsizeMode.MIDDLE)
        self.status_right = Gtk.Label(label="")
        self.status_right.set_xalign(1)
        self.status_bar.pack_start(self.status_left, True, True, 0)
        self.status_bar.pack_end(self.status_right, False, False, 0)
        root_vbox.pack_end(self.status_bar, False, False, 0)
        root_vbox.pack_end(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL), False, False, 0)

    def _make_sidebar_scroll(self, listbox: Gtk.ListBox) -> Gtk.ScrolledWindow:
        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.AUTOMATIC)
        scroll.set_propagate_natural_width(False)
        scroll.set_overlay_scrolling(False)
        scroll.add(listbox)
        viewport = scroll.get_child()
        if isinstance(viewport, Gtk.Viewport):
            # Keep vertical focus scrolling while preventing row focus/clicks from snapping hadjustment to 0.
            viewport.set_focus_hadjustment(Gtk.Adjustment())
        listbox.connect("key-press-event", self._on_sidebar_list_key_press, scroll)
        return scroll

    def _on_sidebar_list_key_press(
        self, _widget, event: Gdk.EventKey, scroll: Gtk.ScrolledWindow
    ) -> bool:
        mods = event.state & (
            Gdk.ModifierType.CONTROL_MASK
            | Gdk.ModifierType.MOD1_MASK
            | Gdk.ModifierType.SUPER_MASK
            | Gdk.ModifierType.META_MASK
            | Gdk.ModifierType.SHIFT_MASK
        )
        if mods or event.keyval not in (Gdk.KEY_Left, Gdk.KEY_Right):
            return False
        hadj = scroll.get_hadjustment()
        if hadj is None or hadj.get_upper() <= hadj.get_page_size():
            return False
        step = -40.0 if event.keyval == Gdk.KEY_Left else 40.0
        max_val = max(hadj.get_lower(), hadj.get_upper() - hadj.get_page_size())
        hadj.set_value(max(hadj.get_lower(), min(max_val, hadj.get_value() + step)))
        return True

    def _on_switcher_scroll(self, sw: Gtk.ScrolledWindow, event: Gdk.EventScroll) -> bool:
        hadj = sw.get_hadjustment()
        if hadj is None or hadj.get_upper() <= hadj.get_page_size():
            return False
        delta = 0.0
        if event.direction in (Gdk.ScrollDirection.UP, Gdk.ScrollDirection.LEFT):
            delta = -36.0
        elif event.direction in (Gdk.ScrollDirection.DOWN, Gdk.ScrollDirection.RIGHT):
            delta = 36.0
        elif event.direction == Gdk.ScrollDirection.SMOOTH:
            ok, dx, dy = event.get_scroll_deltas()
            if ok:
                delta = (dx if abs(dx) > abs(dy) else dy) * 36.0
        if delta != 0.0:
            max_val = max(hadj.get_lower(), hadj.get_upper() - hadj.get_page_size())
            hadj.set_value(max(hadj.get_lower(), min(max_val, hadj.get_value() + delta)))
            return True
        return False

    def _on_sidebar_tab_changed(self, *_args) -> None:
        hadj = self.switcher_scroll.get_hadjustment()
        if hadj is None or hadj.get_upper() <= hadj.get_page_size():
            return
        sw_alloc = self.sidebar_switcher.get_allocation()
        for btn in self.sidebar_switcher.get_children():
            if isinstance(btn, Gtk.ToggleButton) and btn.get_active():
                alloc = btn.get_allocation()
                x0 = alloc.x - sw_alloc.x
                x1 = x0 + alloc.width
                if x0 < hadj.get_value():
                    hadj.set_value(x0)
                elif x1 > hadj.get_value() + hadj.get_page_size():
                    hadj.set_value(x1 - hadj.get_page_size())
                break

    def _setup_shortcuts(self) -> None:
        self.connect("key-press-event", self._on_key_press)
        self.connect("delete-event", self._on_delete_event)

    def _on_delete_event(self, *_args) -> bool:
        pos = self.paned.get_position()
        if self.btn_sidebar.get_active() and pos >= 80:
            self.cfg["sidebar_width"] = pos
            save_config(self.cfg)
        self._stop_watch()
        return False

    def _on_key_press(self, _widget, event: Gdk.EventKey) -> bool:
        ctrl = bool(event.state & Gdk.ModifierType.CONTROL_MASK)
        alt = bool(event.state & Gdk.ModifierType.MOD1_MASK)
        key = Gdk.keyval_name(event.keyval) or ""

        if ctrl and key.lower() == "o":
            self.show_open_dialog()
            return True
        if ctrl and key.lower() == "e":
            self.edit_current()
            return True
        if ctrl and key.lower() == "b":
            self.btn_sidebar.set_active(not self.btn_sidebar.get_active())
            return True
        if ctrl and key.lower() == "f":
            self.btn_search.set_active(True)
            self.search_entry.grab_focus()
            return True
        if ctrl and key.lower() == "r":
            self.reload_current(preserve_scroll=True)
            return True
        if key == "F5":
            self.reload_current(preserve_scroll=True)
            return True
        if ctrl and key.lower() == "p":
            self.print_document()
            return True
        if ctrl and key in ("plus", "equal", "KP_Add"):
            self.adjust_zoom(0.1)
            return True
        if ctrl and key in ("minus", "KP_Subtract"):
            self.adjust_zoom(-0.1)
            return True
        if ctrl and key in ("0", "KP_0"):
            self.set_zoom(1.0)
            return True
        if ctrl and key.lower() == "q":
            self.close()
            return True
        if alt and key == "Left":
            self.go_back()
            return True
        if alt and key == "Right":
            self.go_forward()
            return True
        if key == "Return" and self.search_entry.has_focus():
            if event.state & Gdk.ModifierType.SHIFT_MASK:
                self._find_prev()
                return True
        if key == "Escape" and self.search_bar.get_search_mode():
            self.btn_search.set_active(False)
            return True
        return False

    def _setup_drag_drop(self) -> None:
        targets = [Gtk.TargetEntry.new("text/uri-list", 0, 0)]
        self.drag_dest_set(Gtk.DestDefaults.ALL, targets, Gdk.DragAction.COPY)
        self.connect("drag-data-received", self._on_drag_data)

    def _on_drag_data(self, _w, _ctx, _x, _y, data, _info, _time) -> None:
        uris = data.get_uris()
        for uri in uris:
            parsed = urlparse(uri)
            if parsed.scheme == "file":
                p = Path(unquote(parsed.path))
                if p.is_file():
                    self.open_file(p)
                    return

    # --- Rendering via Rust `mdview --render-json` ---
    def _invoke_rust_render(self, file_path: Path | None, markdown_text: str | None = None) -> dict:
        theme = self.cfg.get("theme", "dark")
        cmd = [MDVIEW_BIN, "--render-json", "--theme", theme]
        stdin_data = None
        if file_path is not None:
            cmd.append(str(file_path))
        else:
            stdin_data = (markdown_text or "").encode("utf-8")

        res = subprocess.run(
            cmd,
            input=stdin_data,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if res.returncode != 0:
            err = res.stderr.decode("utf-8", errors="replace")
            raise RuntimeError(f"mdview failed ({res.returncode}): {err}")
        return json.loads(res.stdout.decode("utf-8"))

    def open_file(
        self,
        path: Path,
        record_history: bool = True,
        preserve_scroll: bool = False,
        anchor: str | None = None,
    ) -> None:
        abs_path = path.expanduser().resolve()
        if not abs_path.is_file():
            self.status_left.set_text(f"Not found: {abs_path}")
            return

        if record_history and self.current_file and self.current_file != abs_path:
            self.history_back.append(self.current_file)
            self.history_fwd.clear()
            self._update_nav_buttons()

        self.current_file = abs_path
        self.btn_edit.set_sensitive(True)
        self.pending_anchor = anchor
        self._watch_file(abs_path)
        self._populate_sibling_files(abs_path)

        if preserve_scroll:
            self._capture_scroll_then_render(abs_path)
        else:
            self.pending_scroll_y = None
            self._do_render_file(abs_path)

    def _capture_scroll_then_render(self, abs_path: Path) -> None:
        def on_js_done(wv, res):
            try:
                val = wv.evaluate_javascript_finish(res)
                self.pending_scroll_y = float(val.to_double())
            except Exception:
                self.pending_scroll_y = None
            self._do_render_file(abs_path)

        try:
            self.webview.evaluate_javascript("window.scrollY || 0", -1, None, None, None, on_js_done)
        except Exception:
            self.pending_scroll_y = None
            self._do_render_file(abs_path)

    def _do_render_file(self, abs_path: Path) -> None:
        t0 = time.perf_counter()
        try:
            payload = self._invoke_rust_render(abs_path)
        except Exception as exc:
            self.status_left.set_text(str(exc))
            return
        dt_ms = (time.perf_counter() - t0) * 1000.0

        self._apply_payload(payload, abs_path, dt_ms)

    def render_markdown_string(self, md_text: str, title: str = "mdview") -> None:
        self.current_file = None
        self.btn_edit.set_sensitive(False)
        self._stop_watch()
        try:
            payload = self._invoke_rust_render(None, md_text)
        except Exception as exc:
            self.status_left.set_text(str(exc))
            return
        payload["title"] = payload.get("title") or title
        self._apply_payload(payload, None, 0.0)

    def _apply_payload(self, payload: dict, abs_path: Path | None, dt_ms: float) -> None:
        title = payload.get("title") or "mdview"
        self.set_title(f"{title} — mdview")
        self.header_bar.set_title(title)

        if abs_path:
            short = str(abs_path).replace(str(Path.home()), "~")
            self.header_bar.set_subtitle(f"{short}  ● Watching")
            self.status_left.set_text(str(abs_path))
        else:
            self.header_bar.set_subtitle("Welcome")
            self.status_left.set_text("No file open")

        badges = []
        if payload.get("toc"):
            badges.append(f"{len(payload['toc'])} headings")
        if payload.get("carousel_count"):
            badges.append(f"Carousels: {payload['carousel_count']}")
        if payload.get("mermaid_count"):
            badges.append(f"Mermaid: {payload['mermaid_count']}")
        if dt_ms > 0:
            badges.append(f"Rust render: {dt_ms:.1f}ms")
        self.status_right.set_text("  ·  ".join(badges))

        self._populate_toc(payload.get("toc", []))

        base_dir = payload.get("base_dir") or str(Path.cwd())
        if not base_dir.endswith("/"):
            base_dir += "/"
        base_uri = "mdview-local://" + quote(base_dir, safe="/")
        self.webview.load_html(payload["html"], base_uri)

    # --- Sidebar Population ---
    def _populate_toc(self, toc: list[dict]) -> None:
        for child in self.toc_list.get_children():
            self.toc_list.remove(child)
        self.toc_rows.clear()
        for entry in toc:
            lvl = int(entry.get("level", 1))
            row = Gtk.ListBoxRow()
            row.toc_id = entry["id"]
            row.set_tooltip_text(entry["title"])
            lbl = Gtk.Label(label=entry["title"])
            lbl.set_xalign(0)
            lbl.set_margin_start(8 + max(0, lvl - 1) * 14)
            lbl.set_margin_end(8)
            lbl.set_margin_top(4)
            lbl.set_margin_bottom(4)
            if lvl == 1:
                lbl.set_markup(f"<b>{html_lib.escape(entry['title'])}</b>")
            row.add(lbl)
            self.toc_list.add(row)
            self.toc_rows[entry["id"]] = row
        self.toc_list.show_all()

    def _populate_sibling_files(self, active_file: Path) -> None:
        for child in self.files_list.get_children():
            self.files_list.remove(child)
        parent = active_file.parent
        md_files = []
        try:
            for item in sorted(parent.iterdir(), key=lambda p: (not p.is_dir(), p.name.lower())):
                if item.name.startswith("."):
                    continue
                if item.is_file() and item.suffix.lower() in (".md", ".markdown", ".mdx"):
                    md_files.append((item.name, item))
                elif item.is_dir():
                    for sub in sorted(item.iterdir(), key=lambda p: p.name.lower()):
                        if sub.is_file() and sub.suffix.lower() in (".md", ".markdown", ".mdx"):
                            md_files.append((f"{item.name}/{sub.name}", sub))
        except Exception:
            pass

        selected_row = None
        for rel_label, fpath in md_files[:200]:
            row = Gtk.ListBoxRow()
            row.file_path = fpath
            row.set_tooltip_text(rel_label)
            lbl = Gtk.Label(label=rel_label)
            lbl.set_xalign(0)
            lbl.set_margin_start(10)
            lbl.set_margin_end(8)
            lbl.set_margin_top(4)
            lbl.set_margin_bottom(4)
            row.add(lbl)
            self.files_list.add(row)
            if fpath.resolve() == active_file.resolve():
                selected_row = row
        self.files_list.show_all()
        if selected_row is not None:
            self.files_list.select_row(selected_row)

    def refresh_brain_list(self) -> None:
        try:
            res = subprocess.run(
                [MDVIEW_BIN, "--brain-json"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
            if res.returncode == 0:
                self.brain_all_items = json.loads(res.stdout.decode("utf-8"))
        except Exception:
            self.brain_all_items = []
        self._populate_brain_list()

    def _populate_brain_list(self) -> None:
        for child in self.brain_list.get_children():
            self.brain_list.remove(child)
        needle = self.brain_filter.get_text().strip().lower()
        for item in self.brain_all_items:
            title = item.get("title") or item.get("filename") or "doc.md"
            fname = item.get("filename") or ""
            if needle and needle not in title.lower() and needle not in fname.lower():
                continue
            row = Gtk.ListBoxRow()
            row.file_path = Path(item["path"])
            row.set_tooltip_text(f"{title}\n{fname}" if fname and fname != title else title)
            vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
            vbox.set_margin_start(8)
            vbox.set_margin_end(8)
            vbox.set_margin_top(5)
            vbox.set_margin_bottom(5)

            lbl_title = Gtk.Label()
            lbl_title.set_xalign(0)
            lbl_title.set_markup(f"<b>{html_lib.escape(title)}</b>")

            tag = "scratch" if item.get("is_scratch") else "artifact"
            age = format_relative_age(item.get("modified_epoch", 0))
            lbl_meta = Gtk.Label()
            lbl_meta.set_xalign(0)
            lbl_meta.set_markup(
                f"<small><span alpha='70%'>{tag} · {age} · {html_lib.escape(fname)}</span></small>"
            )

            vbox.pack_start(lbl_title, False, False, 0)
            vbox.pack_start(lbl_meta, False, False, 0)
            row.add(vbox)
            self.brain_list.add(row)
        self.brain_list.show_all()

    # --- Live File Watching (GLib Gio.FileMonitor) ---
    def _stop_watch(self) -> None:
        if self.file_monitor is not None:
            try:
                self.file_monitor.cancel()
            except Exception:
                pass
            self.file_monitor = None

    def _watch_file(self, abs_path: Path) -> None:
        self._stop_watch()
        try:
            gfile = Gio.File.new_for_path(str(abs_path))
            mon = gfile.monitor_file(Gio.FileMonitorFlags.NONE, None)
            mon.connect("changed", self._on_file_changed)
            self.file_monitor = mon
        except Exception:
            self.file_monitor = None

    def _on_file_changed(self, _mon, _f, _other, event_type) -> None:
        if event_type in (
            Gio.FileMonitorEvent.CHANGED,
            Gio.FileMonitorEvent.CHANGES_DONE_HINT,
            Gio.FileMonitorEvent.CREATED,
            Gio.FileMonitorEvent.RENAMED,
        ):
            if self.reload_timer_id is not None:
                GLib.source_remove(self.reload_timer_id)
            self.reload_timer_id = GLib.timeout_add(160, self._debounced_reload)

    def _debounced_reload(self) -> bool:
        self.reload_timer_id = None
        if self.current_file and self.current_file.is_file():
            self.reload_current(preserve_scroll=True)
        return False

    def reload_current(self, preserve_scroll: bool = True) -> None:
        if self.current_file and self.current_file.is_file():
            self.open_file(self.current_file, record_history=False, preserve_scroll=preserve_scroll)

    # --- WebView Callbacks & JS Bridge ---
    def _on_load_changed(self, _wv, load_event) -> None:
        if load_event == WebKit2.LoadEvent.FINISHED:
            if self.pending_anchor:
                aid = json.dumps(self.pending_anchor)
                self.pending_anchor = None
                self.webview.evaluate_javascript(
                    f"(function(){{var el=document.getElementById({aid});if(el)el.scrollIntoView({{behavior:'auto'}});}})()",
                    -1,
                    None,
                    None,
                    None,
                    None,
                )
            elif self.pending_scroll_y is not None:
                sy = self.pending_scroll_y
                self.pending_scroll_y = None
                self.webview.evaluate_javascript(
                    f"window.scrollTo(0, {sy});", -1, None, None, None, None
                )

    def _on_decide_policy(self, _wv, decision, decision_type) -> bool:
        if decision_type == WebKit2.PolicyDecisionType.NAVIGATION_ACTION:
            nav = decision.get_navigation_action()
            uri = nav.get_request().get_uri() or ""
            # Allow internal initial HTML load & in-page anchors
            if (
                uri.startswith("mdview-local://")
                or uri.startswith("mdview-asset://")
                or uri.startswith("about:")
                or "#" in uri
                and uri.split("#", 1)[0].startswith("mdview-local://")
            ):
                decision.use()
                return True
            if uri.startswith("http://") or uri.startswith("https://") or uri.startswith("mailto:"):
                decision.ignore()
                subprocess.Popen(
                    ["xdg-open", uri], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
                )
                return True
        return False

    def _on_js_message(self, _ucm, js_result) -> None:
        try:
            val = js_result.get_js_value()
            raw_json = val.to_json(0)
            msg = json.loads(raw_json)
        except Exception:
            return

        action = msg.get("action")
        if action == "active_heading":
            hid = msg.get("id", "")
            row = self.toc_rows.get(hid)
            if row is not None:
                self.toc_list.select_row(row)
        elif action == "open_link":
            kind = msg.get("kind")
            if kind == "markdown":
                p = Path(msg.get("path", ""))
                if p.is_file():
                    self.open_file(p, anchor=msg.get("anchor") or None)
                else:
                    self.status_left.set_text(f"Markdown file not found: {p}")
            elif kind == "file":
                fpath = msg.get("path", "")
                p = Path(fpath)
                if not p.exists():
                    self.status_left.set_text(f"File not found: {fpath}")
                    return
                if p.is_dir():
                    subprocess.Popen(
                        ["xdg-open", fpath], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
                    )
                    return
                # Open built-in Source Peek modal for text/source files!
                if p.suffix.lower() in (
                    ".png",
                    ".jpg",
                    ".jpeg",
                    ".webp",
                    ".gif",
                    ".pdf",
                    ".mp4",
                    ".webm",
                    ".apk",
                ):
                    subprocess.Popen(
                        ["xdg-open", fpath], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
                    )
                else:
                    SourcePeekDialog(self, fpath, msg.get("lineStart"), msg.get("lineEnd"))
            elif kind == "external":
                href = msg.get("href", "")
                if href:
                    subprocess.Popen(
                        ["xdg-open", href], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
                    )

    # --- UI Handlers ---
    def _on_toc_activated(self, _lb, row) -> None:
        hid = getattr(row, "toc_id", None)
        if hid:
            js_id = json.dumps(hid)
            self.webview.evaluate_javascript(
                f"(function(){{var el=document.getElementById({js_id});if(el)el.scrollIntoView({{behavior:'smooth'}});}})()",
                -1,
                None,
                None,
                None,
                None,
            )

    def _on_file_row_activated(self, _lb, row) -> None:
        p = getattr(row, "file_path", None)
        if p and p.is_file():
            self.open_file(p)

    def _on_brain_row_activated(self, _lb, row) -> None:
        p = getattr(row, "file_path", None)
        if p and p.is_file():
            self.open_file(p)

    def _on_toggle_sidebar(self, btn: Gtk.ToggleButton) -> None:
        active = btn.get_active()
        self.sidebar_revealer.set_reveal_child(active)
        self.cfg["sidebar_visible"] = active
        save_config(self.cfg)

    def _on_brain_btn(self, _btn) -> None:
        self.refresh_brain_list()
        self.sidebar_stack.set_visible_child_name("brain")
        self.btn_sidebar.set_active(True)

    def _on_theme_changed(self, combo: Gtk.ComboBoxText) -> None:
        theme = combo.get_active_id() or "dark"
        if theme == self.cfg.get("theme"):
            return
        self.cfg["theme"] = theme
        save_config(self.cfg)
        self._apply_gtk_theme()
        if self.current_file:
            self.reload_current(preserve_scroll=True)
        else:
            self.render_markdown_string(WELCOME_MARKDOWN, title="mdview")

    def _on_toggle_search(self, btn: Gtk.ToggleButton) -> None:
        active = btn.get_active()
        self.search_bar.set_search_mode(active)
        if active:
            self.search_entry.grab_focus()
        else:
            self.webview.get_find_controller().search_finish()
            self.search_count_lbl.set_text("")

    def _on_search_changed(self, entry: Gtk.SearchEntry) -> None:
        text = entry.get_text()
        fc = self.webview.get_find_controller()
        if not text:
            fc.search_finish()
            self.search_count_lbl.set_text("")
            return
        opts = WebKit2.FindOptions.CASE_INSENSITIVE | WebKit2.FindOptions.WRAP_AROUND
        fc.count_matches(text, opts, 500)
        fc.search(text, opts, 500)

    def _on_find_counted(self, _fc, count: int) -> None:
        self.search_count_lbl.set_text(f"{count} matches" if count else "No matches")

    def _on_find_failed(self, _fc) -> None:
        self.search_count_lbl.set_text("No matches")

    def _find_next(self) -> None:
        self.webview.get_find_controller().search_next()

    def _find_prev(self) -> None:
        self.webview.get_find_controller().search_previous()

    def adjust_zoom(self, delta: float) -> None:
        cur = self.webview.get_zoom_level()
        self.set_zoom(max(0.5, min(2.5, round(cur + delta, 2))))

    def set_zoom(self, level: float) -> None:
        self.webview.set_zoom_level(level)
        self.btn_zoom_reset.set_label(f"{int(round(level * 100))}%")
        self.cfg["zoom"] = level
        save_config(self.cfg)

    def _update_nav_buttons(self) -> None:
        self.btn_back.set_sensitive(bool(self.history_back))
        self.btn_fwd.set_sensitive(bool(self.history_fwd))

    def go_back(self) -> None:
        if not self.history_back:
            return
        prev = self.history_back.pop()
        if self.current_file:
            self.history_fwd.append(self.current_file)
        self._update_nav_buttons()
        self.open_file(prev, record_history=False)

    def go_forward(self) -> None:
        if not self.history_fwd:
            return
        nxt = self.history_fwd.pop()
        if self.current_file:
            self.history_back.append(self.current_file)
        self._update_nav_buttons()
        self.open_file(nxt, record_history=False)

    def show_open_dialog(self) -> None:
        dlg = Gtk.FileChooserDialog(
            title="Open Markdown File",
            parent=self,
            action=Gtk.FileChooserAction.OPEN,
        )
        dlg.add_buttons(
            Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_OPEN, Gtk.ResponseType.OK
        )
        if self.current_file:
            dlg.set_current_folder(str(self.current_file.parent))
        filt_md = Gtk.FileFilter()
        filt_md.set_name("Markdown files (*.md, *.markdown)")
        filt_md.add_pattern("*.md")
        filt_md.add_pattern("*.markdown")
        filt_md.add_pattern("*.mdx")
        dlg.add_filter(filt_md)
        filt_all = Gtk.FileFilter()
        filt_all.set_name("All files")
        filt_all.add_pattern("*")
        dlg.add_filter(filt_all)

        if dlg.run() == Gtk.ResponseType.OK:
            fn = dlg.get_filename()
            if fn:
                self.open_file(Path(fn))
        dlg.destroy()

    def edit_current(self) -> None:
        if self.current_file and self.current_file.is_file():
            launch_external_editor(self.current_file, None, self.cfg)

    def print_document(self) -> None:
        op = WebKit2.PrintOperation.new(self.webview)
        op.run_dialog(self)


class MdViewApp(Gtk.Application):
    def __init__(self, args: argparse.Namespace) -> None:
        super().__init__(
            application_id="org.mdview.App",
            flags=Gio.ApplicationFlags.NON_UNIQUE,
        )
        self.cli_args = args
        self.web_ctx: WebKit2.WebContext | None = None

    def do_activate(self) -> None:
        Gtk.Window.set_default_icon_name("org.mdview.App")
        if self.cli_args.peek:
            win = SourcePeekWindow(
                self,
                raw_target=self.cli_args.peek,
                line_start=self.cli_args.line,
                line_end=self.cli_args.end_line,
                theme_override=self.cli_args.theme,
            )
            win.show_all()
            win.present()
            return

        if self.web_ctx is None:
            self.web_ctx = register_custom_schemes()
        win = MdViewWindow(
            self,
            self.web_ctx,
            initial_file=self.cli_args.file,
            theme_override=self.cli_args.theme,
            open_brain=self.cli_args.brain,
            initial_anchor=self.cli_args.anchor,
        )
        win.show_all()
        win.present()


def main() -> int:
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    GLib.set_prgname("org.mdview.App")
    GLib.set_application_name("mdview")
    parser = argparse.ArgumentParser(description="mdview-gui — GTK3/WebKit2 Markdown & Source Viewer")
    parser.add_argument("file", nargs="?", help="Markdown file to open")
    parser.add_argument("--peek", metavar="PATH_OR_URI", help="Open source/text file in syntax-highlighted peek window (supports file://...#L10-L20)")
    parser.add_argument("--line", type=int, default=None, help="Start line number for --peek")
    parser.add_argument("--end-line", type=int, default=None, help="End line number for --peek")
    parser.add_argument("--anchor", default=None, help="Optional heading anchor for Markdown file")
    parser.add_argument("--theme", choices=["dark", "light", "sepia"], default=None)
    parser.add_argument("--brain", action="store_true", help="Open Antigravity Brain browser")
    args = parser.parse_args()

    app = MdViewApp(args)
    return app.run([])


if __name__ == "__main__":
    sys.exit(main())
