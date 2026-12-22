// Rust guideline compliant 2026-12-22
//! Lightweight Mermaid-to-Unicode terminal diagram renderer (parity G-14).
//!
//! Supports the two highest-frequency diagram families in assistant
//! answers: `flowchart`/`graph` and `sequenceDiagram`. Unknown diagram
//! types return `None` so the markdown renderer keeps the source block
//! visible as a code fallback instead of dropping content.

use std::collections::{BTreeMap, HashMap, HashSet};

/// Renders a Mermaid code block body, or `None` when the diagram kind is
/// unsupported or the source is empty.
#[must_use]
pub(super) fn render(source: &str) -> Option<Vec<String>> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut lines = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));
    let header = lines.next()?;
    let body: Vec<&str> = lines.collect();
    let (kind, direction) = parse_header(header)?;
    let lines = match kind {
        Kind::Flowchart => render_flowchart(&body, direction.as_deref()),
        Kind::Sequence => render_sequence(&body),
    };
    lines.map(|lines| {
        lines
            .into_iter()
            .map(|line| line.trim_end().to_owned())
            .collect()
    })
}

enum Kind {
    Flowchart,
    Sequence,
}

fn parse_header(header: &str) -> Option<(Kind, Option<String>)> {
    let mut parts = header.split_whitespace();
    let keyword = parts.next()?.to_ascii_lowercase();
    match keyword.as_str() {
        "flowchart" | "graph" => {
            let direction = parts.next().map(str::to_ascii_uppercase);
            Some((Kind::Flowchart, direction))
        }
        "sequencediagram" => Some((Kind::Sequence, None)),
        _ => None,
    }
}

#[derive(Default)]
struct Node {
    label: String,
}

#[derive(Default)]
struct Edge {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
}

#[derive(Default)]
struct Flowchart {
    nodes: Vec<Node>,
    index: HashMap<String, usize>,
    edges: Vec<Edge>,
}

impl Flowchart {
    fn node(&mut self, id: &str, label: Option<&str>) -> usize {
        let key = id.trim().to_owned();
        if let Some(&existing) = self.index.get(&key) {
            if let Some(label) = label.filter(|value| !value.is_empty()) {
                label.clone_into(&mut self.nodes[existing].label);
            }
            return existing;
        }
        let label = label
            .filter(|value| !value.is_empty())
            .unwrap_or(key.as_str())
            .to_owned();
        let index = self.nodes.len();
        self.nodes.push(Node { label });
        self.index.insert(key, index);
        index
    }
}

