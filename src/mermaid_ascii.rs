use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone)]
pub struct AsciiDiagram {
    pub kind_label: String,
    pub lines: Vec<String>,
}

pub fn render_mermaid_ascii(code: &str, max_width: usize) -> Option<AsciiDiagram> {
    let trimmed = code.trim();
    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))?;

    let lower = first_line.to_ascii_lowercase();
    if lower.starts_with("sequencediagram") {
        return render_sequence(trimmed, max_width);
    }
    if lower.starts_with("flowchart") || lower.starts_with("graph") {
        let dir = first_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("TD")
            .to_ascii_uppercase();
        return render_flowchart(trimmed, &dir, max_width);
    }
    if lower.starts_with("statediagram") {
        return render_state(trimmed, max_width);
    }
    None
}

pub fn detect_mermaid_kind(code: &str) -> String {
    let first = code
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .unwrap_or("mermaid");
    first.split_whitespace().next().unwrap_or("mermaid").to_string()
}

#[derive(Debug, Clone)]
struct FlowEdge {
    from: String,
    to: String,
    label: String,
    dashed: bool,
    thick: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeShape {
    Rect,
    Round,
    Diamond,
}

#[derive(Debug, Clone)]
struct FlowNode {
    label: String,
    shape: NodeShape,
}

fn parse_node_token(raw: &str) -> (String, Option<FlowNode>) {
    let s = raw.trim();
    if s.is_empty() {
        return (String::new(), None);
    }
    // Find first shape opener: [, (, {
    let opener_pos = s.find(|c| matches!(c, '[' | '(' | '{'));
    let Some(pos) = opener_pos else {
        let id = s.trim_matches('"').to_string();
        return (id, None);
    };

    let id = s[..pos].trim().to_string();
    let rest = s[pos..].trim();

    let (shape, inner) = if rest.starts_with("([") && rest.ends_with("])") && rest.len() >= 4 {
        (NodeShape::Round, &rest[2..rest.len() - 2])
    } else if rest.starts_with("((") && rest.ends_with("))") && rest.len() >= 4 {
        (NodeShape::Round, &rest[2..rest.len() - 2])
    } else if rest.starts_with("[(") && rest.ends_with(")]") && rest.len() >= 4 {
        (NodeShape::Rect, &rest[2..rest.len() - 2])
    } else if rest.starts_with("[[") && rest.ends_with("]]") && rest.len() >= 4 {
        (NodeShape::Rect, &rest[2..rest.len() - 2])
    } else if rest.starts_with('{') && rest.ends_with('}') && rest.len() >= 2 {
        (NodeShape::Diamond, &rest[1..rest.len() - 1])
    } else if rest.starts_with('(') && rest.ends_with(')') && rest.len() >= 2 {
        (NodeShape::Round, &rest[1..rest.len() - 1])
    } else if rest.starts_with('[') && rest.ends_with(']') && rest.len() >= 2 {
        (NodeShape::Rect, &rest[1..rest.len() - 1])
    } else {
        (NodeShape::Rect, rest)
    };

    let cleaned = inner
        .trim()
        .trim_matches('"')
        .replace("<br/>", " / ")
        .replace("<br>", " / ")
        .replace("\\n", " / ");

    let final_id = if id.is_empty() {
        cleaned.clone()
    } else {
        id
    };

    (
        final_id,
        Some(FlowNode {
            label: cleaned,
            shape,
        }),
    )
}

fn find_next_arrow(s: &str) -> Option<(usize, usize, String, bool, bool)> {
    // Scan outside quotes and bracketed labels
    let bytes = s.as_bytes();
    let mut in_quotes = false;
    let mut bracket_depth: i32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch == '"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            match ch {
                '[' | '(' | '{' => bracket_depth += 1,
                ']' | ')' | '}' => bracket_depth = (bracket_depth - 1).max(0),
                _ => {}
            }
        }
        if !in_quotes && bracket_depth == 0 {
            let rest = &s[i..];
            // -. label .-> or -.->
            if rest.starts_with("-.->") {
                return extract_pipe_label(s, i, i + 4, true, false);
            }
            if rest.starts_with("-.") {
                if let Some(end) = rest.find(".->") {
                    let lbl = rest[2..end].trim().to_string();
                    return Some((i, i + end + 3, lbl, true, false));
                }
            }
            // ==> or == label ==>
            if rest.starts_with("==>") {
                return extract_pipe_label(s, i, i + 3, false, true);
            }
            if rest.starts_with("== ") {
                if let Some(end) = rest.find("==>") {
                    let lbl = rest[3..end].trim().to_string();
                    return Some((i, i + end + 3, lbl, false, true));
                }
            }
            // --> or ---> or -- label -->
            if rest.starts_with("-->") || rest.starts_with("--->") {
                let len = if rest.starts_with("--->") { 4 } else { 3 };
                return extract_pipe_label(s, i, i + len, false, false);
            }
            if rest.starts_with("-- ") {
                if let Some(end) = rest.find("-->") {
                    let lbl = rest[3..end].trim().to_string();
                    return Some((i, i + end + 3, lbl, false, false));
                }
            }
            // --- (undirected)
            if rest.starts_with("---") && !rest.starts_with("----") {
                return extract_pipe_label(s, i, i + 3, false, false);
            }
        }
        i += 1;
    }
    None
}

