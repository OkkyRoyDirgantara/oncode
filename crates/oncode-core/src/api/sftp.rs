//! SFTP: a trusted folder mapped to a folder on a server through `.oncode/sftp.json`.
//!
//! One connection per folder and profile is kept open while it is used and closed after
//! [`IDLE_CLOSE`] without use; a connection whose `ssh` ended is replaced on the next request. Questions
//! from `ssh` (host key, passphrase, password) reach the window of the folder through the same helper as
//! Git's. Every operation is reported as [`CoreEvent::SftpOutput`] for the SFTP Output panel.
//!
//! Before an upload, the remote file is compared with what the last transfer left there (a cache per
//! folder and profile in the data folder): a file that someone else changed on the server meanwhile is
//! reported instead of overwritten, unless the caller says to overwrite.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oncode_git::OpContext;
use oncode_sftp::{join_remote, plan, Action, Connection, Direction, FileStamp, Filter, PlanItem, Profile, RemoteEntry, SftpConfig, SftpError, SshCommand, SyncPlan, CONFIG_PATH};
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::events::CoreEvent;
use oncode_forge::TokenStore as _;
use crate::state::Shared;

/// A connection is closed after this long without use.
pub const IDLE_CLOSE: Duration = Duration::from_secs(10 * 60);
/// Files transferred at the same time in a folder transfer or a sync.
const PARALLEL_TRANSFERS: usize = 4;

/// One line of the SFTP Output panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpLogEntry {
    /// Seconds since the Unix epoch.
    pub time: u64,
    pub profile: String,
    /// `connect`, `upload`, `download`, `delete`, `list`, `sync`.
    pub action: String,
    pub path: String,
    pub ok: bool,
    pub message: String,
}

/// How far a transfer of several files is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpProgress {
    pub action: String,
    pub done: usize,
    pub total: usize,
    pub current: String,
}

/// The result of uploading one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadOutcome {
    Uploaded(FileStamp),
    /// The file on the server is not what the last transfer left there; nothing was sent.
    RemoteChanged { known: FileStamp, now: FileStamp },
    /// Ignored by `sftp.json` or `.gitignore`, or outside the mapped folder.
    Skipped,
}

/// The result of a transfer of several files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TransferSummary {
    pub done: usize,
    pub skipped: usize,
    /// Files that changed on the server since the last transfer and were left alone (relative paths).
    pub remote_changed: Vec<String>,
    /// (relative path, why).
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
}

struct Slot {
    connection: Option<Arc<Connection>>,
    last_used: Instant,
}

/// The open connections and the per-profile caches.
#[derive(Default)]
pub struct SftpState {
    slots: Mutex<HashMap<(String, String), Arc<tokio::sync::Mutex<Slot>>>>,
}

impl SftpState {
    fn slot(&self, root: &str, profile: &str) -> Arc<tokio::sync::Mutex<Slot>> {
        self.slots.lock().unwrap().entry((root.to_string(), profile.to_string())).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(Slot { connection: None, last_used: Instant::now() }))).clone()
    }
}

fn now_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn app_error(error: SftpError) -> AppError {
    let mut app = AppError::new(error.code, error.message);
    app.detail = error.detail;
    app
}

fn log(core: &Shared, root: &str, profile: &str, action: &str, path: &str, result: Result<String, String>) {
    let (ok, message) = match result {
        Ok(message) => (true, message),
        Err(message) => (false, message),
    };
    core.emit(CoreEvent::SftpOutput { root: root.to_string(), entry: SftpLogEntry { time: now_seconds(), profile: profile.to_string(), action: action.to_string(), path: path.to_string(), ok, message } });
}

fn progress(core: &Shared, root: &str, value: Option<SftpProgress>) {
    core.emit(CoreEvent::SftpProgress { root: root.to_string(), progress: value });
}

fn require_trusted(core: &Shared, root: &str) -> AppResult<()> {
    if core.store.is_trusted(Path::new(root)) {
        Ok(())
    } else {
        Err(AppError::new("restricted", "SFTP is available in trusted folders only."))
    }
}

/// The folder's `.oncode/sftp.json`, or `None` when it has none.
pub fn sftp_config(core: &Shared, root: &str) -> AppResult<Option<SftpConfig>> {
    require_trusted(core, root)?;
    let path = Path::new(root).join(CONFIG_PATH);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::new("io", format!("{CONFIG_PATH} could not be read: {error}"))),
    };
    SftpConfig::parse(&text).map(Some).map_err(|message| AppError::new("sftpConfig", message))
}

/// "SFTP: Configure": writes a template `.oncode/sftp.json` if there is none. Returns its path.
pub fn sftp_configure(core: &Shared, root: &str) -> AppResult<String> {
    require_trusted(core, root)?;
    let path = Path::new(root).join(CONFIG_PATH);
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::new("io", e.to_string()))?;
        }
        std::fs::write(&path, oncode_sftp::config::TEMPLATE).map_err(|e| AppError::new("io", e.to_string()))?;
    }
    Ok(path.to_string_lossy().into_owned())
}

