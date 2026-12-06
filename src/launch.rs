//! Finding a rex server, and starting one if there isn't any.
//!
//! A desktop client should open to a terminal, not an error, so starting it
//! with nothing running at all works: this finds the local server, starts it
//! if it isn't listening, and the backend creates a session if the server has
//! none.
//!
//! Starting a server is left to the `rex` CLI rather than reimplemented. It
//! knows where a personal server's socket belongs, it is idempotent, and it
//! returns only once the server is accepting connections.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable the `rex` CLI uses to name a server.
const SERVER_ENV: &str = "REX_SERVER";
/// Setting this to `0` stops a stray command starting a server, as it does for
/// the `rex` CLI.
const AUTOSTART_ENV: &str = "REX_AUTOSTART";
/// An override for the `rex` binary, mostly for tests.
const BIN_ENV: &str = "REX_BIN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub endpoint: String,
    /// True when this call started the server.
    pub started: bool,
}

/// The endpoint to connect to, starting a server first if need be.
///
/// `requested` is the `-S` argument; `$REX_SERVER` is used when it is absent.
pub fn ensure_server(requested: Option<String>, autostart: bool) -> Result<Launch> {
    let requested = requested
        .or_else(|| std::env::var(SERVER_ENV).ok())
        .filter(|endpoint| !endpoint.trim().is_empty());

    // A server that is already listening needs nothing else, and checking is
    // cheaper than asking the CLI.
    if let Some(endpoint) = &requested
        && is_listening(endpoint)
    {
        return Ok(Launch { endpoint: endpoint.clone(), started: false });
    }

    if !autostart || std::env::var(AUTOSTART_ENV).as_deref() == Ok("0") {
        match requested {
            Some(endpoint) => bail!(
                "no server is listening at {endpoint}, and starting one is turned off.\n\
                 Start it with `rex -S {endpoint} server start`."
            ),
            None => bail!(
                "no server given and starting one is turned off: \
                 pass -S unix:///path/to/rex.sock, or set ${SERVER_ENV}."
            ),
        };
    }

    // Only a local socket can be started here. Anything else is someone else's
    // machine, so hand it back and let the transport report what happens.
    if let Some(endpoint) = &requested
        && !is_local(endpoint)
    {
        return Ok(Launch { endpoint: endpoint.clone(), started: false });
    }

    let endpoint = start_server(requested.as_deref())?;
    Ok(Launch { endpoint, started: true })
}

/// Runs `rex server start`, which is idempotent and returns once the server is
/// accepting connections.
fn start_server(endpoint: Option<&str>) -> Result<String> {
    let rex = find_rex().ok_or_else(|| {
        anyhow::anyhow!(
            "no rex server is running and the `rex` command isn't on PATH, so one \
             can't be started.\nInstall Rex, run this from `nix develop`, or set ${BIN_ENV}."
        )
    })?;

    let mut command = Command::new(&rex);
    if let Some(endpoint) = endpoint {
        command.args(["-S", endpoint]);
    }
    command.args(["server", "start", "--json"]);

    let output = command
        .output()
        .with_context(|| format!("running {}", rex.display()))?;
    if !output.status.success() {
        bail!(
            "`rex server start` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    parse_endpoint(&output.stdout)
}

/// Reads the `endpoint` out of `rex server start --json`.
fn parse_endpoint(stdout: &[u8]) -> Result<String> {
    let reply: Value = serde_json::from_slice(stdout)
        .context("reading the reply from `rex server start --json`")?;
    reply
        .get("endpoint")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("`rex server start` reported no endpoint"))
}

/// Whether something is accepting connections on a local endpoint.
///
/// A non-local endpoint can't be checked this cheaply, so it counts as
/// listening and the transport reports the truth.
fn is_listening(endpoint: &str) -> bool {
    match socket_path(endpoint) {
        Some(path) => std::os::unix::net::UnixStream::connect(path).is_ok(),
        None => true,
    }
}

/// Whether this endpoint names a socket on this machine.
fn is_local(endpoint: &str) -> bool {
    socket_path(endpoint).is_some()
}

/// The socket path of a `unix://` endpoint, or of a bare path.
fn socket_path(endpoint: &str) -> Option<PathBuf> {
    let endpoint = endpoint.trim();
    if let Some(path) = endpoint.strip_prefix("unix://") {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    // A bare absolute path is a socket too; anything with a scheme or a port
    // is somewhere else.
    if endpoint.starts_with('/') {
        return Some(PathBuf::from(endpoint));
    }
    None
}

fn find_rex() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(BIN_ENV) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("rex"))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unix_endpoint_gives_its_socket_path() {
        assert_eq!(
            socket_path("unix:///run/user/1000/rex.sock"),
            Some(PathBuf::from("/run/user/1000/rex.sock"))
        );
        assert_eq!(
            socket_path("  unix:///tmp/rex.sock  "),
            Some(PathBuf::from("/tmp/rex.sock"))
        );
    }

    #[test]
    fn a_bare_absolute_path_is_a_socket_too() {
        assert_eq!(socket_path("/tmp/rex.sock"), Some(PathBuf::from("/tmp/rex.sock")));
    }

    #[test]
    fn a_remote_endpoint_has_no_socket_path() {
        // These are other machines, so there is nothing local to start.
        assert_eq!(socket_path("studio.tail1234.ts.net"), None);
        assert_eq!(socket_path("example.com:4000"), None);
        assert_eq!(socket_path("unix://"), None);
        assert!(!is_local("studio.tail1234.ts.net"));
        assert!(is_local("unix:///tmp/rex.sock"));
    }

    #[test]
    fn an_endpoint_we_cannot_check_counts_as_listening() {
        // Only a local socket can be probed; anything else is the transport's
        // problem to report.
        assert!(is_listening("studio.tail1234.ts.net"));
    }

    #[test]
    fn nothing_is_listening_on_a_socket_that_does_not_exist() {
        assert!(!is_listening("unix:///definitely/not/a/socket.sock"));
    }

    #[test]
    fn the_endpoint_comes_out_of_the_start_reply() {
        let stdout = br#"{"endpoint":"unix:///run/user/1000/rex/x.sock","pid":42}"#;
        assert_eq!(
            parse_endpoint(stdout).unwrap(),
            "unix:///run/user/1000/rex/x.sock"
        );
    }

    #[test]
    fn a_reply_without_an_endpoint_is_an_error() {
        assert!(parse_endpoint(br#"{"pid":42}"#).is_err());
        assert!(parse_endpoint(b"not json").is_err());
    }

    #[test]
    fn autostart_can_be_turned_off() {
        let error = ensure_server(Some("unix:///definitely/not/a/socket.sock".into()), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("rex -S"), "should say how to start it: {error}");
    }
}
