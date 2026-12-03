//! An SFTP connection over the system `ssh`.
//!
//! `ssh` is started with the options OpenSSH's own `sftp` uses and asked for the `sftp` subsystem; the
//! SFTP protocol then runs over its stdin and stdout (`russh-sftp`). So `~/.ssh/config` aliases, the
//! agent, ProxyJump, `known_hosts` and hardware keys behave exactly as for `git push`, and questions
//! (host key, passphrase, password) go through `SSH_ASKPASS`, which the caller points at OnCode.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::client::fs::Metadata;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;
use tokio::io::AsyncReadExt as _;
use tokio::process::{Child, Command};

use crate::config::Profile;
use crate::error::{Result, SftpError};
use crate::filter::Filter;
use crate::plan::FileStamp;

/// How to start `ssh`: the program and the environment that makes its questions reach the app.
#[derive(Debug, Clone, Default)]
pub struct SshCommand {
    pub program: PathBuf,
    pub envs: Vec<(String, String)>,
}

/// One entry of a folder on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub stamp: FileStamp,
}

/// Most of `ssh`'s stderr kept for error messages and the output panel.
const STDERR_LIMIT: usize = 16 * 1024;
/// Answering the host key or password dialogs can take a while.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(600);
/// Seconds an SFTP request may take once connected.
const REQUEST_TIMEOUT: u64 = 60;

/// The arguments for `ssh`, as OpenSSH's `sftp` passes them: no forwarding, no terminal, and no
/// `RemoteCommand` from the user's config (any of these would break the protocol).
pub fn ssh_args(profile: &Profile) -> Vec<String> {
    let mut args: Vec<String> = ["-oForwardX11=no", "-oPermitLocalCommand=no", "-oClearAllForwardings=yes", "-oRemoteCommand=none", "-oRequestTTY=no", "-oForwardAgent=no"].iter().map(|s| s.to_string()).collect();
    if let Some(port) = profile.port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(user) = &profile.username {
        args.extend(["-l".into(), user.clone()]);
    }
    if let Some(key) = &profile.identity_file {
        args.extend(["-i".into(), expand_home(key)]);
    }
    args.extend(["-s".into(), "--".into(), profile.host.clone(), "sftp".into()]);
    args
}

fn expand_home(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|home| Path::new(&home).join(rest).to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string()),
        None => path.to_string(),
    }
}

/// `root` and a relative path joined with `/`.
pub fn join_remote(root: &str, relative: &str) -> String {
    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        root.to_string()
    } else {
        format!("{}/{relative}", root.trim_end_matches('/'))
    }
}

fn stamp_of(metadata: &Metadata) -> FileStamp {
    FileStamp { size: metadata.size.unwrap_or(0), mtime: metadata.mtime.map_or(0, i64::from) }
}

fn is_missing(error: &ProtocolError) -> bool {
    matches!(error, ProtocolError::Status(status) if status.status_code == StatusCode::NoSuchFile)
}

pub struct Connection {
    sftp: SftpSession,
    child: Mutex<Child>,
    stderr: Arc<Mutex<String>>,
    /// The mapped folder on the server, as the server spells it.
    root: String,
}