fn profile_of(core: &Shared, root: &str, name: Option<&str>) -> AppResult<(String, Profile, SftpConfig)> {
    let config = sftp_config(core, root)?.ok_or_else(|| AppError::new("sftpConfig", format!("This folder has no {CONFIG_PATH}. Run \"SFTP: Configure\" first.")))?;
    let (name, profile) = config.profile(name).ok_or_else(|| AppError::new("sftpConfig", format!("{CONFIG_PATH} has no profiles.")))?;
    Ok((name.to_string(), profile.clone(), config.clone()))
}

/// The local folder a profile maps.
fn local_base(root: &str, profile: &Profile) -> PathBuf {
    let prefix = profile.local_prefix();
    if prefix.is_empty() {
        PathBuf::from(root)
    } else {
        Path::new(root).join(prefix)
    }
}

/// `path` (absolute) relative to the mapped folder, with forward slashes; `None` outside it.
pub fn relative_in_mapping(root: &str, profile: &Profile, path: &str) -> Option<String> {
    let base = local_base(root, profile);
    let relative = Path::new(path).strip_prefix(&base).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/")).filter(|r| !r.is_empty() || Path::new(path) == base)
}

fn filter_of(root: &str, profile: &Profile, config: &SftpConfig) -> Filter {
    Filter::new(&local_base(root, profile), &config.ignore, config.use_gitignore)
}

/// The keychain entry of a profile's remembered password: `sftp:user@host[:port]`.
pub fn password_key(profile: &Profile) -> String {
    let user = profile.username.as_deref().map(|u| format!("{u}@")).unwrap_or_default();
    let port = profile.port.filter(|p| *p != 22).map(|p| format!(":{p}")).unwrap_or_default();
    format!("sftp:{user}{}{port}", profile.host)
}

/// "Remember password": stores what the user typed for this profile's last successful connection.
pub async fn sftp_remember_password(core: &Shared, key: String) -> AppResult<()> {
    let Some(password) = core.sftp_secrets.lock().unwrap().typed.remove(&key) else { return Ok(()) };
    let store = core.tokens.clone();
    let tokens = oncode_forge::TokenSet { access_token: password, refresh_token: None, expires_at: None };
    core.runtime().spawn_blocking(move || store.save(&key, &tokens)).await.map_err(|e| AppError::new("keychain", e.to_string()))?.map_err(Into::into)
}

/// "SFTP: Forget Saved Password".
pub async fn sftp_forget_password(core: &Shared, root: String, profile: Option<String>) -> AppResult<()> {
    let (_, profile, _) = profile_of(core, &root, profile.as_deref())?;
    let (store, key) = (core.tokens.clone(), password_key(&profile));
    core.runtime().spawn_blocking(move || store.delete(&key)).await.map_err(|e| AppError::new("keychain", e.to_string()))?.map_err(Into::into)
}

/// How `ssh` is started: `sftp.sshPath` or `ssh` on PATH, with the app's askpass helper.
async fn ssh_command(core: &Shared, root: &str, keychain: &str) -> AppResult<(SshCommand, Option<String>)> {
    let program = core.user_settings().sftp.ssh_path.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "ssh".to_string());
    let mut envs = Vec::new();
    let mut token = None;
    if let Ok(git) = core.git().await {
        if let Some(helper) = git.helper() {
            let registered = helper.register(OpContext { repo: Some(PathBuf::from(root)), keychain: Some(keychain.to_string()), ..OpContext::default() });
            envs.push(("SSH_ASKPASS".to_string(), helper.helper_path().to_string_lossy().into_owned()));
            envs.push(("SSH_ASKPASS_REQUIRE".to_string(), "force".to_string()));
            envs.push(("ONCODE_IPC_ENDPOINT".to_string(), helper.endpoint().to_string()));
            envs.push(("ONCODE_IPC_TOKEN".to_string(), registered.clone()));
            token = Some(registered);
        }
    }
    Ok((SshCommand { program: PathBuf::from(program), envs }, token))
}

/// The open connection of a folder and profile, connecting (again) when there is none or its ssh ended.
async fn connection(core: &Shared, root: &str, name: &str, profile: &Profile) -> AppResult<Arc<Connection>> {
    let slot = core.sftp.slot(root, name);
    let mut guard = slot.lock().await;
    guard.last_used = Instant::now();
    if let Some(connection) = guard.connection.as_ref().filter(|c| c.is_alive()) {
        return Ok(connection.clone());
    }
    let key = password_key(profile);
    {
        // A new attempt: the remembered password may be offered once, and nothing typed is kept yet.
        let mut secrets = core.sftp_secrets.lock().unwrap();
        secrets.tried.remove(&key);
        secrets.typed.remove(&key);
    }
    let (ssh, token) = ssh_command(core, root, &key).await?;
    let result = Connection::connect(&ssh, profile).await;
    let typed = {
        let mut secrets = core.sftp_secrets.lock().unwrap();
        secrets.tried.remove(&key);
        if result.is_err() {
            secrets.typed.remove(&key);
        }
        secrets.typed.contains_key(&key)
    };
    if let (Some(token), Ok(git)) = (token, core.git().await) {
        if let Some(helper) = git.helper() {
            helper.unregister(&token);
        }
    }
    match result {
        Ok(connection) => {
            let connection = Arc::new(connection);
            log(core, root, name, "connect", &profile.destination(), Ok("connected".into()));
            if typed {
                // The user typed a password that worked: offer to remember it.
                core.emit(CoreEvent::SftpPasswordTyped { root: root.to_string(), key, destination: profile.destination() });
            }
            guard.connection = Some(connection.clone());
            close_when_idle(core.clone(), slot.clone());
            Ok(connection)
        }
        Err(error) => {
            log(core, root, name, "connect", &profile.destination(), Err(error.detail.clone().unwrap_or_else(|| error.message.clone())));
            Err(app_error(error))
        }
    }
}

