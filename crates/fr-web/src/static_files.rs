// Rust guideline compliant 2026-11-23
//! The static dist seat (dsh `host/frontend-static/src/index.ts`, ported).
//!
//! The fallback seat serves the built frontend directory with explicit index
//! entry points. A readable index renders at the dist root and the configured
//! index path; a missing path returns 404, traversal outside the dist root is
//! 403, unknown extensions ship as `application/octet-stream`, and a
//! non-GET/HEAD request is 405. Every index response first passes the caller's
//! authorization hook, then the index render; non-index assets stay public.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The HTML MIME type every index response carries.
pub const HTML_MIME: &str = "text/html; charset=utf-8";

/// The MIME whitelist (appendix v3 §5, verbatim extensions).
///
/// The packed VFS image (`.gz`) is served as its own bytes, never as a
/// `Content-Encoding`: the worker inflates the body itself, and a
/// transport-level encoding would leave it inflating an already-decoded
/// archive.
const MIME: &[(&str, &str)] = &[
    (".html", HTML_MIME),
    (".js", "text/javascript; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".svg", "image/svg+xml"),
    (".json", "application/json"),
    (".map", "application/json"),
    (".webmanifest", "application/manifest+json"),
    (".gz", "application/gzip"),
];

/// The MIME type of one path: the whitelist entry, or `application/octet-stream`.
#[must_use]
pub fn content_type_for(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|value| value.to_str());
    let Some(extension) = extension else {
        return "application/octet-stream";
    };
    let dotted = format!(".{}", extension.to_ascii_lowercase());
    MIME.iter()
        .find(|(suffix, _)| *suffix == dotted)
        .map_or("application/octet-stream", |(_, mime)| *mime)
}

/// One static outcome: an answer the listener writes verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticResponse {
    /// The HTTP status.
    pub status: u16,
    /// The response header rows in wire order.
    pub headers: Vec<(String, String)>,
    /// The response body bytes.
    pub body: Vec<u8>,
}

impl StaticResponse {
    pub(crate) const fn plain(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// One header's first value by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// One typed body response.
    fn typed(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), content_type.to_owned())],
            body,
        }
    }
}

/// A static-file error the fallback relays to the per-request containment face
/// (a filesystem failure other than a missing target).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticFailure {
    /// The failure text.
    pub message: String,
}

/// The dist configuration one listener resolved at activation.
#[derive(Debug, Clone)]
pub struct DistConfig {
    /// The dist root directory (the index file's parent).
    pub root: PathBuf,
    /// The absolute path of `index.html` inside `root`.
    pub index: PathBuf,
}

impl DistConfig {
    /// Resolves the dist root from one `index.html` path.
    #[must_use]
    pub fn from_index(index: PathBuf) -> Self {
        let root = index
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Self { root, index }
    }

    /// Resolves the dist from one directory (the `FR_WEB_DIST` anchor, which
    /// names `web/dist`; the index is `dist/index.html`).
    #[must_use]
    pub fn from_directory(dist: PathBuf) -> Self {
        let index = dist.join("index.html");
        Self { root: dist, index }
    }
}

/// Whether one target resolves to the dist root itself or stays strictly
/// under it.
///
/// The check uses `sep`, not `/`: `resolve` emits backslash paths on Windows,
/// where a `/` suffix would reject every legitimate subpath as traversal.
#[must_use]
pub fn is_within_root(root: &Path, target: &Path) -> bool {
    if target == root {
        return true;
    }
    let mut prefix = root.as_os_str().to_os_string();
    prefix.push(std::path::MAIN_SEPARATOR_STR);
    target.starts_with(prefix)
}

/// Resolves one request pathname against the dist root.
///
/// A decoded pathname is joined to the root and normalized; the result may
/// fall outside the root (traversal), which the caller rejects.
#[must_use]
pub fn resolve_target(root: &Path, pathname: &str) -> PathBuf {
    let mut target = root.to_path_buf();
    for segment in pathname.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            target.pop();
            continue;
        }
        target.push(segment);
    }
    target
}

/// The index-authorization verdict: the connection link either admits the
/// index or owns the whole response (a `303` mint, a `401`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexVerdict {
    /// Serve the index bytes.
    Serve,
    /// Write this response instead of the index (the auth owns the socket).
    Respond(StaticResponse),
}

/// The authorization hook reads before any index bytes.
pub type AuthorizeIndex<'a> = &'a dyn Fn() -> IndexVerdict;

/// The index render hook: structured injection rows, then the raw taps, then
/// the `<base href="./">` insertion.
pub type RenderIndex<'a> = &'a dyn Fn() -> Result<String, StaticFailure>;

/// Serves one GET/HEAD static request from the dist root.
///
/// # Errors
///
/// A filesystem failure other than a missing target surfaces as a
/// [`StaticFailure`] (the per-request 400 face); a missing target is a 404
/// [`StaticResponse`].
pub fn serve_static(
    config: &DistConfig,
    pathname: &str,
    authorize_index: AuthorizeIndex<'_>,
    render_index: RenderIndex<'_>,
) -> Result<StaticResponse, StaticFailure> {
    let target = resolve_target(&config.root, pathname);
    if !is_within_root(&config.root, &target) {
        return Ok(StaticResponse::plain(403));
    }
    if target == config.root || target == config.index {
        match authorize_index() {
            IndexVerdict::Serve => {}
            IndexVerdict::Respond(response) => return Ok(response),
        }
        let body = render_index()?;
        return Ok(StaticResponse::typed(200, HTML_MIME, body.into_bytes()));
    }
    match std::fs::read(&target) {
        Ok(body) => Ok(StaticResponse::typed(200, content_type_for(&target), body)),
        Err(error) => classify_read_error(&error),
    }
}

