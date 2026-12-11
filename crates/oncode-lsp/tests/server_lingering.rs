//! End-to-end tests with fake servers whose processes live on after they are asked to stop: one
//! ignores the end of its stdin, one leaves a grandchild that keeps the pipes open. Unix only.
//!
//! They are kept out of `server.rs` because such a process can hold the pipes of other tests in
//! the same test process. On macOS a pipe is created first and only then marked close-on-exec
//! (there is no `pipe2`), so a process that another test thread starts in between inherits it.
//! A `sleep` that inherited a `server.rs` test's stdin that way kept that server from seeing the
//! end of its input: it was killed after the grace period instead of exiting with code 0 (seen on
//! CI in December 2026). Each test file runs in its own process.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oncode_lsp::{LspManager, ServerExitInfo, ServerSpec};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::time::timeout;

const TIMEOUT: Duration = Duration::from_secs(10);

struct Running {
    id: u32,
    exit: UnboundedReceiver<ServerExitInfo>,
}

impl Running {
    async fn exit(&mut self) -> ServerExitInfo {
        timeout(TIMEOUT, self.exit.recv()).await.expect("on_exit was not called").expect("exit channel closed")
    }
}

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    path
}

/// The script is run via `sh <script>` so it does not need the execute bit (and does not hit ETXTBSY).
fn sh_spec(script: &Path) -> ServerSpec {
    ServerSpec { command: "sh".into(), args: vec![script.to_string_lossy().into_owned()], env: vec![] }
}

async fn start(manager: &LspManager, spec: &ServerSpec, cwd: &Path) -> Running {
    let (exit_tx, exit) = unbounded_channel();
    let id = manager
        .start(
            spec,
            cwd,
            |_message| {},
            move |info| {
                let _ = exit_tx.send(info);
            },
        )
        .await
        .expect("start server");
    Running { id, exit }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_kills_a_server_that_ignores_stdin_eof() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_script(dir.path(), "stubborn.sh", "echo ready >&2\nexec sleep 30\n");
    let manager = LspManager::new();
    let mut server = start(&manager, &sh_spec(&script), dir.path()).await;

    let started = Instant::now();
    manager.stop(server.id).await;
    assert!(started.elapsed() < Duration::from_secs(5), "stop() took too long: {:?}", started.elapsed());
    let info = server.exit().await;
    assert_eq!(info.code, None, "the process should have been killed by a signal");
    assert!(manager.ids().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_is_reported_even_if_a_grandchild_keeps_the_pipes_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_script(dir.path(), "grandchild.sh", "sleep 4 &\necho 'parent exited' >&2\nexit 9\n");
    let manager = LspManager::new();
    let mut server = start(&manager, &sh_spec(&script), dir.path()).await;

    let started = Instant::now();
    let info = server.exit().await;
    assert!(started.elapsed() < Duration::from_millis(3500), "on_exit waited for the grandchild process");
    assert_eq!(info.code, Some(9));
    assert!(info.stderr_tail.contains("parent exited"));
}