fn extract_pipe_label(
    s: &str,
    start: usize,
    arrow_end: usize,
    dashed: bool,
    thick: bool,
) -> Option<(usize, usize, String, bool, bool)> {
    let after = &s[arrow_end..];
    let trimmed = after.trim_start();
    let ws = after.len() - trimmed.len();
    if let Some(rest) = trimmed.strip_prefix('|') {
        if let Some(close) = rest.find('|') {
            let lbl = rest[..close].trim().trim_matches('"').to_string();
            return Some((start, arrow_end + ws + 1 + close + 1, lbl, dashed, thick));
        }
    }
    Some((start, arrow_end, String::new(), dashed, thick))
}

fn render_flowchart(code: &str, dir: &str, max_width: usize) -> Option<AsciiDiagram> {
    let mut nodes: HashMap<String, FlowNode> = HashMap::new();
    let mut node_order: Vec<String> = Vec::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    for raw_line in code.lines().skip(1) {
        let line = raw_line.trim().trim_end_matches(';');
        if line.is_empty()
            || line.starts_with("%%")
            || line.starts_with("style ")
            || line.starts_with("classDef ")
            || line.starts_with("class ")
            || line.starts_with("linkStyle ")
            || line.starts_with("click ")
            || line.starts_with("direction ")
            || line == "end"
            || line.starts_with("subgraph ")
        {
            continue;
        }

        // Parse chain A --> B --> C
        let mut cursor = line;
        let mut prev_id: Option<String> = None;
        let mut found_edge = false;

        while let Some((a_start, a_end, label, dashed, thick)) = find_next_arrow(cursor) {
            found_edge = true;
            let left_str = cursor[..a_start].trim();
            let from_id = if !left_str.is_empty() {
                let (id, node_opt) = parse_node_token(left_str);
                register_node(&mut nodes, &mut node_order, &id, node_opt);
                id
            } else if let Some(prev) = prev_id.clone() {
                prev
            } else {
                break;
            };

            let right_all = cursor[a_end..].trim();
            // Right segment extends up to the next arrow if chained
            let (right_tok, next_cursor) = match find_next_arrow(right_all) {
                Some((next_start, _, _, _, _)) => (&right_all[..next_start], &right_all[next_start..]),
                None => (right_all, ""),
            };

            let (to_id, to_opt) = parse_node_token(right_tok);
            if !to_id.is_empty() {
                register_node(&mut nodes, &mut node_order, &to_id, to_opt);
                edges.push(FlowEdge {
                    from: from_id,
                    to: to_id.clone(),
                    label,
                    dashed,
                    thick,
                });
                prev_id = Some(to_id);
            }
            if next_cursor.is_empty() {
                break;
            }
            cursor = next_cursor;
        }

        if !found_edge {
            let (id, node_opt) = parse_node_token(line);
            if !id.is_empty() && node_opt.is_some() {
                register_node(&mut nodes, &mut node_order, &id, node_opt);
            }
        }
    }

    if edges.is_empty() && node_order.is_empty() {
        return None;
    }

    let mut lines = Vec::new();
    let is_lr = matches!(dir, "LR" | "RL");
    let box_label = |id: &str| -> String {
        match nodes.get(id) {
            Some(n) => match n.shape {
                NodeShape::Rect => format!("[ {} ]", n.label),
                NodeShape::Round => format!("( {} )", n.label),
                NodeShape::Diamond => format!("◇ {} ◇", n.label),
            },
            None => format!("[ {} ]", id),
        }
    };

    if is_lr {
        // Render clean horizontal flow rows for each edge/chain
        // Group linear chains if simple
        for edge in &edges {
            let from_b = box_label(&edge.from);
            let to_b = box_label(&edge.to);
            let arrow = format_arrow(&edge.label, edge.dashed, edge.thick);
            let combined = format!("{} {} {}", from_b, arrow, to_b);
            if combined.width() <= max_width.saturating_sub(2) {
                lines.push(combined);
            } else {
                lines.push(from_b);
                lines.push(format!("  ╰{} {}", arrow, to_b));
            }
        }
    } else {
        // Top-down boxed flowchart
        // Draw each edge with crisp Unicode boxes or clean hierarchical layout
        if edges.len() <= 12 && max_width >= 40 {
            let mut printed_boxes: HashMap<String, bool> = HashMap::new();
            for (idx, edge) in edges.iter().enumerate() {
                let from_node = nodes.get(&edge.from);
                let to_node = nodes.get(&edge.to);

                if !printed_boxes.contains_key(&edge.from) || idx == 0 {
                    draw_box(
                        &mut lines,
                        from_node.map(|n| n.label.as_str()).unwrap_or(&edge.from),
                        from_node.map(|n| n.shape).unwrap_or(NodeShape::Rect),
                        max_width,
                    );
                    printed_boxes.insert(edge.from.clone(), true);
                } else {
                    lines.push(format!("  From {}", box_label(&edge.from)));
                }

                let stem = if edge.dashed { "┆" } else if edge.thick { "║" } else { "│" };
                if edge.label.is_empty() {
                    lines.push(format!("     {}", stem));
                    lines.push("     ▼".to_string());
                } else {
                    lines.push(format!("     {} {}", stem, edge.label));
                    lines.push("     ▼".to_string());
                }

                draw_box(
                    &mut lines,
                    to_node.map(|n| n.label.as_str()).unwrap_or(&edge.to),
                    to_node.map(|n| n.shape).unwrap_or(NodeShape::Rect),
                    max_width,
                );
                printed_boxes.insert(edge.to.clone(), true);
                if idx + 1 < edges.len() && edges[idx + 1].from != edge.to {
                    lines.push(String::new());
                }
            }
        } else {
            for edge in &edges {
                let from_b = box_label(&edge.from);
                let to_b = box_label(&edge.to);
                let arrow = format_arrow(&edge.label, edge.dashed, edge.thick);
                lines.push(format!("{} {} {}", from_b, arrow, to_b));
            }
        }
    }

    if lines.is_empty() {
        for id in &node_order {
            lines.push(box_label(id));
        }
    }

    Some(AsciiDiagram {
        kind_label: format!("Mermaid flowchart ({})", dir),
        lines,
    })
}

