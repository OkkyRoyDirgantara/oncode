//! Connections and transfers against a private sshd (skipped where sshd is not installed).

use oncode_sftp::testing::TestSshd;
use oncode_sftp::{join_remote, Connection, Filter, Profile};

fn profile(remote: &std::path::Path) -> Profile {
    serde_json::from_value(serde_json::json!({ "host": TestSshd::HOST, "remotePath": remote.to_string_lossy() })).unwrap()
}

#[tokio::test]
async fn uploads_downloads_lists_and_removes_over_a_real_ssh_connection() {
    let Some(sshd) = TestSshd::start() else {
        eprintln!("sshd is not available: skipped");
        return;
    };
    let remote = sshd.remote_root.join("www");
    std::fs::create_dir_all(&remote).unwrap();
    let local = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(local.path().join("src")).unwrap();
    std::fs::write(local.path().join("src/index.php"), "<?php echo 1;\n").unwrap();

    let connection = Connection::connect(&sshd.ssh_command(), &profile(&remote)).await.expect("connected");
    let root = connection.root().to_string();
    assert_eq!(std::path::Path::new(&root), remote.as_path());

    // An upload creates the missing folders and leaves no temporary file behind.
    let target = join_remote(&root, "src/index.php");
    let stamp = connection.upload(&local.path().join("src/index.php"), &target).await.unwrap();
    assert_eq!(std::fs::read_to_string(remote.join("src/index.php")).unwrap(), "<?php echo 1;\n");
    assert_eq!(stamp.size, 14);
    assert!(!remote.join("src/index.php.oncode-tmp").exists());
    assert_eq!(connection.stat(&target).await.unwrap(), Some(stamp));
    assert_eq!(connection.stat(&join_remote(&root, "missing.php")).await.unwrap(), None);

    // Overwriting keeps the file's permissions.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(remote.join("src/index.php"), std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::write(local.path().join("src/index.php"), "<?php echo 2;\n").unwrap();
        connection.upload(&local.path().join("src/index.php"), &target).await.unwrap();
        let mode = std::fs::metadata(remote.join("src/index.php")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        assert_eq!(std::fs::read_to_string(remote.join("src/index.php")).unwrap(), "<?php echo 2;\n");
    }

    // Listing and walking (with the filter).
    std::fs::create_dir_all(remote.join("node_modules/x")).unwrap();
    std::fs::write(remote.join("node_modules/x/a.js"), "x").unwrap();
    std::fs::write(remote.join("server.log"), "log").unwrap();
    let names: Vec<(String, bool)> = connection.list(&root).await.unwrap().into_iter().map(|e| (e.name, e.is_dir)).collect();
    assert_eq!(names, [("node_modules".to_string(), true), ("src".to_string(), true), ("server.log".to_string(), false)]);
    let filter = Filter::new(local.path(), &["node_modules".into()], false);
    assert_eq!(connection.walk("", &filter).await.unwrap().keys().cloned().collect::<Vec<_>>(), ["server.log", "src/index.php"]);

    // Download and read.
    let downloaded = local.path().join("copy/server.log");
    connection.download(&join_remote(&root, "server.log"), &downloaded).await.unwrap();
    assert_eq!(std::fs::read_to_string(&downloaded).unwrap(), "log");
    assert_eq!(connection.read(&join_remote(&root, "server.log")).await.unwrap(), b"log");

    // Removing a folder removes what is inside.
    connection.remove(&join_remote(&root, "node_modules")).await.unwrap();
    assert!(!remote.join("node_modules").exists());
    connection.close().await;
}

#[tokio::test]
async fn a_missing_remote_folder_and_a_dead_connection_are_reported() {
    let Some(sshd) = TestSshd::start() else { return };
    let error = Connection::connect(&sshd.ssh_command(), &profile(&sshd.remote_root.join("nope"))).await.err().expect("refused");
    assert_eq!(error.code, "remotePath");

    let connection = Connection::connect(&sshd.ssh_command(), &profile(&sshd.remote_root)).await.unwrap();
    assert!(connection.is_alive());
    // ssh ends (a network change, a laptop waking up): the connection notices, and a request fails.
    let pid = connection.ssh_pid().unwrap();
    assert!(std::process::Command::new("kill").arg(pid.to_string()).status().unwrap().success());
    let mut alive = true;
    for _ in 0..50 {
        alive = connection.is_alive();
        if !alive {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!alive, "the connection knows ssh ended");
    assert!(connection.list(connection.root()).await.is_err());
}

#[tokio::test]
async fn a_missing_ssh_program_is_explained() {
    let profile: Profile = serde_json::from_value(serde_json::json!({ "host": "example.test", "remotePath": "/srv" })).unwrap();
    let ssh = oncode_sftp::SshCommand { program: "/nonexistent/ssh".into(), envs: Vec::new() };
    let error = Connection::connect(&ssh, &profile).await.err().unwrap();
    assert_eq!(error.code, "sshNotFound");
}
