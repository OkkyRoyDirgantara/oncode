//! A private `sshd` for tests, on a random local port with the `internal-sftp` subsystem. Not available
//! on Windows or without `/usr/sbin/sshd`; [`TestSshd::start`] returns `None` then and the test is skipped.
//!
//! Clients reach it as the host alias [`TestSshd::HOST`] through a small `ssh` wrapper script
//! ([`TestSshd::ssh_program`]) that adds its own config file, so the user's `~/.ssh` is not touched.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::session::SshCommand;

const SSHD: &str = "/usr/sbin/sshd";

pub struct TestSshd {
    pub port: u16,
    /// A folder on the "server" (the local file system) to point `remotePath` at.
    pub remote_root: PathBuf,
    ssh_program: PathBuf,
    child: Child,
    _dir: tempfile::TempDir,
}

impl Drop for TestSshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_else(|_| "root".into())
}

impl TestSshd {
    /// The host alias that the wrapper's config file maps to the server.
    pub const HOST: &'static str = "oncode-test";

    pub fn start() -> Option<Self> {
        if cfg!(windows) || !Path::new(SSHD).exists() {
            return None;
        }
        let dir = tempfile::tempdir().ok()?;
        let base = dir.path().canonicalize().ok()?;
        let (server, client, remote_root) = (base.join("sshd"), base.join("ssh"), base.join("remote"));
        for folder in [&server, &client, &remote_root] {
            std::fs::create_dir_all(folder).ok()?;
        }
        let keygen = |args: &[&str]| Command::new("ssh-keygen").args(args).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        if !keygen(&["-q", "-t", "ed25519", "-N", "", "-f", &server.join("host_key").to_string_lossy()]) || !keygen(&["-q", "-t", "ed25519", "-N", "", "-f", &client.join("id_test").to_string_lossy()]) {
            return None;
        }
        std::fs::copy(client.join("id_test.pub"), server.join("authorized_keys")).ok()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
        let config = [
            format!("Port {port}"),
            "ListenAddress 127.0.0.1".into(),
            format!("HostKey {}", server.join("host_key").display()),
            format!("PidFile {}", server.join("sshd.pid").display()),
            format!("AuthorizedKeysFile {}", server.join("authorized_keys").display()),
            "PasswordAuthentication no".into(),
            "KbdInteractiveAuthentication no".into(),
            "UsePAM no".into(),
            "StrictModes no".into(),
            "Subsystem sftp internal-sftp".into(),
        ]
        .join("\n");
        std::fs::write(server.join("sshd_config"), config + "\n").ok()?;
        let child = Command::new(SSHD).args(["-D", "-e", "-f"]).arg(server.join("sshd_config")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        let ready = (0..50).any(|_| {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            false
        });
        let client_config = format!(
            "Host {}\n  HostName 127.0.0.1\n  Port {port}\n  User {}\n  IdentityFile {}\n  IdentitiesOnly yes\n  IdentityAgent none\n  StrictHostKeyChecking no\n  UserKnownHostsFile {}\n  LogLevel ERROR\n",
            Self::HOST,
            user(),
            client.join("id_test").display(),
            client.join("known_hosts").display()
        );
        std::fs::write(client.join("config"), client_config).ok()?;
        let ssh_program = client.join("ssh");
        std::fs::write(&ssh_program, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", client.join("config").display())).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ssh_program, std::fs::Permissions::from_mode(0o755)).ok()?;
        }
        let sshd = Self { port, remote_root, ssh_program, child, _dir: dir };
        ready.then_some(sshd)
    }

    /// The wrapper to start instead of `ssh` (e.g. as the `sftp.sshPath` setting).
    pub fn ssh_program(&self) -> &Path {
        &self.ssh_program
    }

    pub fn ssh_command(&self) -> SshCommand {
        SshCommand { program: self.ssh_program.clone(), envs: Vec::new() }
    }
}