fn draw_box(lines: &mut Vec<String>, label: &str, shape: NodeShape, max_width: usize) {
    let max_inner = max_width.saturating_sub(8).max(12);
    let truncated = truncate_width(label, max_inner);
    let w = truncated.width();
    let pad = w + 2;
    let (tl, tr, bl, br) = match shape {
        NodeShape::Round => ('╭', '╮', '╰', '╯'),
        NodeShape::Diamond => ('◇', '◇', '◇', '◇'),
        NodeShape::Rect => ('┌', '┐', '└', '┘'),
    };
    lines.push(format!("  {}{}{}", tl, "─".repeat(pad), tr));
    lines.push(format!("  │ {} │", truncated));
    lines.push(format!("  {}{}{}", bl, "─".repeat(pad), br));
}

fn format_arrow(label: &str, dashed: bool, thick: bool) -> String {
    let seg = if dashed {
        "╌"
    } else if thick {
        "═"
    } else {
        "─"
    };
    if label.is_empty() {
        format!("{}{}▶", seg, seg)
    } else {
        format!("{}{} {} {}{}▶", seg, seg, label, seg, seg)
    }
}

fn register_node(
    nodes: &mut HashMap<String, FlowNode>,
    order: &mut Vec<String>,
    id: &str,
    node_opt: Option<FlowNode>,
) {
    if id.is_empty() {
        return;
    }
    if !order.iter().any(|x| x == id) {
        order.push(id.to_string());
    }
    if let Some(n) = node_opt {
        nodes.insert(id.to_string(), n);
    } else {
        nodes.entry(id.to_string()).or_insert_with(|| FlowNode {
            label: id.to_string(),
            shape: NodeShape::Rect,
        });
    }
}

