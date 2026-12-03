//! `.oncode/sftp.json`: where a folder is uploaded to. One or more profiles (e.g. staging and
//! production), the default one, and what is never transferred.
//!
//! Passwords are never written here: ssh asks for them, and OnCode can remember them in the system
//! keychain. Hosts and user names that start with `-` are refused, since they would be read as ssh options.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The configuration file, relative to the folder.
pub const CONFIG_PATH: &str = ".oncode/sftp.json";

/// Written by "SFTP: Configure" when the folder has no configuration yet.
pub const TEMPLATE: &str = r#"{
  "defaultProfile": "staging",
  "profiles": {
    "staging": {
      "host": "staging.example.com",
      "port": 22,
      "username": "deploy",
      "remotePath": "/var/www/app",
      "uploadOnSave": true
    }
  },
  "ignore": [".git", ".oncode", "node_modules"],
  "useGitignore": true
}
"#;

fn default_ignore() -> Vec<String> {
    [".git", ".oncode", "node_modules"].iter().map(|s| s.to_string()).collect()
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    /// A host name, or a `Host` alias from `~/.ssh/config`.
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    /// When left out, ssh takes it from its configuration (or the local user name).
    #[serde(default)]
    pub username: Option<String>,
    /// A private key; when left out, ssh uses its configuration and the agent.
    #[serde(default)]
    pub identity_file: Option<String>,
    /// The folder on the server (absolute).
    pub remote_path: String,
    /// The subfolder that is mapped; the folder itself when left out.
    #[serde(default)]
    pub local_path: Option<String>,
    /// Upload a file every time it is saved.
    #[serde(default)]
    pub upload_on_save: bool,
}

impl Profile {
    /// `user@host:/path`, as shown when asking whether files may go there.
    pub fn destination(&self) -> String {
        let user = self.username.as_deref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = self.port.filter(|p| *p != 22).map(|p| format!(":{p}")).unwrap_or_default();
        format!("{user}{}{port}:{}", self.host, self.remote_path)
    }

    /// The mapped local subfolder, relative and with forward slashes; empty for the whole folder.
    pub fn local_prefix(&self) -> String {
        self.local_path.as_deref().unwrap_or_default().replace('\\', "/").trim_matches('/').to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SftpConfig {
    #[serde(default)]
    pub default_profile: Option<String>,
    pub profiles: BTreeMap<String, Profile>,
    /// Globs that are never transferred. A pattern without `/` matches a file or folder name anywhere.
    #[serde(default = "default_ignore")]
    pub ignore: Vec<String>,
    /// Leave out what Git ignores (`.gitignore`).
    #[serde(default = "yes")]
    pub use_gitignore: bool,
}

impl SftpConfig {
    /// Reads and checks the file's text. The error is a sentence for the user.
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("{CONFIG_PATH} is not valid JSON: {e}"))?;
        if let Some(profiles) = value.get("profiles").and_then(|p| p.as_object()) {
            if let Some((name, _)) = profiles.iter().find(|(_, profile)| profile.get("password").is_some()) {
                return Err(format!(
                    "The profile \"{name}\" in {CONFIG_PATH} has a password. Passwords are not stored in this file: remove it, and OnCode asks for it when connecting (and can remember it in the system keychain)."
                ));
            }
        }
        let config: SftpConfig = serde_json::from_value(value).map_err(|e| format!("{CONFIG_PATH}: {e}"))?;
        if config.profiles.is_empty() {
            return Err(format!("{CONFIG_PATH} has no profiles."));
        }
        if let Some(default) = &config.default_profile {
            if !config.profiles.contains_key(default) {
                return Err(format!("The default profile \"{default}\" is not one of the profiles in {CONFIG_PATH}."));
            }
        }
        for (name, profile) in &config.profiles {
            let bad = |what: &str| Err(format!("The profile \"{name}\" in {CONFIG_PATH}: {what}"));
            if profile.host.trim().is_empty() || profile.host.starts_with('-') || profile.host.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return bad("the host must be a host name or an ssh config alias.");
            }
            if profile.username.as_deref().is_some_and(|u| u.is_empty() || u.starts_with('-') || u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@')) {
                return bad("the username is not valid.");
            }
            if !profile.remote_path.starts_with('/') && !profile.remote_path.starts_with('~') {
                return bad("remotePath must be an absolute path on the server (it starts with /).");
            }
            if profile.local_path.as_deref().is_some_and(|p| p.split(['/', '\\']).any(|part| part == "..")) {
                return bad("localPath must be a folder inside this folder.");
            }
        }
        Ok(config)
    }

    /// The profile called `name`, else the default one, else the first (by name).
    pub fn profile(&self, name: Option<&str>) -> Option<(&str, &Profile)> {
        let pick = |n: &str| self.profiles.get_key_value(n).map(|(k, v)| (k.as_str(), v));
        name.and_then(pick).or_else(|| self.default_profile.as_deref().and_then(pick)).or_else(|| self.profiles.iter().next().map(|(k, v)| (k.as_str(), v)))
    }

    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_is_a_valid_configuration() {
        let config = SftpConfig::parse(TEMPLATE).unwrap();
        let (name, profile) = config.profile(None).unwrap();
        assert_eq!((name, profile.destination().as_str()), ("staging", "deploy@staging.example.com:/var/www/app"));
        assert!(profile.upload_on_save && config.use_gitignore);
        assert_eq!(config.ignore, [".git", ".oncode", "node_modules"]);
    }

    #[test]
    fn profiles_are_picked_by_name_then_default_then_first() {
        let config = SftpConfig::parse(r#"{"defaultProfile":"b","profiles":{"a":{"host":"a.test","remotePath":"/a"},"b":{"host":"b.test","remotePath":"/b","port":2222}}}"#).unwrap();
        assert_eq!(config.profile(Some("a")).unwrap().0, "a");
        assert_eq!(config.profile(None).unwrap().0, "b");
        assert_eq!(config.profile(Some("zzz")).unwrap().0, "b");
        assert_eq!(config.profile(None).unwrap().1.destination(), "b.test:2222:/b");
        assert!(config.use_gitignore, "the default");
    }

    #[test]
    fn mistakes_are_explained() {
        let error = |text: &str| SftpConfig::parse(text).unwrap_err();
        assert!(error(r#"{"profiles":{"p":{"host":"h","remotePath":"/x","password":"hunter2"}}}"#).contains("Passwords are not stored"));
        assert!(error("{").contains("not valid JSON"));
        assert!(error(r#"{"profiles":{}}"#).contains("no profiles"));
        assert!(error(r#"{"defaultProfile":"x","profiles":{"p":{"host":"h","remotePath":"/x"}}}"#).contains("not one of the profiles"));
        assert!(error(r#"{"profiles":{"p":{"host":"-oProxyCommand=evil","remotePath":"/x"}}}"#).contains("host"));
        assert!(error(r#"{"profiles":{"p":{"host":"h","username":"-x","remotePath":"/x"}}}"#).contains("username"));
        assert!(error(r#"{"profiles":{"p":{"host":"h","remotePath":"relative"}}}"#).contains("absolute"));
        assert!(error(r#"{"profiles":{"p":{"host":"h","remotePath":"/x","localPath":"../up"}}}"#).contains("inside this folder"));
        assert!(error(r#"{"profiles":{"p":{"host":"h","remotePath":"/x","colour":"red"}}}"#).contains("unknown field"));
    }
}
