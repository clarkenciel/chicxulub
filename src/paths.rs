//! Files a person can point at: a path printed in a terminal, a `file:` link,
//! or one they typed.
//!
//! What is printed is only text, so whether it is a path is settled by
//! looking: a candidate that names nothing is no path. The client and the
//! server see the same files, since every endpoint is a socket on this
//! machine.

use std::path::{Path, PathBuf};

/// A file or directory that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub directory: bool,
}

impl Item {
    /// The path's last part, or all of it for one that has none, such as `/`.
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned()
    }

    /// The item at a path, if there is one.
    pub fn at(path: PathBuf) -> Option<Self> {
        let directory = std::fs::metadata(&path).ok()?.is_dir();
        Some(Self { path, directory })
    }
}

/// Where a path is relative to, and what `~` means.
#[derive(Debug, Clone, Copy)]
pub struct Base<'a> {
    pub directory: &'a str,
    pub home: Option<&'a str>,
}

impl Base<'_> {
    /// The absolute path that `text` names, whether or not anything is there.
    /// `None` for a relative one when the directory isn't known.
    pub fn resolve(&self, text: &str) -> Option<PathBuf> {
        if let Some(rest) = text.strip_prefix('~') {
            // `~somebody` is a name to look up, which is the shell's to do.
            let rest = rest.strip_prefix('/').or_else(|| rest.is_empty().then_some(""))?;
            return Some(Path::new(self.home?).join(rest));
        }
        let path = Path::new(text);
        if path.is_absolute() {
            return Some(path.to_owned());
        }
        Path::new(self.directory).is_absolute().then(|| Path::new(self.directory).join(path))
    }

    /// The first of `candidates` that exists, each also tried without what
    /// often follows a path in a sentence or a compiler's message.
    pub fn find<'t>(&self, candidates: impl IntoIterator<Item = &'t str>) -> Option<Item> {
        candidates.into_iter().flat_map(readings).find_map(|text| Item::at(self.resolve(text)?))
    }
}

/// The ways to read a piece of text as a path: whole, without the punctuation
/// after it, and without a `:line` or `:line:column`.
fn readings(text: &str) -> Vec<&str> {
    // `..` and `/` are everywhere and never what somebody means to open.
    if !text.contains(char::is_alphanumeric) || text.contains(char::is_control) {
        return Vec::new();
    }
    let bare = text.trim_end_matches(['.', ',', ':', ';', '!', '?']);
    let unnumbered = |text: &str| {
        let (path, number) = text.rsplit_once(':')?;
        let number = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
        number.then_some(path.len())
    };
    let mut all = vec![text, bare];
    let mut end = bare.len();
    while let Some(shorter) = unnumbered(&bare[..end]) {
        end = shorter;
        all.push(&bare[..end]);
    }
    all.dedup();
    all
}

/// The pieces of a line that a click on column `col` could mean, the longest
/// first: what is between quotes, which can have spaces in it, then the word.
pub fn candidates_at(line: &str, col: usize) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let Some(under) = chars.get(col) else { return Vec::new() };
    let mut found = Vec::new();
    for quote in ['\'', '"', '`'] {
        let before = chars[..col].iter().rposition(|c| *c == quote);
        let after = chars[col..].iter().position(|c| *c == quote);
        if let (Some(before), Some(after)) = (before, after) {
            found.push(chars[before + 1..col + after].iter().collect());
        }
    }
    let ends = |c: &char| c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '|');
    if !ends(under) {
        let start = chars[..col].iter().rposition(ends).map_or(0, |at| at + 1);
        let end = chars[col..].iter().position(ends).map_or(chars.len(), |at| col + at);
        found.push(chars[start..end].iter().collect());
    }
    found
}

/// The path a `file:` URL names on this machine, called `host`. `ls` puts the
/// machine's name in the links it makes.
pub fn from_url(url: &str, host: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = url.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("file://")).map(|_| &url[7..])?;
    let at = rest.find('/')?;
    let named = &rest[..at];
    if !(named.is_empty() || named.eq_ignore_ascii_case("localhost") || named.eq_ignore_ascii_case(host)) {
        return None;
    }
    let path = rest[at..].split(['?', '#']).next()?;
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok());
        out.push(escaped.unwrap_or(bytes[at]));
        at += if escaped.is_some() { 3 } else { 1 };
    }
    Some(std::ffi::OsString::from_vec(out).into())
}

/// A guess at a file's media type from its name, for choosing what to offer to
/// open it with. The server finds the real one. `None` when the name says
/// nothing.
pub fn guess_type(item: &Item) -> Option<&'static str> {
    if item.directory {
        return Some("inode/directory");
    }
    let extension = item.path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "txt" | "log" | "conf" | "ini" | "toml" | "yaml" | "yml" | "rs" | "c" | "h" | "cc" | "cpp" | "py"
        | "go" | "js" | "ts" | "lua" | "sh" | "nix" | "diff" | "patch" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "json" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "chicxulub-paths-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(folder.join("src")).unwrap();
        for name in ["src/main.rs", "my file.txt", "notes."] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        folder
    }

    #[test]
    fn a_click_finds_the_path_under_it_and_only_one_that_exists() {
        let folder = folder();
        let base = Base { directory: folder.to_str().unwrap(), home: folder.to_str() };
        let click = |line: &str, on: &str| {
            let col = line[..line.find(on).unwrap()].chars().count();
            let candidates = candidates_at(line, col);
            base.find(candidates.iter().map(String::as_str)).map(|item| item.name())
        };
        assert_eq!(click("--> src/main.rs:12:5", "main").as_deref(), Some("main.rs"));
        assert_eq!(click("é (see src/main.rs).", "main").as_deref(), Some("main.rs"));
        assert_eq!(click("it is in ~/src/main.rs, twice", "src").as_deref(), Some("main.rs"));
        assert_eq!(click("'my file.txt'  src", "file").as_deref(), Some("my file.txt"));
        assert_eq!(click("'my file.txt'  src", "src").as_deref(), Some("src"));
        assert_eq!(click("notes.", "notes").as_deref(), Some("notes."), "the whole name first");
        assert_eq!(click("src/other.rs", "other"), None);
        assert_eq!(click("src  ..", ".."), None);
        assert_eq!(click("src  ..", " "), None);
        let nowhere = Base { directory: "", home: None };
        assert_eq!(nowhere.find(["src/main.rs", "~/src"]), None);
        assert_eq!(base.resolve("~root/x"), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_link_names_a_path_on_this_machine_only() {
        let path = |url| from_url(url, "Desk").map(|path| path.to_string_lossy().into_owned());
        assert_eq!(path("file:///a/my%20file").as_deref(), Some("/a/my file"));
        assert_eq!(path("file://desk/a%").as_deref(), Some("/a%"));
        assert_eq!(path("FILE://localhost/a#L3").as_deref(), Some("/a"));
        assert_eq!(path("file://elsewhere/a"), None);
        assert_eq!(path("https://desk/a"), None);
        assert_eq!(path("é"), None);
    }
}
