// Rust guideline compliant 2026-11-23
//! Structured index injections (dsh `host/webserver/src/injections.ts`, ported).
//!
//! Rows are pure JSON data a contributor supplies per render: a row is either
//! a `globalThis` assignment, an inline or external classic script, an advisory
//! script preload, a style element, or a raw markup fragment, each carrying its
//! document region. [`render_index_injections`] renders the head rows right
//! after the opening head tag and the body rows right after the opening body
//! tag, then appends the boot-readiness settle script.

use serde::{Deserialize, Serialize};

/// The document region a rendered row lands in: after the opening head or
/// body tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    /// Immediately after the opening `<head>` tag.
    Head,
    /// Immediately after the opening `<body>` tag.
    Body,
}

/// One structured index injection row (the dsh `IndexInjection` union).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Injection {
    /// Assign a JSON-serializable value to a `globalThis` property, ahead of
    /// later script rows (always in the head).
    Global {
        /// The `globalThis` property name.
        name: String,
        /// The JSON value; a missing value renders `undefined`.
        #[serde(default)]
        value: serde_json::Value,
    },
    /// Inline classic script. `text` must not contain `</script`, which would
    /// close the element early.
    Script {
        /// The document region.
        placement: Placement,
        /// The inline script text.
        text: String,
    },
    /// External classic script, executed in table order.
    #[serde(rename = "script-src")]
    ScriptSrc {
        /// The document region.
        placement: Placement,
        /// The script URL (HTML-attribute escaped on render).
        src: String,
    },
    /// Advisory preload for an external classic script (always in the head).
    #[serde(rename = "script-preload")]
    ScriptPreload {
        /// The script URL (HTML-attribute escaped on render).
        src: String,
    },
    /// A `<style>` element in the head. `text` must not contain `</style`.
    Style {
        /// The style text.
        text: String,
    },
    /// Raw markup fragment.
    Html {
        /// The document region.
        placement: Placement,
        /// The raw markup.
        html: String,
    },
}

impl Injection {
    /// The document region this row renders into.
    #[must_use]
    pub const fn placement(&self) -> Placement {
        match self {
            Self::Global { .. } | Self::ScriptPreload { .. } | Self::Style { .. } => {
                Placement::Head
            }
            Self::Script { placement, .. }
            | Self::ScriptSrc { placement, .. }
            | Self::Html { placement, .. } => *placement,
        }
    }
}

/// Escapes a row value before placing it in a quoted HTML attribute.
fn escape_html_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Renders one row to markup.
fn render_row(row: &Injection) -> String {
    match row {
        Injection::Global { name, value } => {
            // `<` is escaped in the JSON so a row-controlled string cannot
            // break out of the script element.
            let name = escaped_json(&serde_json::Value::String(name.clone()));
            let value = match value {
                serde_json::Value::Null => "undefined".to_owned(),
                other => escaped_json(other),
            };
            format!("<script>globalThis[{name}] = {value}</script>")
        }
        Injection::Script { text, .. } => format!("<script>{text}</script>"),
        Injection::ScriptSrc { src, .. } => {
            format!("<script src=\"{}\"></script>", escape_html_attribute(src))
        }
        Injection::ScriptPreload { src } => format!(
            "<link rel=\"preload\" as=\"script\" href=\"{}\">",
            escape_html_attribute(src)
        ),
        Injection::Style { text } => format!("<style>{text}</style>"),
        Injection::Html { html, .. } => html.clone(),
    }
}

/// Serializes a JSON value with every `<` escaped as `\u003c`.
fn escaped_json(value: &serde_json::Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".to_owned())
        .replace('<', "\\u003c")
}

/// The boot-readiness tail.
///
/// It creates and resolves the `__FR_BOOT_READY__` deferred in one
/// statement, because every row is already in the document text. The client
/// entry awaits its `.promise` before reading any injected state.
pub const READY_MARKUP: &str =
    "<script>(globalThis.__FR_BOOT_READY__ ??= Promise.withResolvers()).resolve()</script>";

/// Inserts `markup` into `html` at byte offset `at` (callers pass an offset on
/// a character boundary — the match end of an ASCII tag).
fn splice(html: &str, at: usize, markup: &str) -> String {
    let mut out = String::with_capacity(html.len() + markup.len());
    out.push_str(&html[..at]);
    out.push_str(markup);
    out.push_str(&html[at..]);
    out
}

/// Finds the end offset of the first opening `tag` element (matching an
/// optional attribute list), or `None` when the tag is absent.
fn opening_tag_end(html: &str, tag: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("<{tag}");
    let mut from = 0;
    while let Some(relative) = lower[from..].find(&needle) {
        let start = from + relative;
        let after = start + needle.len();
        // The name must end at the tag boundary: `<head>` or `<head x>`, not
        // `<header>`.
        match html.as_bytes().get(after) {
            Some(byte) if byte.is_ascii_whitespace() || *byte == b'>' => {}
            Some(_) => {
                from = after;
                continue;
            }
            None => return None,
        }
        return html[after..].find('>').map(|close| after + close + 1);
    }
    None
}