/// Closes a connection once it was not used for [`IDLE_CLOSE`].
fn close_when_idle(core: Shared, slot: Arc<tokio::sync::Mutex<Slot>>) {
    let weak = Arc::downgrade(&core);
    drop(core);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if weak.upgrade().is_none() {
                return;
            }
            let mut guard = slot.lock().await;
            if guard.connection.is_none() {
                return;
            }
            if guard.last_used.elapsed() >= IDLE_CLOSE {
                guard.connection = None;
                return;
            }
        }
    });
}

/// Closes the connections of a folder (it was closed).
pub async fn sftp_close(core: &Shared, root: &str) {
    let slots: Vec<_> = core.sftp.slots.lock().unwrap().iter().filter(|((r, _), _)| r == root).map(|(_, slot)| slot.clone()).collect();
    for slot in slots {
        slot.lock().await.connection = None;
    }
}

/// "SFTP: Test Connection": connects anew and returns the folder on the server.
pub async fn sftp_test_connection(core: &Shared, root: String, profile: Option<String>) -> AppResult<String> {
    let (name, profile, _) = profile_of(core, &root, profile.as_deref())?;
    core.sftp.slot(&root, &name).lock().await.connection = None;
    let connection = connection(core, &root, &name, &profile).await?;
    Ok(connection.root().to_string())
}

/// Whether files of `root` may go to the profile's destination (asked once per destination).
pub fn sftp_destination(core: &Shared, root: &str, profile: Option<&str>) -> AppResult<(String, bool)> {
    let (_, profile, _) = profile_of(core, root, profile)?;
    let destination = profile.destination();
    let allowed = core.store.sftp_destination_allowed(root, &destination);
    Ok((destination, allowed))
}

pub fn sftp_allow_destination(core: &Shared, root: &str, destination: &str) {
    core.store.allow_sftp_destination(root, destination);
}

/// The profile last chosen in folder `root` (SFTP: Set Profile), remembered across sessions.
pub fn sftp_chosen_profile(core: &Shared, root: &str) -> Option<String> {
    core.store.sftp_profile(root)
}

pub fn sftp_choose_profile(core: &Shared, root: &str, profile: &str) {
    core.store.set_sftp_profile(root, profile);
}

fn ensure_allowed(core: &Shared, root: &str, profile: &Profile) -> AppResult<()> {
    if core.store.sftp_destination_allowed(root, &profile.destination()) {
        Ok(())
    } else {
        Err(AppError::new("destinationNotAllowed", format!("Uploading this folder to {} was not allowed yet.", profile.destination())))
    }
}

// ----- What the last transfer left on the server -----

fn cache_file(core: &Shared, root: &str, profile: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{root}\n{profile}").as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    core.data_dir().join("sftp").join(format!("{hash:016x}.json"))
}

