//! The SFTP state of one window: the folder's configuration, the chosen profile, the output log, and the
//! transfer in progress. Kept as a workbench extension ([`crate::sftp_folder`]).

use std::path::Path;

use gpui_kit::component::notification::NotificationType;
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Window};
use oncode_core::api::sftp::{self as sftp_api, SftpLogEntry, SftpProgress};
use oncode_core::CoreEvent;
use oncode_sftp::{Profile, SftpConfig, CONFIG_PATH};
use oncode_ui::overlay::{self, NoticeAction};
use oncode_ui::{core_bus, spawn_core, Env, WorkbenchEvent};

/// Most lines kept in the SFTP Output panel.
const LOG_LIMIT: usize = 2000;

/// What a single-file transfer ended with, for the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastResult {
    Running(String),
    Done(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderEvent {
    /// `.oncode/sftp.json` was created, changed, or removed.
    ConfigChanged,
    /// Another profile was made the active one.
    ProfileChanged,
    /// A file was saved (absolute path); upload on save decides what to do.
    Saved(String),
    /// A transfer wrote to or deleted on the server, so what the Remote Explorer lists may be out of date.
    RemoteChanged,
}

pub struct SftpFolder {
    pub env: Env,
    pub root: String,
    /// `None` without a configuration; `Err` holds why it could not be read.
    pub config: Option<Result<SftpConfig, String>>,
    /// The profile chosen in this folder (remembered across sessions); the configuration's default when `None`
    /// or no longer configured. Upload on save, the commands and the status bar use it.
    pub profile: Option<String>,
    pub log: Vec<SftpLogEntry>,
    pub progress: Option<SftpProgress>,
    /// A transfer in progress has changed the server; [`FolderEvent::RemoteChanged`] follows when it ends.
    remote_changed: bool,
    pub last: Option<LastResult>,
    /// The id of the transfer of several files in progress (for Cancel).
    pub operation: Option<String>,
    /// The commands and views of a configured folder are registered in the window.
    pub registered: bool,
    /// A path to show once the Remote Explorer is built (relative to the mapped folder).
    pub pending_reveal: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FolderEvent> for SftpFolder {}

impl SftpFolder {
    pub fn new(env: Env, root: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let bus = core_bus(cx);
        let mut subscriptions = vec![cx.subscribe_in(&bus, window, |this: &mut Self, _, event: &CoreEvent, window, cx| match event {
            // A password typed for this folder's server worked: offer to remember it.
            CoreEvent::SftpPasswordTyped { root, key, destination } if *root == this.root => {
                let (core, key) = (this.env.core.clone(), key.clone());
                overlay::notify(
                    NotificationType::Info,
                    "sftp-remember-password",
                    "Remember the password?",
                    format!("OnCode can keep the password for {destination} in the system keychain, so it is not asked again."),
                    vec![
                        NoticeAction::new("sftp-password-no", "Not Now", |_, _| {}),
                        NoticeAction::new("sftp-password-remember", "Remember", move |window, cx| {
                            let (core, key) = (core.clone(), key.clone());
                            let task = spawn_core(cx, async move { sftp_api::sftp_remember_password(&core, key).await });
                            window
                                .spawn(cx, async move |cx| {
                                    if let Err(error) = task.await {
                                        let _ = cx.update(|window, cx| overlay::show_error(&error, window, cx));
                                    }
                                })
                                .detach();
                        })
                        .primary(),
                    ],
                    window,
                    cx,
                );
            }
            CoreEvent::SftpOutput { root, entry } if *root == this.root => {
                // Once per operation: a single upload or delete now, a transfer of several files when it ends.
                if entry.ok && matches!(entry.action.as_str(), "upload" | "delete") {
                    if this.progress.is_some() {
                        this.remote_changed = true;
                    } else {
                        cx.emit(FolderEvent::RemoteChanged);
                    }
                }
                this.log.push(entry.clone());
                if this.log.len() > LOG_LIMIT {
                    this.log.drain(..this.log.len() - LOG_LIMIT);
                }
                cx.notify();
            }
            CoreEvent::SftpProgress { root, progress } if *root == this.root => {
                this.progress = progress.clone();
                if progress.is_none() && std::mem::take(&mut this.remote_changed) {
                    cx.emit(FolderEvent::RemoteChanged);
                }
                cx.notify();
            }
            _ => {}
        })];
        if let Some(workbench) = env.workbench.upgrade() {
            subscriptions.push(cx.subscribe_in(&workbench, window, |this, _, event: &WorkbenchEvent, _, cx| match event {
                WorkbenchEvent::FsChanged { paths, overflow } => {
                    let config = Path::new(&this.root).join(CONFIG_PATH);
                    if *overflow || paths.iter().any(|p| Path::new(p) == config) {
                        this.reload(cx);
                    }
                }
                WorkbenchEvent::FileSaved(path) => {
                    if Path::new(path) == Path::new(&this.root).join(CONFIG_PATH) {
                        this.reload(cx);
                    }
                    cx.emit(FolderEvent::Saved(path.clone()));
                }
                _ => {}
            }));
        }
        // The window closed: its SFTP connections are closed too.
        subscriptions.push(cx.on_release(|this: &mut Self, cx| {
            let (core, root) = (this.env.core.clone(), this.root.clone());
            spawn_core(cx, async move { sftp_api::sftp_close(&core, &root).await }).detach();
        }));
        let profile = sftp_api::sftp_chosen_profile(&env.core, &root);
        let mut this = Self { env, root, config: None, profile, log: Vec::new(), progress: None, remote_changed: false, last: None, operation: None, registered: false, pending_reveal: None, _subscriptions: subscriptions };
        this.config = this.read_config();
        this
    }

    fn read_config(&self) -> Option<Result<SftpConfig, String>> {
        match sftp_api::sftp_config(&self.env.core, &self.root) {
            Ok(Some(config)) => Some(Ok(config)),
            Ok(None) => None,
            Err(error) => Some(Err(error.message)),
        }
    }

    /// Reads `.oncode/sftp.json` again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let config = self.read_config();
        if config != self.config {
            self.config = config;
            cx.emit(FolderEvent::ConfigChanged);
            cx.notify();
        }
    }

    pub fn has_config(&self) -> bool {
        self.config.is_some()
    }

    /// The configuration, when it could be read.
    pub fn valid_config(&self) -> Option<&SftpConfig> {
        self.config.as_ref().and_then(|c| c.as_ref().ok())
    }

    /// The profile in use: (name, profile).
    pub fn active_profile(&self) -> Option<(String, Profile)> {
        let config = self.valid_config()?;
        config.profile(self.profile.as_deref()).map(|(name, profile)| (name.to_string(), profile.clone()))
    }

    pub fn profile_name(&self) -> Option<String> {
        self.active_profile().map(|(name, _)| name)
    }

    /// The configured profiles, in order (with their names).
    pub fn profiles(&self) -> Vec<(String, Profile)> {
        self.valid_config().map(|config| config.profiles.iter().map(|(name, profile)| (name.clone(), profile.clone())).collect()).unwrap_or_default()
    }

    /// Whether there are several profiles: the Remote Explorer lists each, and the switcher shows.
    pub fn has_several_profiles(&self) -> bool {
        self.valid_config().is_some_and(|config| config.profiles.len() > 1)
    }

    /// Makes `name` the active profile, remembered for this folder.
    pub fn set_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.profile_name().as_deref() == Some(name) && self.profile.is_some() {
            return;
        }
        self.profile = Some(name.to_string());
        self.last = None;
        let (core, root, name) = (self.env.core.clone(), self.root.clone(), name.to_string());
        cx.background_spawn(async move { sftp_api::sftp_choose_profile(&core, &root, &name) }).detach();
        cx.emit(FolderEvent::ProfileChanged);
        cx.notify();
    }

    pub fn set_last(&mut self, last: Option<LastResult>, cx: &mut Context<Self>) {
        self.last = last;
        cx.notify();
    }
}

pub fn folder_entity(env: Env, root: String, window: &mut Window, cx: &mut App) -> Entity<SftpFolder> {
    cx.new(|cx| SftpFolder::new(env, root, window, cx))
}
