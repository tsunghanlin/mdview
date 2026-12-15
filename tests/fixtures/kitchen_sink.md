---
title: mdview Full Feature Stress Test
author: Antigravity
tags: markdown, mermaid, katex, carousel
---

# mdview Syntax Compatibility Test

This document verifies **Antigravity Markdown dialect** parity across CLI, TUI, and GUI, including currency disambiguation: GPU prices rose from $100 to $200, while time complexity remains $O(n \log n)$ and $\alpha + \beta = \gamma$.

$$
E = \sqrt{(pc)^2 + (m_0 c^2)^2}
$$

## 1. GitHub Alerts (Single-Line and Multi-Line)

> [!NOTE] Single-line alert syntax is recognized cleanly without falling back to a plain blockquote.

> [!TIP]
> Multi-line tip: press <kbd>t</kbd> to toggle the outline or <kbd>g</kbd> to launch the GTK3/WebKit2 GUI.

> [!IMPORTANT]
> References: [Cargo.toml](file:///workspace/mdview/Cargo.toml#L1-L15) and duplicate line-badge check [main.rs:10](file:///workspace/mdview/src/main.rs#L10).

> [!WARNING]
> Avoid writing large temporary build artifacts into RAM-backed `/tmp`.

> [!CAUTION]
> Inline script sanitization test: <script>alert('xss')</script><span onclick="evil()">safe text</span>

## 2. Antigravity Carousel (With Nested Code Block)

````carousel
```rust
fn main() {
    println!("Slide 1: Rust nested code block inside carousel");
}
```
<!-- slide -->
![Sample SVG Icon](../../assets/mdview.svg)
<!-- slide -->
> [!TIP]
> Slide 3 of a carousel can also contain tables or GitHub alerts!
````

## 3. Mermaid Diagrams (Flowchart + Sequence)

```mermaid
flowchart LR
    MD["Markdown Source"] -->|"Single AST"| CORE["Rust Parser"]
    CORE -->|"ANSI + Unicode"| TUI["ratatui TUI"]
    CORE -->|"Offline HTML"| GUI["GTK3 + WebKit2"]
```

```mermaid
sequenceDiagram
    participant U as User
    participant G as mdview-gui
    participant R as mdview (Rust)
    U->>G: Open artifact.md
    G->>R: --render-json
    R-->>G: TOC + Offline HTML (<5ms)
```

## 4. GFM Table (Unicode Width Alignment)

| Surface | Engine | Startup | Notes |
| :--- | :---: | ---: | :--- |
| CLI / TUI | Rust (`ratatui`) | `~3 ms` | Exact `unicode-width` wrapping → ✓ |
| Desktop GUI | GTK3 + WebKit2 | `~180 ms` | Offline Mermaid 11 + KaTeX 0.16 |

## 5. Task Lists, Details, and Footnotes

- [x] Rust core parser
- [x] Offline Mermaid + KaTeX
- [ ] Future enhancement: terminal box-drawing for Mermaid ER diagrams[^1]

<details>
<summary>Expand advanced notes (with inline Markdown)</summary>

Collapsible sections still support **bold**, `inline code`, and H<sub>2</sub>O / x<sup>2</sup>.

</details>

[^1]: Unsupported diagram types such as `erDiagram` and `xychart-beta` display a formatted source card in the terminal with a hint to press `g` for GUI SVG rendering.
