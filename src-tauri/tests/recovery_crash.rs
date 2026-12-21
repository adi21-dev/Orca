use rusqlite::{Connection, backup::Backup};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn recovery_backup_crash_child() {
    let Some(root) = std::env::var_os("ORCA_RECOVERY_CRASH_FIXTURE") else {
        return;
    };
    let root = PathBuf::from(root);
    let source = Connection::open(root.join("candidate.db")).expect("candidate");
    let mut destination = Connection::open(root.join("original.db")).expect("original");
    let backup = Backup::new(&source, &mut destination).expect("backup");
    backup.step(1).expect("partial backup");
    fs::write(root.join("started"), b"ready").expect("signal parent");
    thread::sleep(Duration::from_secs(30));
}

#[test]
fn killing_a_partial_recovery_backup_preserves_original_database() {
    let root = std::env::temp_dir().join(format!("orca-crash-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&root).expect("fixture");
    let source = Connection::open(root.join("candidate.db")).expect("candidate");
    source
        .execute_batch(
            "CREATE TABLE contents(value BLOB); INSERT INTO contents VALUES (zeroblob(2000000));",
        )
        .expect("candidate content");
    drop(source);
    let destination = Connection::open(root.join("original.db")).expect("original");
    destination
        .execute_batch(
            "CREATE TABLE original(value TEXT); INSERT INTO original VALUES ('preserved');",
        )
        .expect("original content");
    drop(destination);
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", "recovery_backup_crash_child", "--nocapture"])
        .env("ORCA_RECOVERY_CRASH_FIXTURE", &root)
        .spawn()
        .expect("start child");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !root.join("started").exists() && Instant::now() < deadline {
        if child.try_wait().expect("child status").is_some() {
            panic!("child exited before starting backup");
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !root.join("started").exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("child did not start backup");
    }
    child.kill().expect("kill child");
    child.wait().expect("reap child");
    let original = Connection::open(root.join("original.db")).expect("reopen original");
    assert_eq!(
        original
            .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .expect("integrity"),
        "ok"
    );
    assert_eq!(
        original
            .query_row("SELECT value FROM original", [], |row| row
                .get::<_, String>(0))
            .expect("original data"),
        "preserved"
    );
    drop(original);
    fs::remove_dir_all(root).expect("cleanup");
}