/// Renders rows into an index.html body.
///
/// Head rows land immediately after the opening head tag, body rows
/// immediately after the opening body tag, each group in table order, and the
/// boot-readiness tail after the last body row.
///
/// A headless fixture page without `<head>` receives the head rows prepended
/// (keeping them ahead of every document script); a body-less fragment
/// receives the body rows appended, where the HTML parser has already
/// synthesized a body.
#[must_use]
pub fn render_index_injections(html: &str, rows: &[Injection]) -> String {
    let mut head = String::new();
    let mut body = String::new();
    for row in rows {
        let markup = render_row(row);
        match row.placement() {
            Placement::Head => head.push_str(&markup),
            Placement::Body => body.push_str(&markup),
        }
    }
    body.push_str(READY_MARKUP);
    let mut out = html.to_owned();
    if !head.is_empty() {
        out = opening_tag_end(&out, "head")
            .map_or_else(|| format!("{head}{out}"), |at| splice(&out, at, &head));
    }
    if !body.is_empty() {
        out = opening_tag_end(&out, "body")
            .map_or_else(|| format!("{out}{body}"), |at| splice(&out, at, &body));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Injection, Placement, READY_MARKUP, render_index_injections};

    #[test]
    fn renders_rows_in_registration_order_with_boot_ready_tail() {
        let rows = vec![
            Injection::Script {
                placement: Placement::Head,
                text: "window.__Q__=1".to_owned(),
            },
            Injection::ScriptSrc {
                placement: Placement::Head,
                src: "/plugins/a.js".to_owned(),
            },
            Injection::ScriptPreload {
                src: "/plugins/b.js".to_owned(),
            },
            Injection::Global {
                name: "__FR_BOOT__".to_owned(),
                value: serde_json::json!({ "rev": 1 }),
            },
            Injection::Style {
                text: "body{margin:0}".to_owned(),
            },
            Injection::Html {
                placement: Placement::Head,
                html: "<meta name=\"probe\">".to_owned(),
            },
            Injection::Script {
                placement: Placement::Body,
                text: "window.__P__=1".to_owned(),
            },
        ];
        let html = render_index_injections("<html><head></head><body>shell</body></html>", &rows);
        let order = [
            "<head>",
            "<script>window.__Q__=1</script>",
            "<script src=\"/plugins/a.js\"></script>",
            "<link rel=\"preload\" as=\"script\" href=\"/plugins/b.js\">",
            "globalThis[\"__FR_BOOT__\"] = {\"rev\":1}",
            "<style>body{margin:0}</style>",
            "<meta name=\"probe\">",
            "<body>",
            "<script>window.__P__=1</script>",
            READY_MARKUP,
        ]
        .map(|part| html.find(part));
        assert!(order.iter().all(Option::is_some), "{html}");
        let positions: Vec<usize> = order.iter().map(|at| at.unwrap()).collect();
        let mut sorted = positions.clone();
        sorted.sort_unstable();
        assert_eq!(positions, sorted, "rows render in table order: {html}");
    }

    #[test]
    fn escapes_script_and_attribute_breaking_content() {
        let rows = vec![
            Injection::Global {
                name: "__FR_BOOT__".to_owned(),
                value: serde_json::json!({ "rev": "</script><b>" }),
            },
            Injection::ScriptSrc {
                placement: Placement::Head,
                src: "/plugins/a.js?rev=\"1\"&x=<y>".to_owned(),
            },
        ];
        let html = render_index_injections("<head></head><body></body>", &rows);
        assert!(
            html.contains("globalThis[\"__FR_BOOT__\"] = {\"rev\":\"\\u003c/script>\\u003cb>\"}"),
            "{html}"
        );
        assert!(
            html.contains(
                "<script src=\"/plugins/a.js?rev=&quot;1&quot;&amp;x=&lt;y&gt;\"></script>"
            ),
            "{html}"
        );
    }

    #[test]
    fn tag_less_fragments_prepend_and_append() {
        let rows = vec![
            Injection::Script {
                placement: Placement::Head,
                text: "H".to_owned(),
            },
            Injection::Script {
                placement: Placement::Body,
                text: "B".to_owned(),
            },
        ];
        let html = render_index_injections("<main>x</main>", &rows);
        assert_eq!(
            html,
            format!("<script>H</script><main>x</main><script>B</script>{READY_MARKUP}")
        );
    }

    #[test]
    fn opening_tag_matching_respects_the_name_boundary() {
        let rows = vec![Injection::Script {
            placement: Placement::Head,
            text: "H".to_owned(),
        }];
        let html = render_index_injections("<header>nav</header><head lang=\"en\"></head>", &rows);
        assert_eq!(html.find("<header>"), Some(0), "{html}");
        assert!(
            html.contains("<head lang=\"en\"><script>H</script></head>"),
            "{html}"
        );
    }
}