fn read_cache(core: &Shared, root: &str, profile: &str) -> BTreeMap<String, (u64, i64)> {
    std::fs::read_to_string(cache_file(core, root, profile)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn update_cache(core: &Shared, root: &str, profile: &str, change: impl FnOnce(&mut BTreeMap<String, (u64, i64)>)) {
    let path = cache_file(core, root, profile);
    let mut cache = read_cache(core, root, profile);
    change(&mut cache);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&cache) {
        let temporary = path.with_extension("json.tmp");
        if std::fs::write(&temporary, text).is_ok() {
            let _ = std::fs::rename(temporary, path);
        }
    }
}

fn remember(core: &Shared, root: &str, profile: &str, relative: &str, stamp: FileStamp) {
    update_cache(core, root, profile, |cache| {
        cache.insert(relative.to_string(), (stamp.size, stamp.mtime));
    });
}

// ----- Transfers -----

/// Uploads one file (absolute `path`). Without `overwrite`, a file that changed on the server since the
/// last transfer is not overwritten ([`UploadOutcome::RemoteChanged`]).
pub async fn sftp_upload_file(core: &Shared, root: String, profile: Option<String>, path: String, overwrite: bool) -> AppResult<UploadOutcome> {
    let (name, profile, config) = profile_of(core, &root, profile.as_deref())?;
    ensure_allowed(core, &root, &profile)?;
    let Some(relative) = relative_in_mapping(&root, &profile, &path).filter(|r| !r.is_empty()) else { return Ok(UploadOutcome::Skipped) };
    if filter_of(&root, &profile, &config).is_ignored(&relative, false) {
        return Ok(UploadOutcome::Skipped);
    }
    let connection = connection(core, &root, &name, &profile).await?;
    upload_one(core, &root, &name, &connection, &path, &relative, overwrite).await
}

async fn upload_one(core: &Shared, root: &str, name: &str, connection: &Connection, path: &str, relative: &str, overwrite: bool) -> AppResult<UploadOutcome> {
    let remote = join_remote(connection.root(), relative);
    if !overwrite {
        let known = read_cache(core, root, name).get(relative).map(|(size, mtime)| FileStamp { size: *size, mtime: *mtime });
        if let Some(known) = known {
            if let Some(now) = connection.stat(&remote).await.map_err(app_error)? {
                if now != known {
                    log(core, root, name, "upload", relative, Err("changed on the server since the last transfer; not overwritten".into()));
                    return Ok(UploadOutcome::RemoteChanged { known, now });
                }
            }
        }
    }
    match connection.upload(Path::new(path), &remote).await {
        Ok(stamp) => {
            remember(core, root, name, relative, stamp);
            log(core, root, name, "upload", relative, Ok(format!("{} bytes", stamp.size)));
            Ok(UploadOutcome::Uploaded(stamp))
        }
        Err(error) => {
            log(core, root, name, "upload", relative, Err(error.message.clone()));
            Err(app_error(error))
        }
    }
}

/// The files to transfer for `paths` (absolute files or folders), relative to the mapped folder, and how
/// many were left out by the filter.
fn expand_local(root: &str, profile: &Profile, filter: &Filter, paths: &[String]) -> (Vec<(String, String)>, usize) {
    let base = local_base(root, profile);
    let mut files = Vec::new();
    let mut skipped = 0;
    for path in paths {
        let Some(relative) = relative_in_mapping(root, profile, path) else {
            skipped += 1;
            continue;
        };
        if Path::new(path).is_dir() {
            for (relative, _) in filter.walk_local(Path::new(path)) {
                files.push((base.join(&relative).to_string_lossy().into_owned(), relative));
            }
        } else if relative.is_empty() || filter.is_ignored(&relative, false) {
            skipped += 1;
        } else {
            files.push((path.clone(), relative));
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    files.dedup_by(|a, b| a.1 == b.1);
    (files, skipped)
}

/// Uploads files and folders (absolute paths). Files that changed on the server since the last transfer
/// are left alone and listed, unless `overwrite`. `cancel` is checked between files.
pub async fn sftp_upload_paths(core: &Shared, root: String, profile: Option<String>, paths: Vec<String>, overwrite: bool, operation: Option<String>) -> AppResult<TransferSummary> {
    let (name, profile, config) = profile_of(core, &root, profile.as_deref())?;
    ensure_allowed(core, &root, &profile)?;
    let filter = filter_of(&root, &profile, &config);
    let (files, skipped) = expand_local(&root, &profile, &filter, &paths);
    let connection = connection(core, &root, &name, &profile).await?;
    let jobs: Vec<Job> = files.into_iter().map(|(path, relative)| Job::Upload { path, relative, overwrite }).collect();
    let mut summary = run_jobs(core, &root, &name, connection, jobs, "Uploading", operation).await;
    summary.skipped += skipped;
    Ok(summary)
}

/// Downloads files and folders (absolute local paths inside the mapped folder) from the server.
pub async fn sftp_download_paths(core: &Shared, root: String, profile: Option<String>, paths: Vec<String>, operation: Option<String>) -> AppResult<TransferSummary> {
    let (name, profile, config) = profile_of(core, &root, profile.as_deref())?;
    let filter = filter_of(&root, &profile, &config);
    let connection = connection(core, &root, &name, &profile).await?;
    let base = local_base(&root, &profile);
    let mut jobs = Vec::new();
    let mut skipped = 0;
    for path in &paths {
        let Some(relative) = relative_in_mapping(&root, &profile, path) else {
            skipped += 1;
            continue;
        };
        let remote = join_remote(connection.root(), &relative);
        let is_dir = match connection.stat(&remote).await.map_err(app_error)? {
            Some(_) => connection.list(&remote).await.is_ok(),
            None => {
                skipped += 1;
                continue;
            }
        };
        if is_dir {
            for (file, _) in connection.walk(&relative, &filter).await.map_err(app_error)? {
                jobs.push(Job::Download { path: base.join(&file).to_string_lossy().into_owned(), relative: file });
            }
        } else if !filter.is_ignored(&relative, false) {
            jobs.push(Job::Download { path: path.clone(), relative });
        } else {
            skipped += 1;
        }
    }
    let mut summary = run_jobs(core, &root, &name, connection, jobs, "Downloading", operation).await;
    summary.skipped += skipped;
    Ok(summary)
}

/// What a sync of the mapped folder (or `folder`, an absolute path inside it) would do.
pub async fn sftp_plan(core: &Shared, root: String, profile: Option<String>, direction: Direction, folder: Option<String>) -> AppResult<SyncPlan> {
    let (name, profile, config) = profile_of(core, &root, profile.as_deref())?;
    let filter = filter_of(&root, &profile, &config);
    let base = local_base(&root, &profile);
    let folder_relative = match &folder {
        Some(folder) => relative_in_mapping(&root, &profile, folder).ok_or_else(|| AppError::invalid("This folder is outside the mapped folder."))?,
        None => String::new(),
    };
    let local_dir = if folder_relative.is_empty() { base.clone() } else { base.join(&folder_relative) };
    let local = filter.walk_local(&local_dir);
    let connection = connection(core, &root, &name, &profile).await?;
    let remote = match connection.walk(&folder_relative, &filter).await {
        Ok(remote) => remote,
        // A folder that is not on the server yet: everything is new.
        Err(error) if error.code == "notFound" => BTreeMap::new(),
        Err(error) => return Err(app_error(error)),
    };
    log(core, &root, &name, "sync", if folder_relative.is_empty() { "." } else { &folder_relative }, Ok(format!("{} local, {} remote files compared", local.len(), remote.len())));
    Ok(plan(direction, &local, &remote))
}

/// Runs the items of a sync plan that the user kept.
pub async fn sftp_run_plan(core: &Shared, root: String, profile: Option<String>, items: Vec<PlanItem>, direction: Direction, operation: Option<String>) -> AppResult<TransferSummary> {
    let (name, profile, _) = profile_of(core, &root, profile.as_deref())?;
    if direction == Direction::LocalToRemote || items.iter().any(|i| i.action == Action::Upload) {
        ensure_allowed(core, &root, &profile)?;
    }
    let connection = connection(core, &root, &name, &profile).await?;
    let base = local_base(&root, &profile);
    let jobs: Vec<Job> = items
        .into_iter()
        .map(|item| {
            let path = base.join(&item.path).to_string_lossy().into_owned();
            match item.action {
                Action::Upload => Job::Upload { path, relative: item.path, overwrite: true },
                Action::Download => Job::Download { path, relative: item.path },
                Action::Delete => match direction {
                    Direction::LocalToRemote => Job::DeleteRemote { relative: item.path },
                    Direction::RemoteToLocal => Job::DeleteLocal { path, relative: item.path },
                },
            }
        })
        .collect();
    Ok(run_jobs(core, &root, &name, connection, jobs, "Syncing", operation).await)
}

enum Job {
    Upload { path: String, relative: String, overwrite: bool },
    Download { path: String, relative: String },
    DeleteRemote { relative: String },
    DeleteLocal { path: String, relative: String },
}

impl Job {
    fn relative(&self) -> &str {
        match self {
            Job::Upload { relative, .. } | Job::Download { relative, .. } | Job::DeleteRemote { relative } | Job::DeleteLocal { relative, .. } => relative,
        }
    }
}

enum JobResult {
    Done,
    RemoteChanged,
    Failed(String),
}

async fn run_job(core: &Shared, root: &str, name: &str, connection: &Connection, job: &Job) -> JobResult {
    match job {
        Job::Upload { path, relative, overwrite } => match upload_one(core, root, name, connection, path, relative, *overwrite).await {
            Ok(UploadOutcome::RemoteChanged { .. }) => JobResult::RemoteChanged,
            Ok(_) => JobResult::Done,
            Err(error) => JobResult::Failed(error.message),
        },
        Job::Download { path, relative } => match connection.download(&join_remote(connection.root(), relative), Path::new(path)).await {
            Ok(stamp) => {
                remember(core, root, name, relative, stamp);
                log(core, root, name, "download", relative, Ok(format!("{} bytes", stamp.size)));
                JobResult::Done
            }
            Err(error) => {
                log(core, root, name, "download", relative, Err(error.message.clone()));
                JobResult::Failed(error.message)
            }
        },
        Job::DeleteRemote { relative } => match connection.remove(&join_remote(connection.root(), relative)).await {
            Ok(()) => {
                update_cache(core, root, name, |cache| {
                    cache.remove(relative.as_str());
                });
                log(core, root, name, "delete", relative, Ok("removed from the server".into()));
                JobResult::Done
            }
            Err(error) => {
                log(core, root, name, "delete", relative, Err(error.message.clone()));
                JobResult::Failed(error.message)
            }
        },
        Job::DeleteLocal { path, relative } => match std::fs::remove_file(path) {
            Ok(()) => {
                log(core, root, name, "delete", relative, Ok("removed locally".into()));
                JobResult::Done
            }
            Err(error) => JobResult::Failed(error.to_string()),
        },
    }
}

/// Runs jobs at most [`PARALLEL_TRANSFERS`] at a time, reporting progress; stops starting new ones once
/// the operation is cancelled.
async fn run_jobs(core: &Shared, root: &str, name: &str, connection: Arc<Connection>, jobs: Vec<Job>, action: &str, operation: Option<String>) -> TransferSummary {
    let cancel = operation.as_deref().map(|id| core.begin_operation(id));
    let total = jobs.len();
    let mut summary = TransferSummary::default();
    let mut done = 0;
    let mut pending = jobs.into_iter();
    let mut running = tokio::task::JoinSet::new();
    loop {
        while running.len() < PARALLEL_TRANSFERS && !cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            let Some(job) = pending.next() else { break };
            let (core, root, name, connection) = (core.clone(), root.to_string(), name.to_string(), connection.clone());
            progress(&core, &root, Some(SftpProgress { action: action.to_string(), done, total, current: job.relative().to_string() }));
            running.spawn(async move {
                let result = run_job(&core, &root, &name, &connection, &job).await;
                (job.relative().to_string(), result)
            });
        }
        let Some(finished) = running.join_next().await else { break };
        done += 1;
        if let Ok((relative, result)) = finished {
            match result {
                JobResult::Done => summary.done += 1,
                JobResult::RemoteChanged => summary.remote_changed.push(relative),
                JobResult::Failed(message) => summary.failed.push((relative, message)),
            }
        }
    }
    summary.cancelled = cancel.as_ref().is_some_and(|c| c.is_cancelled()) && pending.next().is_some();
    if let Some(id) = operation.as_deref() {
        core.end_operation(id);
    }
    progress(core, root, None);
    summary.remote_changed.sort();
    summary
}

// ----- Remote Explorer and Diff with Remote -----

/// The entries of a folder on the server (`relative` to the mapped folder; empty for its top).
pub async fn sftp_list(core: &Shared, root: String, profile: Option<String>, relative: String) -> AppResult<Vec<RemoteEntry>> {
    let (name, profile, _) = profile_of(core, &root, profile.as_deref())?;
    let connection = connection(core, &root, &name, &profile).await?;
    connection.list(&join_remote(connection.root(), &relative)).await.map_err(app_error)
}

/// Downloads the server's copy of a file (absolute local `path`) to a temporary file, for a diff. Returns
/// the temporary file's path.
pub async fn sftp_remote_copy(core: &Shared, root: String, profile: Option<String>, path: String) -> AppResult<String> {
    let (name, profile, _) = profile_of(core, &root, profile.as_deref())?;
    let relative = relative_in_mapping(&root, &profile, &path).filter(|r| !r.is_empty()).ok_or_else(|| AppError::invalid("This file is outside the mapped folder."))?;
    let connection = connection(core, &root, &name, &profile).await?;
    let data = connection.read(&join_remote(connection.root(), &relative)).await.map_err(app_error)?;
    let file_name = Path::new(&relative).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let dir = core.data_dir().join("sftp-remote").join(format!("{:x}", now_seconds() ^ (data.len() as u64).rotate_left(17) ^ relative.len() as u64));
    std::fs::create_dir_all(&dir).map_err(|e| AppError::new("io", e.to_string()))?;
    let target = dir.join(file_name);
    std::fs::write(&target, data).map_err(|e| AppError::new("io", e.to_string()))?;
    log(core, &root, &name, "download", &relative, Ok("copied for comparison".into()));
    Ok(target.to_string_lossy().into_owned())
}

/// Removes a file or folder (`relative` to the mapped folder) on the server.
pub async fn sftp_delete_remote(core: &Shared, root: String, profile: Option<String>, relative: String) -> AppResult<()> {
    let (name, profile, _) = profile_of(core, &root, profile.as_deref())?;
    ensure_allowed(core, &root, &profile)?;
    let connection = connection(core, &root, &name, &profile).await?;
    let result = connection.remove(&join_remote(connection.root(), &relative)).await;
    log(core, &root, &name, "delete", &relative, result.as_ref().map(|_| "removed from the server".to_string()).map_err(|e| e.message.clone()));
    result.map_err(app_error)
}

/// The arguments for "Open SSH in Terminal": `ssh` with the profile's host, port, user and key, starting
/// a login shell in the mapped folder on the server. Returns (program, arguments, title).
pub fn sftp_terminal_command(core: &Shared, root: &str, profile: Option<&str>) -> AppResult<(String, Vec<String>, String)> {
    let (name, profile, _) = profile_of(core, root, profile)?;
    let program = core.user_settings().sftp.ssh_path.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "ssh".to_string());
    let mut args = vec!["-t".to_string()];
    if let Some(port) = profile.port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(user) = &profile.username {
        args.extend(["-l".into(), user.clone()]);
    }
    if let Some(key) = &profile.identity_file {
        args.extend(["-i".into(), key.clone()]);
    }
    // The path is quoted for the remote shell: single quotes, with any single quote written as '\''.
    let quoted = format!("'{}'", profile.remote_path.replace('\'', "'\\''"));
    args.extend(["--".into(), profile.host.clone(), format!("cd {quoted} && exec \"$SHELL\" -l")]);
    Ok((program, args, format!("SSH: {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCore;
    use oncode_sftp::testing::TestSshd;

    fn write_config(project: &Path, remote: &Path, extra: &str) {
        std::fs::create_dir_all(project.join(".oncode")).unwrap();
        let config = format!(r#"{{"profiles":{{"test":{{"host":"{}","remotePath":"{}"{extra}}}}},"ignore":[".git",".oncode","*.log"],"useGitignore":false}}"#, TestSshd::HOST, remote.display());
        std::fs::write(project.join(".oncode/sftp.json"), config).unwrap();
    }

    fn use_sshd(t: &TestCore, sshd: &TestSshd) {
        let mut settings = t.core.user_settings();
        settings.sftp.ssh_path = Some(sshd.ssh_program().to_string_lossy().into_owned());
        t.core.set_user_settings(settings).unwrap();
    }

    #[tokio::test]
    async fn configuration_needs_a_trusted_folder_and_configure_writes_the_template() {
        let t = TestCore::new();
        let project = t.project("p");
        let root = project.to_string_lossy().into_owned();
        assert_eq!(sftp_config(&t.core, &root).unwrap_err().code, "restricted");
        t.core.store.set_trusted(&root, true);
        assert_eq!(sftp_config(&t.core, &root).unwrap(), None);
        let path = sftp_configure(&t.core, &root).unwrap();
        assert!(path.ends_with("sftp.json"));
        assert_eq!(sftp_config(&t.core, &root).unwrap().unwrap().profile(None).unwrap().0, "staging");
        std::fs::write(&path, "{").unwrap();
        assert_eq!(sftp_config(&t.core, &root).unwrap_err().code, "sftpConfig");
        assert_eq!(sftp_configure(&t.core, &root).unwrap(), path, "an existing file is kept");
    }

    #[test]
    fn paths_are_relative_to_the_mapped_subfolder() {
        let profile: Profile = serde_json::from_value(serde_json::json!({ "host": "h", "remotePath": "/srv", "localPath": "public" })).unwrap();
        assert_eq!(relative_in_mapping("/p", &profile, "/p/public/css/a.css").as_deref(), Some("css/a.css"));
        assert_eq!(relative_in_mapping("/p", &profile, "/p/public").as_deref(), Some(""));
        assert_eq!(relative_in_mapping("/p", &profile, "/p/src/a.rs"), None);
    }

    #[tokio::test]
    async fn the_terminal_command_starts_a_shell_in_the_remote_folder() {
        let t = TestCore::new();
        let project = t.project("p");
        let root = project.to_string_lossy().into_owned();
        t.core.store.set_trusted(&root, true);
        std::fs::create_dir_all(project.join(".oncode")).unwrap();
        std::fs::write(project.join(".oncode/sftp.json"), r#"{"profiles":{"prod":{"host":"prod.example.com","port":2222,"username":"deploy","remotePath":"/srv/it's here"}}}"#).unwrap();
        let (program, args, title) = sftp_terminal_command(&t.core, &root, None).unwrap();
        assert_eq!((program.as_str(), title.as_str()), ("ssh", "SSH: prod"));
        assert_eq!(args, ["-t", "-p", "2222", "-l", "deploy", "--", "prod.example.com", "cd '/srv/it'\\''s here' && exec \"$SHELL\" -l"]);
    }

    /// A remembered password answers the first password question of a connection attempt; a second question
    /// (it was wrong) goes to the user, and so does a key passphrase. What the user types can be remembered.
    #[tokio::test]
    async fn remembered_passwords_answer_once_per_attempt() {
        use crate::testing::recv;
        use oncode_git::helper::Prompt;
        let mut t = TestCore::new();
        let key = "sftp:deploy@example.com".to_string();
        let ask = |core: &Shared, text: &str| {
            let (core, text, key) = (core.clone(), text.to_string(), key.clone());
            core.clone().spawn(async move { core.answer_prompt(Prompt::Askpass { prompt: text, repo: None, keychain: Some(key) }).await })
        };
        // Nothing remembered: the user is asked, and the typed password is kept.
        let asking = ask(&t.core, "deploy@example.com's password: ");
        let request = recv(&mut t.events, |e| if let CoreEvent::Prompt { request, .. } = e { Some(request) } else { None }).await;
        t.core.respond_prompt(&request.id, Some("hunter2".into()));
        assert_eq!(asking.await.unwrap().as_deref(), Some("hunter2"));
        sftp_remember_password(&t.core, key.clone()).await.unwrap();
        assert_eq!(t.core.tokens.load(&key).unwrap().unwrap().access_token, "hunter2");

        // A new attempt: answered from the keychain without asking.
        t.core.sftp_secrets.lock().unwrap().tried.clear();
        assert_eq!(ask(&t.core, "deploy@example.com's password: ").await.unwrap().as_deref(), Some("hunter2"));
        // Asked again in the same attempt (the password was wrong): the user is asked.
        let asking = ask(&t.core, "deploy@example.com's password: ");
        let request = recv(&mut t.events, |e| if let CoreEvent::Prompt { request, .. } = e { Some(request) } else { None }).await;
        t.core.respond_prompt(&request.id, Some("new-password".into()));
        assert_eq!(asking.await.unwrap().as_deref(), Some("new-password"));

        // A key passphrase never comes from the keychain.
        t.core.sftp_secrets.lock().unwrap().tried.clear();
        let asking = ask(&t.core, "Enter passphrase for key '/home/u/.ssh/id_ed25519': ");
        let request = recv(&mut t.events, |e| if let CoreEvent::Prompt { request, .. } = e { Some(request) } else { None }).await;
        t.core.respond_prompt(&request.id, None);
        assert_eq!(asking.await.unwrap(), None);
    }

    #[test]
    fn password_keys_name_the_user_host_and_port() {
        let profile = |json: serde_json::Value| -> Profile { serde_json::from_value(json).unwrap() };
        assert_eq!(password_key(&profile(serde_json::json!({ "host": "h", "remotePath": "/x" }))), "sftp:h");
        assert_eq!(password_key(&profile(serde_json::json!({ "host": "h", "username": "u", "port": 2222, "remotePath": "/x" }))), "sftp:u@h:2222");
    }

    #[tokio::test]
    async fn uploads_need_an_allowed_destination_and_a_changed_remote_file_is_not_overwritten() {
        let Some(sshd) = TestSshd::start() else { return };
        let t = TestCore::new();
        use_sshd(&t, &sshd);
        let project = t.project("site");
        let root = project.to_string_lossy().into_owned();
        t.core.store.set_trusted(&root, true);
        let remote = sshd.remote_root.join("www");
        std::fs::create_dir_all(&remote).unwrap();
        write_config(&project, &remote, "");
        std::fs::write(project.join("index.php"), "one").unwrap();
        let file = project.join("index.php").to_string_lossy().into_owned();

        let refused = sftp_upload_file(&t.core, root.clone(), None, file.clone(), false).await.unwrap_err();
        assert_eq!(refused.code, "destinationNotAllowed");
        let (destination, allowed) = sftp_destination(&t.core, &root, None).unwrap();
        assert!(!allowed);
        sftp_allow_destination(&t.core, &root, &destination);

        assert!(matches!(sftp_upload_file(&t.core, root.clone(), None, file.clone(), false).await.unwrap(), UploadOutcome::Uploaded(_)));
        assert_eq!(std::fs::read_to_string(remote.join("index.php")).unwrap(), "one");

        // Someone changes the file on the server: the next upload asks first.
        std::fs::write(remote.join("index.php"), "edited on the server").unwrap();
        std::fs::write(project.join("index.php"), "two").unwrap();
        assert!(matches!(sftp_upload_file(&t.core, root.clone(), None, file.clone(), false).await.unwrap(), UploadOutcome::RemoteChanged { .. }));
        assert_eq!(std::fs::read_to_string(remote.join("index.php")).unwrap(), "edited on the server");
        assert!(matches!(sftp_upload_file(&t.core, root.clone(), None, file.clone(), true).await.unwrap(), UploadOutcome::Uploaded(_)));
        assert_eq!(std::fs::read_to_string(remote.join("index.php")).unwrap(), "two");

        // Ignored files are not sent.
        std::fs::write(project.join("debug.log"), "x").unwrap();
        let ignored = project.join("debug.log").to_string_lossy().into_owned();
        assert_eq!(sftp_upload_file(&t.core, root.clone(), None, ignored, false).await.unwrap(), UploadOutcome::Skipped);
    }

    #[tokio::test]
    async fn folders_sync_with_a_plan_and_files_can_be_listed_compared_and_removed() {
        let Some(sshd) = TestSshd::start() else { return };
        let t = TestCore::new();
        use_sshd(&t, &sshd);
        let project = t.project("site");
        let root = project.to_string_lossy().into_owned();
        t.core.store.set_trusted(&root, true);
        let remote = sshd.remote_root.join("www");
        std::fs::create_dir_all(remote.join("old")).unwrap();
        std::fs::write(remote.join("old/gone.txt"), "x").unwrap();
        write_config(&project, &remote, "");
        std::fs::create_dir_all(project.join("css")).unwrap();
        std::fs::write(project.join("index.php"), "<?php").unwrap();
        std::fs::write(project.join("css/site.css"), "body{}").unwrap();
        std::fs::write(project.join("trace.log"), "ignored").unwrap();
        let (destination, _) = sftp_destination(&t.core, &root, None).unwrap();
        sftp_allow_destination(&t.core, &root, &destination);

        let plan = sftp_plan(&t.core, root.clone(), None, Direction::LocalToRemote, None).await.unwrap();
        let shown: Vec<(&str, Action)> = plan.items.iter().map(|i| (i.path.as_str(), i.action)).collect();
        assert_eq!(shown, [("css/site.css", Action::Upload), ("index.php", Action::Upload), ("old/gone.txt", Action::Delete)]);
        // The user keeps the uploads only (deleting is off by default).
        let kept: Vec<PlanItem> = plan.items.into_iter().filter(|i| i.action != Action::Delete).collect();
        let summary = sftp_run_plan(&t.core, root.clone(), None, kept, Direction::LocalToRemote, Some("sync-1".into())).await.unwrap();
        assert_eq!((summary.done, summary.failed.len()), (2, 0));
        assert_eq!(std::fs::read_to_string(remote.join("css/site.css")).unwrap(), "body{}");
        assert!(remote.join("old/gone.txt").exists() && !remote.join("trace.log").exists());
        assert_eq!(sftp_plan(&t.core, root.clone(), None, Direction::LocalToRemote, None).await.unwrap().items.len(), 1, "only the delete is left");

        let names: Vec<String> = sftp_list(&t.core, root.clone(), None, String::new()).await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["css", "old", "index.php"]);
        let copy = sftp_remote_copy(&t.core, root.clone(), None, project.join("index.php").to_string_lossy().into_owned()).await.unwrap();
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "<?php");

        // Download a folder; remove a folder on the server.
        std::fs::write(remote.join("old/new.txt"), "fresh").unwrap();
        let summary = sftp_download_paths(&t.core, root.clone(), None, vec![project.join("old").to_string_lossy().into_owned()], None).await.unwrap();
        assert_eq!(summary.done, 2);
        assert_eq!(std::fs::read_to_string(project.join("old/new.txt")).unwrap(), "fresh");
        sftp_delete_remote(&t.core, root.clone(), None, "old".into()).await.unwrap();
        assert!(!remote.join("old").exists());

        // A folder upload walks the folder.
        std::fs::write(project.join("css/more.css"), "a{}").unwrap();
        let summary = sftp_upload_paths(&t.core, root.clone(), None, vec![project.join("css").to_string_lossy().into_owned()], false, None).await.unwrap();
        assert_eq!(summary.done, 2);
        assert!(remote.join("css/more.css").exists());
    }
}
