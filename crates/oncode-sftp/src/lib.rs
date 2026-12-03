//! SFTP for OnCode: a local folder mapped to a folder on a server (upload on save, upload and download,
//! sync with a preview). Files are always edited locally; this is file transfer, not remote development.
//!
//! - [`config`]: `.oncode/sftp.json`.
//! - [`session`]: a connection over the system `ssh` and the transfers.
//! - [`filter`]: what is never transferred.
//! - [`plan`]: what a sync would do, computed before anything is sent.

pub mod config;
pub mod error;
pub mod filter;
pub mod plan;
pub mod session;
#[cfg(feature = "test-support")]
pub mod testing;

pub use config::{Profile, SftpConfig, CONFIG_PATH};
pub use error::{Result, SftpError};
pub use filter::Filter;
pub use plan::{plan, Action, Direction, FileStamp, PlanItem, Reason, SyncPlan};
pub use session::{join_remote, ssh_args, Connection, RemoteEntry, SshCommand};