fn render_state(code: &str, max_width: usize) -> Option<AsciiDiagram> {
    let mut lines = Vec::new();
    for raw in code.lines().skip(1) {
        let l = raw.trim();
        if l.is_empty() || l.starts_with("%%") {
            continue;
        }
        if let Some((left, right)) = l.split_once("-->") {
            let from = left.trim().replace("[*]", "●");
            let (to, lbl) = match right.split_once(':') {
                Some((t, msg)) => (t.trim().replace("[*]", "◉"), msg.trim()),
                None => (right.trim().replace("[*]", "◉"), ""),
            };
            let row = if lbl.is_empty() {
                format!("[ {} ] ──▶ [ {} ]", from, to)
            } else {
                format!("[ {} ] ── {} ──▶ [ {} ]", from, lbl, to)
            };
            lines.push(truncate_width(&row, max_width.saturating_sub(2)));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(AsciiDiagram {
        kind_label: "Mermaid stateDiagram".to_string(),
        lines,
    })
}

#[derive(Debug, Clone)]
struct SeqMsg {
    from: String,
    to: String,
    text: String,
    dashed: bool,
}

fn render_sequence(code: &str, max_width: usize) -> Option<AsciiDiagram> {
    let mut participants: Vec<String> = Vec::new();
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut msgs: Vec<SeqMsg> = Vec::new();

    for raw in code.lines().skip(1) {
        let l = raw.trim();
        if l.is_empty() || l.starts_with("%%") || l.starts_with("autonumber") {
            continue;
        }
        if let Some(rest) = l
            .strip_prefix("participant ")
            .or_else(|| l.strip_prefix("actor "))
        {
            if let Some((id, alias)) = rest.split_once(" as ") {
                let id = id.trim().to_string();
                let alias = alias.trim().to_string();
                if !participants.contains(&id) {
                    participants.push(id.clone());
                }
                aliases.insert(id, alias);
            } else {
                let id = rest.trim().to_string();
                if !participants.contains(&id) {
                    participants.push(id);
                }
            }
            continue;
        }

        // Parse arrows: ->>, -->>, ->, -->
        for (pat, dashed) in [("-->>", true), ("->>", false), ("-->", true), ("->", false)] {
            if let Some((lhs, rhs)) = l.split_once(pat) {
                let from = lhs.trim().to_string();
                let (to_raw, text) = match rhs.split_once(':') {
                    Some((t, m)) => (t.trim(), m.trim()),
                    None => (rhs.trim(), ""),
                };
                let to = to_raw.trim_start_matches(&['+', '-'][..]).to_string();
                if !from.is_empty() && !to.is_empty() {
                    if !participants.contains(&from) {
                        participants.push(from.clone());
                    }
                    if !participants.contains(&to) {
                        participants.push(to.clone());
                    }
                    msgs.push(SeqMsg {
                        from,
                        to,
                        text: text.to_string(),
                        dashed,
                    });
                }
                break;
            }
        }
    }

    if msgs.is_empty() {
        return None;
    }

    let display = |id: &str| -> String { aliases.get(id).cloned().unwrap_or_else(|| id.to_string()) };

    // Compact lifeline sequence view if <= 4 participants and fits width; else clean numbered protocol trace
    let mut lines = Vec::new();
    let header_bar = participants
        .iter()
        .map(|p| format!("[ {} ]", display(p)))
        .collect::<Vec<_>>()
        .join("   ");

    if header_bar.width() <= max_width.saturating_sub(2) && participants.len() <= 5 {
        lines.push(header_bar);
        lines.push("─".repeat(max_width.min(64).max(20)));
    }

    for (i, m) in msgs.iter().enumerate() {
        let arrow = if m.dashed { "╌╌▶" } else { "──▶" };
        let row = if m.text.is_empty() {
            format!("{:>2}. {} {} {}", i + 1, display(&m.from), arrow, display(&m.to))
        } else {
            format!(
                "{:>2}. {} {} {} : {}",
                i + 1,
                display(&m.from),
                arrow,
                display(&m.to),
                m.text
            )
        };
        lines.push(row);
    }

    Some(AsciiDiagram {
        kind_label: "Mermaid sequenceDiagram".to_string(),
        lines,
    })
}

fn truncate_width(s: &str, max_w: usize) -> String {
    if s.width() <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw + 1 > max_w {
            out.push('…');
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}