impl Connection {
    /// Starts `ssh`, opens the SFTP session and resolves the profile's folder on the server.
    pub async fn connect(ssh: &SshCommand, profile: &Profile) -> Result<Self> {
        let mut command = Command::new(&ssh.program);
        command.args(ssh_args(profile)).envs(ssh.envs.iter().map(|(k, v)| (k.as_str(), v.as_str()))).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        {
            // No console window for ssh.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => SftpError::new("sshNotFound", format!("The ssh program was not found ({}). Install OpenSSH, or set sftp.sshPath in Settings.", ssh.program.display())),
            _ => SftpError::new("connection", format!("ssh could not be started: {error}")),
        })?;
        let stderr = Arc::new(Mutex::new(String::new()));
        if let Some(mut pipe) = child.stderr.take() {
            let sink = stderr.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(read) = pipe.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    let mut text = sink.lock().unwrap();
                    if text.len() < STDERR_LIMIT {
                        text.push_str(&String::from_utf8_lossy(&buffer[..read]));
                    }
                }
            });
        }
        let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else { return Err(SftpError::new("connection", "ssh has no pipes")) };
        let session = tokio::time::timeout(CONNECT_TIMEOUT, SftpSession::new(tokio::io::join(stdout, stdin))).await;
        let sftp = match session {
            Ok(Ok(sftp)) => sftp,
            Ok(Err(error)) => {
                // Give ssh a moment to print why it gave up.
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                return Err(Self::failure(&stderr, &profile.host, &error.to_string()));
            }
            Err(_) => return Err(SftpError::new("connection", format!("Connecting to {} took too long.", profile.host))),
        };
        sftp.set_timeout(REQUEST_TIMEOUT);
        let missing = || SftpError::new("remotePath", format!("The folder {} does not exist on {}.", profile.remote_path, profile.host));
        let root = sftp.canonicalize(profile.remote_path.as_str()).await.map_err(|error| if is_missing(&error) { missing() } else { SftpError::from_protocol(&profile.remote_path, error) })?;
        // Some servers resolve a path that does not exist; the folder itself must be there.
        match sftp.metadata(root.as_str()).await {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(SftpError::new("remotePath", format!("{} on {} is not a folder.", profile.remote_path, profile.host))),
            Err(error) if is_missing(&error) => return Err(missing()),
            Err(error) => return Err(SftpError::from_protocol(&profile.remote_path, error)),
        }
        Ok(Self { sftp, child: Mutex::new(child), stderr, root })
    }

    /// The reason a connection failed, from what ssh printed.
    fn failure(stderr: &Arc<Mutex<String>>, host: &str, fallback: &str) -> SftpError {
        let text = stderr.lock().unwrap().trim().to_string();
        let last = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or(fallback).trim().to_string();
        let code = if text.contains("Permission denied") { "auth" } else if text.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") || text.contains("Host key verification failed") { "hostKey" } else { "connection" };
        SftpError::new(code, format!("Could not connect to {host}: {last}")).with_detail(text)
    }

    /// What ssh printed so far (for the output panel).
    pub fn ssh_output(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    /// `false` once ssh has exited (network change, server restart): the next operation reconnects.
    pub fn is_alive(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    /// The process id of `ssh` (for diagnostics and tests).
    pub fn ssh_pid(&self) -> Option<u32> {
        self.child.lock().unwrap().id()
    }

    /// The size and time of a file on the server, or `None` when there is none.
    pub async fn stat(&self, remote: &str) -> Result<Option<FileStamp>> {
        match self.sftp.metadata(remote).await {
            Ok(metadata) => Ok(Some(stamp_of(&metadata))),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(SftpError::from_protocol(remote, error)),
        }
    }

    /// Creates `dir` and its missing parents on the server.
    async fn create_dirs(&self, dir: &str) -> Result<()> {
        if dir.is_empty() || dir == "/" || self.sftp.try_exists(dir).await.unwrap_or(false) {
            return Ok(());
        }
        if let Some((parent, _)) = dir.trim_end_matches('/').rsplit_once('/') {
            Box::pin(self.create_dirs(parent)).await?;
        }
        match self.sftp.create_dir(dir).await {
            Ok(()) => Ok(()),
            // Created meanwhile (another transfer of the same folder).
            Err(_) if self.sftp.try_exists(dir).await.unwrap_or(false) => Ok(()),
            Err(error) => Err(SftpError::from_protocol(dir, error)),
        }
    }

    /// Uploads `local` to `remote`: written to `<remote>.oncode-tmp`, then moved over the file, so a reader
    /// on the server never sees half a file. An existing file keeps its permissions.
    pub async fn upload(&self, local: &Path, remote: &str) -> Result<FileStamp> {
        let data = tokio::fs::read(local).await.map_err(|e| SftpError::new("io", format!("{} could not be read: {e}", local.display())))?;
        if let Some((parent, _)) = remote.rsplit_once('/') {
            self.create_dirs(parent).await?;
        }
        let temporary = format!("{remote}.oncode-tmp");
        let existing = self.sftp.metadata(remote).await.ok();
        self.sftp.write(temporary.as_str(), &data).await.map_err(|e| SftpError::from_protocol(remote, e))?;
        if let Some(permissions) = existing.as_ref().and_then(|m| m.permissions) {
            let mut attributes = Metadata::empty();
            attributes.permissions = Some(permissions & 0o7777);
            let _ = self.sftp.set_metadata(temporary.as_str(), attributes).await;
        }
        let renamed = match self.sftp.posix_rename(temporary.as_str(), remote).await {
            Ok(true) => Ok(()),
            // No atomic rename on this server: replace the file in two steps.
            Ok(false) => {
                if existing.is_some() {
                    let _ = self.sftp.remove_file(remote).await;
                }
                self.sftp.rename(temporary.as_str(), remote).await.map_err(|e| SftpError::from_protocol(remote, e))
            }
            Err(error) => Err(SftpError::from_protocol(remote, error)),
        };
        if renamed.is_err() {
            let _ = self.sftp.remove_file(temporary.as_str()).await;
        }
        renamed?;
        Ok(self.stat(remote).await?.unwrap_or(FileStamp { size: data.len() as u64, mtime: 0 }))
    }

    /// The content of a file on the server.
    pub async fn read(&self, remote: &str) -> Result<Vec<u8>> {
        self.sftp.read(remote).await.map_err(|e| if is_missing(&e) { SftpError::new("notFound", format!("{remote} does not exist on the server.")) } else { SftpError::from_protocol(remote, e) })
    }

    /// Downloads `remote` to `local` (written to a temporary file next to it first). Returns the file's
    /// stamp on the server.
    pub async fn download(&self, remote: &str, local: &Path) -> Result<FileStamp> {
        let stamp = self.stat(remote).await?.ok_or_else(|| SftpError::new("notFound", format!("{remote} does not exist on the server.")))?;
        let data = self.read(remote).await?;
        if let Some(parent) = local.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| SftpError::new("io", format!("{} could not be created: {e}", parent.display())))?;
        }
        let temporary = local.with_extension(format!("{}oncode-tmp", local.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()));
        tokio::fs::write(&temporary, &data).await.map_err(|e| SftpError::new("io", format!("{} could not be written: {e}", local.display())))?;
        tokio::fs::rename(&temporary, local).await.map_err(|e| SftpError::new("io", format!("{} could not be written: {e}", local.display())))?;
        Ok(stamp)
    }

    /// The entries of a folder on the server, folders first, then by name.
    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let entries = self.sftp.read_dir(dir).await.map_err(|e| SftpError::from_protocol(dir, e))?;
        let mut out: Vec<RemoteEntry> = entries
            .filter(|entry| entry.file_name() != "." && entry.file_name() != "..")
            .map(|entry| {
                let metadata = entry.metadata();
                RemoteEntry { name: entry.file_name(), is_dir: metadata.is_dir(), is_symlink: metadata.is_symlink(), stamp: stamp_of(&metadata) }
            })
            .collect();
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(out)
    }

    /// The files under `relative` (inside the mapped folder) that the filter keeps, by path relative to the
    /// mapped folder. Symbolic links are left out.
    pub async fn walk(&self, relative: &str, filter: &Filter) -> Result<BTreeMap<String, FileStamp>> {
        let mut files = BTreeMap::new();
        let mut pending = vec![relative.trim_matches('/').to_string()];
        while let Some(dir) = pending.pop() {
            for entry in self.list(&join_remote(&self.root, &dir)).await? {
                let path = if dir.is_empty() { entry.name.clone() } else { format!("{dir}/{}", entry.name) };
                if entry.is_symlink || filter.is_ignored(&path, entry.is_dir) {
                    continue;
                }
                if entry.is_dir {
                    pending.push(path);
                } else {
                    files.insert(path, entry.stamp);
                }
            }
        }
        Ok(files)
    }

    /// Removes a file, or a folder and everything in it.
    pub async fn remove(&self, remote: &str) -> Result<()> {
        let metadata = self.sftp.symlink_metadata(remote).await.map_err(|e| SftpError::from_protocol(remote, e))?;
        if metadata.is_dir() {
            for entry in self.list(remote).await? {
                Box::pin(self.remove(&join_remote(remote, &entry.name))).await?;
            }
            self.sftp.remove_dir(remote).await.map_err(|e| SftpError::from_protocol(remote, e))
        } else {
            self.sftp.remove_file(remote).await.map_err(|e| SftpError::from_protocol(remote, e))
        }
    }

    /// Ends the session and ssh.
    pub async fn close(self) {
        let _ = self.sftp.close().await;
        let mut child = self.child.into_inner().unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let _ = child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(json: &str) -> Profile {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn ssh_is_asked_for_the_sftp_subsystem_without_forwarding() {
        let args = ssh_args(&profile(r#"{"host":"example.com","port":2222,"username":"deploy","identityFile":"/k/id","remotePath":"/srv"}"#));
        assert_eq!(&args[..6], ["-oForwardX11=no", "-oPermitLocalCommand=no", "-oClearAllForwardings=yes", "-oRemoteCommand=none", "-oRequestTTY=no", "-oForwardAgent=no"]);
        assert_eq!(&args[6..], ["-p", "2222", "-l", "deploy", "-i", "/k/id", "-s", "--", "example.com", "sftp"]);
        let alias = ssh_args(&profile(r#"{"host":"prod","remotePath":"/srv"}"#));
        assert_eq!(&alias[6..], ["-s", "--", "prod", "sftp"], "everything else comes from ~/.ssh/config");
    }

    #[test]
    fn remote_paths_are_joined_with_slashes() {
        assert_eq!(join_remote("/srv/app", "a/b.php"), "/srv/app/a/b.php");
        assert_eq!(join_remote("/srv/app/", "/a"), "/srv/app/a");
        assert_eq!(join_remote("/srv/app", ""), "/srv/app");
    }
}
