//! An isolated rex server for integration tests.
//!
//! Each test starts its own, so tests never touch a developer's real sessions.

#![allow(dead_code)]

use std::path::PathBuf;
use std::process::Command;

pub struct TestServer {
    rex: PathBuf,
    dir: PathBuf,
    pub endpoint: String,
}

impl TestServer {
    /// `None` when there is no `rex` binary to run.
    pub fn start() -> Option<Self> {
        let rex = std::env::var_os("REX_BIN")
            .map(PathBuf::from)
            .or_else(|| which("rex"))?;

        let dir = std::env::temp_dir().join(format!(
            "chicxulub-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for part in ["run", "state", "config"] {
            std::fs::create_dir_all(dir.join(part)).expect("making the server's directories");
        }

        let socket = dir.join("rex.sock");
        let endpoint = format!("unix://{}", socket.display());
        let server = TestServer { rex, dir, endpoint };

        // `server start` returns once the server is accepting connections.
        let started = server
            .command()
            .args(["server", "start"])
            .output()
            .expect("starting the test server");
        assert!(
            started.status.success(),
            "starting the test server: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        Some(server)
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.rex);
        command
            .env("REX_RUNTIME_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            // A stray `rex` must not start a server somewhere else.
            .env("REX_AUTOSTART", "0")
            .args(["-S", &self.endpoint]);
        command
    }

    pub fn rex(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().expect("running rex");
        assert!(
            output.status.success(),
            "rex {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        // A personal server stops on its own about 10s after its last session
        // closes; stopping it keeps test runs short.
        let _ = self.command().args(["api", "call", "server.stop"]).output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
    })
}
