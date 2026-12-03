//! Errors with a short code (for the caller's decisions) and a sentence for the user.

use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::protocol::StatusCode;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SftpError {
    /// `sshNotFound`, `auth`, `hostKey`, `connection`, `remotePath`, `notFound`, `permission`, `io`, `protocol`.
    pub code: &'static str,
    pub message: String,
    /// What ssh printed, when it explains more.
    pub detail: Option<String>,
}

impl SftpError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), detail: None }
    }

    pub fn with_detail(mut self, detail: String) -> Self {
        self.detail = Some(detail).filter(|d| !d.trim().is_empty());
        self
    }

    /// A failed request about `path`.
    pub fn from_protocol(path: &str, error: ProtocolError) -> Self {
        match &error {
            ProtocolError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => Self::new("notFound", format!("{path} does not exist on the server.")),
                StatusCode::PermissionDenied => Self::new("permission", format!("Permission denied on the server: {path}")),
                _ => Self::new("protocol", format!("{path}: {}", status.error_message)),
            },
            ProtocolError::Timeout => Self::new("connection", format!("The server did not answer in time ({path}).")),
            ProtocolError::IO(message) => Self::new("connection", format!("The connection was lost ({message}).")),
            other => Self::new("protocol", format!("{path}: {other}")),
        }
    }
}

pub type Result<T> = std::result::Result<T, SftpError>;