/// Splits one flowchart line on `;` statements while keeping semicolons
/// inside quoted or bracketed labels intact.
fn split_statements(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = false;
    let mut depth = 0_usize;
    for ch in line.chars() {
        match ch {
            '"' => {
                quote = !quote;
                current.push(ch);
            }
            '[' | '(' | '{' if !quote => {
                depth += 1;
                current.push(ch);
            }
            ']' | ')' | '}' if !quote => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ';' if !quote && depth == 0 => {
                out.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    out.push(current);
    out
}

fn render_flowchart(body: &[&str], direction: Option<&str>) -> Option<Vec<String>> {
    let mut flow = Flowchart::default();
    for raw_line in body {
        for statement in split_statements(raw_line) {
            let line = statement.trim();
            if line.is_empty()
                || line.starts_with("subgraph")
                || line == "end"
                || line.starts_with("direction ")
                || line.starts_with("classDef ")
                || line.starts_with("class ")
                || line.starts_with("style ")
                || line.starts_with("linkStyle ")
                || line.starts_with("click ")
            {
                continue;
            }
            if !parse_flow_line(&mut flow, line) {
                return None;
            }
        }
    }
    if flow.nodes.is_empty() {
        return None;
    }
    if flow.edges.is_empty() {
        let mut lines = Vec::new();
        for node in &flow.nodes {
            lines.push(format!("[{}]", node.label));
        }
        return Some(lines);
    }
    let horizontal = matches!(direction, Some("LR" | "RL"));
    if horizontal {
        Some(render_flow_horizontal(&flow, direction == Some("RL")))
    } else {
        Some(render_flow_vertical(&flow, matches!(direction, Some("BT"))))
    }
}

fn parse_flow_line(flow: &mut Flowchart, line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut position = 0_usize;
    skip_flow_space(&chars, &mut position);
    let Some((id, label)) = parse_flow_node(&chars, &mut position) else {
        return false;
    };
    let mut current = vec![flow.node(&id, label.as_deref())];
    loop {
        skip_flow_space(&chars, &mut position);
        while position < chars.len() && chars[position] == '&' {
            position += 1;
            skip_flow_space(&chars, &mut position);
            let Some((next_id, next_label)) = parse_flow_node(&chars, &mut position) else {
                return false;
            };
            current.push(flow.node(&next_id, next_label.as_deref()));
            skip_flow_space(&chars, &mut position);
        }
        if position >= chars.len() {
            break;
        }
        let Some((arrow_label, dashed, consumed)) = parse_flow_arrow(&chars, position) else {
            return false;
        };
        position += consumed;
        skip_flow_space(&chars, &mut position);
        let Some((next_id, next_label)) = parse_flow_node(&chars, &mut position) else {
            return false;
        };
        let mut targets = vec![flow.node(&next_id, next_label.as_deref())];
        loop {
            skip_flow_space(&chars, &mut position);
            if position >= chars.len() || chars[position] != '&' {
                break;
            }
            position += 1;
            skip_flow_space(&chars, &mut position);
            let Some((target_id, target_label)) = parse_flow_node(&chars, &mut position) else {
                return false;
            };
            targets.push(flow.node(&target_id, target_label.as_deref()));
        }
        for &from in &current {
            for &to in &targets {
                flow.edges.push(Edge {
                    from,
                    to,
                    label: arrow_label.clone(),
                    dashed,
                });
            }
        }
        current = targets;
    }
    true
}

const fn skip_flow_space(chars: &[char], position: &mut usize) {
    while *position < chars.len() && chars[*position].is_whitespace() {
        *position += 1;
    }
}

fn parse_flow_node(chars: &[char], position: &mut usize) -> Option<(String, Option<String>)> {
    skip_flow_space(chars, position);
    let start = *position;
    while *position < chars.len() {
        let ch = chars[*position];
        let hyphen_in_id = ch == '-'
            && chars
                .get(*position + 1)
                .is_some_and(|next| next.is_alphanumeric() || *next == '_');
        if !(ch.is_alphanumeric() || ch == '_' || hyphen_in_id) {
            break;
        }
        *position += 1;
    }
    if *position == start {
        return None;
    }
    let id: String = chars[start..*position].iter().collect();
    skip_flow_space(chars, position);
    let label = if *position < chars.len() {
        parse_flow_label(chars, position)
    } else {
        None
    };
    // Drop an optional `:::className`.
    if chars.get(*position) == Some(&':') && chars.get(*position + 1) == Some(&':') {
        *position += 2;
        while *position < chars.len()
            && (chars[*position].is_alphanumeric() || chars[*position] == '_')
        {
            *position += 1;
        }
    }
    Some((id, label))
}

fn parse_flow_label(chars: &[char], position: &mut usize) -> Option<String> {
    let open = *chars.get(*position)?;
    let close = match open {
        '[' | '>' => ']',
        '(' => ')',
        '{' => '}',
        _ => return None,
    };
    let mut depth = 1_usize;
    let mut index = *position + 1;
    while index < chars.len() {
        let ch = chars[index];
        if ch == open && open != '>' {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        index += 1;
    }
    if depth != 0 {
        return None;
    }
    let mut raw: String = chars[*position + 1..index].iter().collect();
    *position = index + 1;
    // Support quoted labels and double-bracket `([...])` / `[[...]]` /
    // `((...))`, trimming one extra matching delimiter.
    let trimmed = raw.trim();
    if (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
    {
        raw = trimmed[1..trimmed.len() - 1].to_owned();
    }
    let raw = raw.trim().trim_matches('"').to_owned();
    Some(raw)
}

fn starts_with_chars(chars: &[char], position: usize, pattern: &str) -> bool {
    pattern
        .chars()
        .enumerate()
        .all(|(offset, ch)| chars.get(position + offset) == Some(&ch))
}

fn find_chars(chars: &[char], start: usize, pattern: &str) -> Option<usize> {
    let needle: Vec<char> = pattern.chars().collect();
    if needle.is_empty() {
        return Some(start);
    }
    let end = chars.len().saturating_sub(needle.len());
    (start..=end).find(|&index| chars[index..index + needle.len()] == needle[..])
}

fn parse_flow_arrow(chars: &[char], position: usize) -> Option<(String, bool, usize)> {
    if position >= chars.len() {
        return None;
    }
    for (prefix, dashed) in [("-->|", false), ("==>|", false), ("-.->|", true)] {
        if starts_with_chars(chars, position, prefix) {
            let after = position + prefix.chars().count();
            if let Some(close) = chars[after..].iter().position(|ch| *ch == '|') {
                let label: String = chars[after..after + close].iter().collect();
                return Some((
                    label.trim().to_owned(),
                    dashed,
                    prefix.chars().count() + close + 1,
                ));
            }
        }
    }
    for (pattern, dashed) in [
        ("--->", false),
        ("-.->", true),
        ("==>", false),
        ("-->", false),
        ("---", false),
        ("->", false),
    ] {
        if starts_with_chars(chars, position, pattern) {
            return Some((String::new(), dashed, pattern.chars().count()));
        }
    }
    for (prefix, terminator, dashed) in [
        ("--", "-->", false),
        ("-.", ".->", true),
        ("==", "==>", false),
    ] {
        if starts_with_chars(chars, position, prefix) {
            let after = position + prefix.chars().count();
            if let Some(close) = find_chars(chars, after, terminator) {
                let label: String = chars[after..close].iter().collect();
                let trimmed = label.trim();
                if !trimmed.is_empty() {
                    return Some((
                        trimmed.to_owned(),
                        dashed,
                        prefix.chars().count() + (close - after) + terminator.chars().count(),
                    ));
                }
            }
        }
    }
    None
}

fn render_flow_horizontal(flow: &Flowchart, reversed: bool) -> Vec<String> {
    let arrow = if reversed { "◀──" } else { "──▶" };
    let mut lines = Vec::new();
    let mut connected: HashSet<usize> = HashSet::new();
    for edge in &flow.edges {
        connected.insert(edge.from);
        connected.insert(edge.to);
        let from = &flow.nodes[edge.from].label;
        let to = &flow.nodes[edge.to].label;
        let (left, right) = if reversed { (to, from) } else { (from, to) };
        let connector = if edge.dashed {
            if reversed { "◀┄┄" } else { "┄┄▶" }
        } else {
            arrow
        };
        if edge.label.is_empty() {
            lines.push(format!("{left} {connector} {right}"));
        } else {
            lines.push(format!("{left} {connector}[{}] {right}", edge.label));
        }
    }
    for (index, node) in flow.nodes.iter().enumerate() {
        if !connected.contains(&index) {
            lines.push(format!("[{}]", node.label));
        }
    }
    if lines.is_empty() {
        flow.nodes
            .iter()
            .map(|node| format!("[{}]", node.label))
            .collect()
    } else {
        lines
    }
}

fn render_flow_vertical(flow: &Flowchart, bottom_up: bool) -> Vec<String> {
    let count = flow.nodes.len();
    let mut incoming: Vec<usize> = vec![0; count];
    for edge in &flow.edges {
        if edge.from != edge.to {
            incoming[edge.to] = incoming[edge.to].saturating_add(1);
        }
    }
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (index, edge) in flow.edges.iter().enumerate() {
        outgoing[edge.from].push(index);
    }
    let mut depth = vec![0_usize; count];
    let mut remaining = incoming.clone();
    let mut queue: Vec<usize> = (0..count).filter(|&index| remaining[index] == 0).collect();
    if queue.is_empty() {
        queue.push(0);
    }
    let mut processed = vec![false; count];
    while let Some(node) = queue.pop() {
        if processed[node] {
            continue;
        }
        processed[node] = true;
        for &edge_index in &outgoing[node] {
            let edge = &flow.edges[edge_index];
            depth[edge.to] = depth[edge.to].max(depth[node] + 1);
            remaining[edge.to] = remaining[edge.to].saturating_sub(1);
            if remaining[edge.to] == 0 {
                queue.push(edge.to);
            }
        }
    }
    // Cycles and disconnected nodes get a stable fallback layer.
    let mut layers: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, &layer) in depth.iter().enumerate() {
        layers.entry(layer).or_default().push(index);
    }
    let mut ordered: Vec<Vec<usize>> = layers.into_values().collect();
    if bottom_up {
        ordered.reverse();
    }
    let arrow = if bottom_up { '▲' } else { '▼' };
    let mut lines = Vec::new();
    for (layer_index, layer) in ordered.iter().enumerate() {
        if layer_index > 0 {
            lines.push("        │".to_owned());
            lines.push(format!("        {arrow}"));
        }
        let has_next_layer = layer_index + 1 < ordered.len();
        let mut labels = Vec::new();
        for &node_index in layer {
            let label = &flow.nodes[node_index].label;
            let width = unicode_width::UnicodeWidthStr::width(label.as_str()) + 2;
            lines.push(format!("┌{}┐", "─".repeat(width)));
            lines.push(format!("│ {label} │"));
            lines.push(format!("└{}┘", "─".repeat(width)));
            if has_next_layer {
                for &edge_index in &outgoing[node_index] {
                    let edge = &flow.edges[edge_index];
                    if depth[edge.to] == depth[edge.from] + 1 && !edge.label.is_empty() {
                        labels.push(format!("   [{}]", edge.label));
                    }
                }
            }
        }
        lines.extend(labels);
    }
    lines
}

fn render_sequence(body: &[&str]) -> Option<Vec<String>> {
    let mut participants: Vec<(String, String)> = Vec::new();
    let mut messages: Vec<String> = Vec::new();
    for raw in body {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("%%") || line == "autonumber" {
            continue;
        }
        if let Some((alias, name)) = parse_participant(line) {
            if !participants.iter().any(|(id, _)| id == &alias) {
                participants.push((alias, name));
            }
            continue;
        }
        if let Some(note) = line
            .strip_prefix("Note ")
            .or_else(|| line.strip_prefix("note "))
        {
            let (targets, text) = note.split_once(':').unwrap_or(("", note));
            messages.push(format!("── note {}: {}", targets.trim(), text.trim()));
            continue;
        }
        if let Some((from, arrow, to, text)) = parse_sequence_message(line) {
            let from = display_participant(&participants, &from);
            let to = display_participant(&participants, &to);
            let connector = match arrow.as_str() {
                "-->>" | "-->" | "--x" | "--)" => "⇢",
                _ => "→",
            };
            let head = format!("{from} {connector} {to}");
            if text.is_empty() {
                messages.push(head);
            } else {
                messages.push(format!("{head}: {text}"));
            }
        }
    }
    if participants.is_empty() && messages.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    if !participants.is_empty() {
        lines.push(
            participants
                .iter()
                .map(|(_, name)| format!("[{name}]"))
                .collect::<Vec<_>>()
                .join("  "),
        );
        lines.push("  │".to_owned());
    }
    lines.extend(messages);
    Some(lines)
}

fn parse_participant(line: &str) -> Option<(String, String)> {
    let rest = line
        .strip_prefix("participant ")
        .or_else(|| line.strip_prefix("actor "))?;
    let (alias, name) = rest.trim().split_once(" as ").map_or_else(
        || (rest.trim().to_owned(), rest.trim().to_owned()),
        |(alias, name)| (alias.trim().to_owned(), name.trim().to_owned()),
    );
    (!alias.is_empty()).then_some((alias, name))
}

fn display_participant(participants: &[(String, String)], id: &str) -> String {
    participants
        .iter()
        .find(|(alias, _)| alias == id)
        .map_or_else(|| id.to_owned(), |(_, name)| name.clone())
}

fn parse_sequence_message(line: &str) -> Option<(String, String, String, String)> {
    let (left, text) = line
        .split_once(':')
        .map_or((line, ""), |(left, text)| (left, text.trim()));
    let arrows = ["-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)"];
    for arrow in arrows {
        if let Some(index) = left.find(arrow) {
            let from = left[..index].trim();
            let to = left[index + arrow.len()..].trim();
            if !from.is_empty() && !to.is_empty() {
                return Some((
                    from.to_owned(),
                    arrow.to_owned(),
                    to.to_owned(),
                    text.to_owned(),
                ));
            }
        }
    }
    // Support no-colon message arrows like `A->>B`.
    None
}
