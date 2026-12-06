//! What may be done with an OSC 8 link.
//!
//! A link's target is whatever the program printing it chose, and the text
//! drawn over it need not say what it is. So nothing here runs on its own: a
//! link is opened only when [`open`] is called, and the UI calls that only
//! from the menu item the person chose. And only a few kinds of target are
//! handed to the desktop at all.

use std::io;
use std::process::{Command, Stdio};

/// The schemes handed to `xdg-open`. Anything else, `javascript:`, `data:`,
/// `ssh:`, `vnc:` and the custom handlers a desktop has registered among
/// them, is refused: this is untrusted text, and a handler is a program.
pub const SAFE_SCHEMES: [&str; 4] = ["http", "https", "mailto", "file"];

/// Why a link was not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not a URL with a scheme at all.
    Malformed,
    /// A scheme that is not in [`SAFE_SCHEMES`].
    Scheme(String),
    /// Control characters or whitespace, which no URL carries and which a
    /// program could use to hide the end of what is shown.
    Unprintable,
    /// A `file:` URL on another machine.
    RemoteFile,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Malformed => write!(f, "not a URL"),
            Refused::Scheme(scheme) => write!(f, "{scheme}: links are not opened"),
            Refused::Unprintable => write!(f, "the link has control characters in it"),
            Refused::RemoteFile => write!(f, "a file on another machine is not opened"),
        }
    }
}

/// Whether a target is one to hand to the desktop.
pub fn check(url: &str) -> Result<(), Refused> {
    if url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err(Refused::Unprintable);
    }
    let Some((scheme, rest)) = url.split_once(':') else { return Err(Refused::Malformed) };
    let valid = scheme.chars().next().is_some_and(|first| first.is_ascii_alphabetic())
        && scheme.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
    if !valid {
        return Err(Refused::Malformed);
    }
    let scheme = scheme.to_ascii_lowercase();
    if !SAFE_SCHEMES.contains(&scheme.as_str()) {
        return Err(Refused::Scheme(scheme));
    }
    if scheme == "file"
        && let Some(authority) = rest.strip_prefix("//")
    {
        let host = authority.split('/').next().unwrap_or("");
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return Err(Refused::RemoteFile);
        }
    }
    Ok(())
}

/// Opens a link with `spawn`, if [`check`] allows it. `spawn` is not called
/// for a refused link.
pub fn open_with(url: &str, spawn: impl FnOnce(&str) -> io::Result<()>) -> Result<(), Refused> {
    check(url)?;
    if let Err(error) = spawn(url) {
        eprintln!("could not open {url}: {error}");
    }
    Ok(())
}

/// Opens a link with the desktop's `xdg-open`, given the URL as its one
/// argument and no shell in between.
pub fn open(url: &str) -> Result<(), Refused> {
    open_with(url, |url| {
        let mut child = Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // Reaped off the UI thread, so it does not linger as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    })
}

/// A target as it is shown beside the menu: control characters made visible,
/// and cut at `limit` characters with an ellipsis, the end being what is cut
/// so the scheme and host stay in view.
pub fn display(url: &str, limit: usize) -> String {
    let mut shown: String = url
        .chars()
        .take(limit)
        .map(|ch| if ch.is_control() { '\u{fffd}' } else { ch })
        .collect();
    if url.chars().count() > limit {
        shown.push('\u{2026}');
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_safe_schemes_open() {
        for url in [
            "http://example.com",
            "HTTPS://example.com/a?b=c#d",
            "mailto:a@example.com",
            "file:///home/me/notes.txt",
            "file://localhost/etc/hosts",
        ] {
            assert_eq!(check(url), Ok(()), "{url}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for url in [
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "ssh://host",
            "vnc://host",
            "x-custom-handler:run",
            "tel:123",
        ] {
            assert!(matches!(check(url), Err(Refused::Scheme(_))), "{url}");
        }
        assert_eq!(check("example.com"), Err(Refused::Malformed));
        assert_eq!(check("-flag"), Err(Refused::Malformed));
        assert_eq!(check("1http://x"), Err(Refused::Malformed));
        assert_eq!(check("file://server/share"), Err(Refused::RemoteFile));
        assert_eq!(check("https://a.com/\nb"), Err(Refused::Unprintable));
        assert_eq!(check("https://a.com/ b"), Err(Refused::Unprintable));
    }

    #[test]
    fn a_refused_scheme_is_not_opened() {
        let spawned = Cell::new(false);
        let result = open_with("javascript:alert(1)", |_| {
            spawned.set(true);
            Ok(())
        });
        assert_eq!(result, Err(Refused::Scheme("javascript".into())));
        assert!(!spawned.get());
    }

    #[test]
    fn an_allowed_link_is_given_whole_as_one_argument() {
        let given = std::cell::RefCell::new(String::new());
        let url = "https://example.com/a b;rm -rf ~&x=$(id)".replace(' ', "%20");
        open_with(&url, |url| {
            *given.borrow_mut() = url.to_owned();
            Ok(())
        })
        .unwrap();
        assert_eq!(*given.borrow(), url);
    }

    #[test]
    fn what_is_shown_is_cut_at_the_end_and_has_no_control_characters() {
        assert_eq!(display("https://a.com/x", 100), "https://a.com/x");
        assert_eq!(display("https://a.com/xyz", 10), "https://a.\u{2026}");
        assert_eq!(display("a\u{1b}b", 10), "a\u{fffd}b");
    }
}