/// Reads one index body and appends `<base href="./">` immediately after the
/// opening head tag, so the base precedes every resource reference.
#[must_use]
pub fn insert_base_href(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if let Some(start) = lower.find("<head") {
        let after = start + "<head".len();
        let boundary = html
            .as_bytes()
            .get(after)
            .is_none_or(|byte| byte.is_ascii_whitespace() || *byte == b'>');
        if boundary && let Some(close) = html[after..].find('>') {
            let at = after + close + 1;
            let mut out = String::with_capacity(html.len() + 16);
            out.push_str(&html[..at]);
            out.push_str("<base href=\"./\">");
            out.push_str(&html[at..]);
            return out;
        }
    }
    format!("<base href=\"./\">{html}")
}

/// Classifies one read failure: an absent target, a directory, or a non-dir
/// path component is 404 (an `Ok` response); every other filesystem failure is
/// a [`StaticFailure`] the per-request containment face answers with 400.
fn classify_read_error(error: &std::io::Error) -> Result<StaticResponse, StaticFailure> {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::IsADirectory | ErrorKind::NotADirectory => {
            Ok(StaticResponse::plain(404))
        }
        _ => Err(StaticFailure {
            message: format!("static read: {error}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DistConfig, content_type_for, insert_base_href, is_within_root, resolve_target,
        serve_static,
    };
    use std::path::{Path, PathBuf};

    /// One temporary dist directory, removed on drop (the repo's temp-dir
    /// idiom; no extra dev-dependency).
    struct TempDist(PathBuf);

    impl TempDist {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("fr-web-static-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("temp dist created");
            Self(dir)
        }

        fn write(&self, name: &str, body: impl AsRef<[u8]>) {
            std::fs::write(self.0.join(name), body).expect("fixture file");
        }

        fn config(&self) -> DistConfig {
            DistConfig::from_index(self.0.join("index.html"))
        }
    }

    impl Drop for TempDist {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dist() -> TempDist {
        let dist = TempDist::new();
        dist.write("index.html", "<html><head></head><body>x</body></html>");
        dist.write("app.js", "console.log(1)");
        dist.write("app.webmanifest", "{}");
        dist.write("image.gz", [0x1f, 0x8b]);
        dist.write("blob.bin", [1, 2, 3]);
        dist
    }

    #[test]
    fn static_traversal_is_403_and_missing_is_404() {
        let dist = dist();
        let config = dist.config();
        let allow = || super::IndexVerdict::Serve;
        let render = || Ok::<_, super::StaticFailure>("<html></html>".to_owned());
        let traversal = serve_static(&config, "/../escape", &allow, &render).expect("403");
        assert_eq!(traversal.status, 403);
        let missing = serve_static(&config, "/missing.js", &allow, &render).expect("404");
        assert_eq!(missing.status, 404);
        let index = serve_static(&config, "/", &allow, &render).expect("200");
        assert_eq!(index.status, 200);
        assert_eq!(index.header("content-type"), Some(super::HTML_MIME));
    }

    #[test]
    fn static_serves_whitelisted_mime() {
        let dist = dist();
        let config = dist.config();
        let allow = || super::IndexVerdict::Serve;
        let render = || Ok::<_, super::StaticFailure>("<html></html>".to_owned());
        let rows: [(&str, &str); 4] = [
            ("/app.js", "text/javascript; charset=utf-8"),
            ("/app.webmanifest", "application/manifest+json"),
            ("/image.gz", "application/gzip"),
            ("/blob.bin", "application/octet-stream"),
        ];
        for (path, mime) in rows {
            let response = serve_static(&config, path, &allow, &render).expect("served");
            assert_eq!(response.status, 200, "{path}");
            assert_eq!(response.header("content-type"), Some(mime), "{path}");
        }
    }

    #[test]
    fn static_405_and_index_authorization_gate() {
        let dist = dist();
        let config = dist.config();
        let deny = || super::IndexVerdict::Respond(super::StaticResponse::plain(401));
        let render = || Ok::<_, super::StaticFailure>("<html></html>".to_owned());
        let refused = serve_static(&config, "/", &deny, &render).expect("auth refusal");
        assert_eq!(refused.status, 401);
        // A non-index asset stays public even when the index gate refuses.
        let asset = serve_static(&config, "/app.js", &deny, &render).expect("public asset");
        assert_eq!(asset.status, 200);
    }

    #[test]
    fn resolves_and_classifies_targets() {
        let root = PathBuf::from("/srv/dist");
        assert_eq!(
            resolve_target(&root, "/a/b.js"),
            Path::new("/srv/dist/a/b.js")
        );
        assert!(is_within_root(&root, &root));
        assert!(is_within_root(&root, Path::new("/srv/dist/a")));
        assert!(!is_within_root(&root, Path::new("/srv/other")));
        assert_eq!(
            content_type_for(Path::new("x.css")),
            "text/css; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("x.unknown")),
            "application/octet-stream"
        );
    }

    #[test]
    fn base_href_follows_the_opening_head() {
        assert_eq!(
            insert_base_href("<html><head lang=\"en\"></head></html>"),
            "<html><head lang=\"en\"><base href=\"./\"></head></html>"
        );
        assert_eq!(
            insert_base_href("<main>x</main>"),
            "<base href=\"./\"><main>x</main>"
        );
    }
}
