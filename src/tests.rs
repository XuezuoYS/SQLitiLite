use crate::{
    database::{Mode, display},
    session::{Action::*, Session},
};
use rusqlite::Connection;
use tempfile::TempDir;
thread_local! {
    static FAILURE: std::cell::Cell<Option<(&'static str,std::io::ErrorKind)>> = const {std::cell::Cell::new(None)};
    pub(crate) static LIMIT_PAGES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(crate) fn saveCheckpoint(phase: &str) -> anyhow::Result<()> {
    if std::env::var("SBL_TEST_CRASH_PHASE").as_deref() == Ok(phase) {
        std::process::exit(77);
    }
    if let Some((point, kind)) = FAILURE.get()
        && point == phase
    {
        FAILURE.set(None);
        return Err(std::io::Error::from(kind).into());
    }
    Ok(())
}

#[test]
fn abruptExit() {
    if let Some(path) = std::env::var_os("SBL_TEST_CRASH_DB") {
        let mut s = Session::new(Some(path.into()));
        s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
        s.ask(Write);
        s.form.as_mut().unwrap().fields[0].1 =
            "UPDATE items SET v=zeroblob(3145728) WHERE id=1".into();
        s.submit();
        ok(&s);
        check(&mut s);
        s.submit();
        panic!("未到达测试中断点 {}", s.error);
    }
    for phase in [
        "snapshot",
        "rotation",
        "backupReady",
        "beforeCommit",
        "afterCommit",
    ] {
        let (dir, mut s) = fixture();
        safe(&mut s);
        edit(&mut s, "first");
        check(&mut s);
        s.submit();
        ok(&s);
        drop(s);
        let path = dir.path().join("test.db");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::abruptExit", "--nocapture"])
            .env("SBL_TEST_CRASH_PHASE", phase)
            .env("SBL_TEST_CRASH_DB", &path)
            .env("SBL_TEST_CONFIG", crate::backup::testConfig())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(77),
            "{phase}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        // A new writable SQLite connection can roll back a hot journal.
        if phase == "afterCommit" {
            assert_eq!(
                Connection::open(&path)
                    .unwrap()
                    .query_row("SELECT length(v) FROM items WHERE id=1", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                3145728
            );
        } else {
            assert_eq!(read(&dir, "test.db"), "first");
        }
        crate::backup::verify(&Connection::open(&path).unwrap()).unwrap();
        if matches!(phase, "snapshot" | "rotation") {
            assert_eq!(read(&dir, "test.db.sbl-pending"), "first");
            assert!(crate::backup::inventory(&path).is_err());
        } else {
            assert_eq!(read(&dir, "test.db.bak1"), "first");
            assert_eq!(read(&dir, "test.db.bak2"), "old");
            assert_eq!(crate::backup::inventory(&path).unwrap().slots.len(), 2);
        }
    }
}
#[test]
fn backupIoFailures() {
    use std::io::ErrorKind::*;
    for (phase, kind) in [
        ("snapshot", StorageFull),
        ("rotation", PermissionDenied),
        ("beforeCommit", StorageFull),
    ] {
        let (dir, mut s) = fixture();
        safe(&mut s);
        edit(&mut s, "pending");
        check(&mut s);
        FAILURE.set(Some((phase, kind)));
        s.submit();
        assert!(FAILURE.get().is_none());
        assert!(!s.error.is_empty());
        assert_eq!(read(&dir, "test.db"), "old");
        assert_eq!(s.pending(), 1);
        assert_eq!(
            read(
                &dir,
                if phase == "beforeCommit" {
                    "test.db.bak1"
                } else {
                    "test.db.sbl-pending"
                }
            ),
            "old"
        );
    }
}
#[test]
fn sqliteFullAfterBackup() {
    let (dir, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "first");
    edit(&mut s, &"x".repeat(100_000));
    check(&mut s);
    LIMIT_PAGES.set(true);
    let err = s.db.as_mut().unwrap().commit(3).unwrap_err();
    assert_eq!(
        err.downcast_ref::<rusqlite::Error>()
            .unwrap()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    assert_eq!(s.pending(), 2);
    assert_eq!(read(&dir, "test.db"), "old");
    assert_eq!(read(&dir, "test.db.bak1"), "old");
    s.submit();
    ok(&s);
    assert_eq!(read(&dir, "test.db").len(), 100_000);
    assert!(!dir.path().join("test.db.bak2").exists());
}
#[test]
fn commitLockAndPendingMarker() {
    let (dir, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "pending");
    let lock = Connection::open(dir.path().join("test.db")).unwrap();
    lock.execute_batch("BEGIN; SELECT * FROM items;").unwrap();
    check(&mut s);
    s.submit();
    assert!(s.error.contains("提交出错"), "{}", s.error);
    lock.execute_batch("ROLLBACK").unwrap();
    assert_eq!(read(&dir, "test.db"), "old");
    assert_eq!(read(&dir, "test.db.bak1"), "old");
    let marker = dir.path().join("test.db.sbl-pending");
    std::fs::write(&marker, b"unexpected").unwrap();
    s.submit();
    assert!(s.error.contains(".sbl-pending"), "{}", s.error);
    assert_eq!(std::fs::read(marker).unwrap(), b"unexpected");
    assert_eq!(read(&dir, "test.db"), "old");
    assert_eq!(s.pending(), 1);
}
fn fixture() -> (TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    Connection::open(&path).unwrap().execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,v TEXT);INSERT INTO items VALUES(1,'old'),(2,'more');").unwrap();
    let s = Session::new(Some(path));
    assert!(s.error.is_empty(), "{}", s.error);
    (dir, s)
}
fn requestCreate(s: &mut Session, path: &std::path::Path) {
    s.ask(Create);
    s.form.as_mut().unwrap().fields[0].1 = path.display().to_string();
    s.submit();
}
#[test]
fn createAndSaveFirstTable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("新建 数据库.db");
    let mut s = Session::new(None);
    requestCreate(&mut s, &path);
    ok(&s);
    assert_eq!(s.form.as_ref().unwrap().action, CreateConfirm);
    assert!(!path.exists());
    s.cancel();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    requestCreate(&mut s, &path);
    s.submit();
    ok(&s);
    assert!(
        std::fs::read(&path)
            .unwrap()
            .starts_with(b"SQLite format 3\0")
    );
    assert!(s.objects.is_empty() && s.mode() == Mode::Read);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    safe(&mut s);
    s.ask(Table);
    s.form.as_mut().unwrap().fields[0].1 = "notes".into();
    s.form.as_mut().unwrap().fields[2].1 = "title TEXT); DROP TABLE notes; --".into();
    s.submit();
    assert!(!s.error.is_empty() && s.pending() == 0);
    s.form.as_mut().unwrap().fields[2].1 = "标题 TEXT， score real".into();
    s.submit();
    ok(&s);
    assert_eq!(s.grid.columns.len(), 3);
    check(&mut s);
    assert!(Session::new(Some(path.clone())).objects.is_empty());
    s.submit();
    ok(&s);
    assert_eq!(Session::new(Some(path)).objects[0].name, "notes");
    s.open(&dir.path().join("新建 数据库.db.bak1")).unwrap();
    assert!(s.objects.is_empty());
}
#[test]
fn protectExistingTargetsAndSession() {
    let (dir, mut s) = fixture();
    let path = dir.path().join("new.db");
    requestCreate(&mut s, &path);
    ok(&s);
    std::fs::write(&path, b"original").unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert_eq!(s.view.table, "items");
    for suffix in ["-wal", "-shm", "-journal", ".bak9", ".sbl-pending"] {
        let name = format!("other{suffix}.db");
        std::fs::write(dir.path().join(format!("{name}{suffix}")), b"old").unwrap();
        s.cancel();
        requestCreate(&mut s, &dir.path().join(name));
        assert!(!s.error.is_empty());
    }
    s.cancel();
    safe(&mut s);
    edit(&mut s, "keep");
    s.ask(Create);
    assert!(s.form.is_none());
    assert_eq!(s.pending(), 1);
}
fn ok(s: &Session) {
    assert!(s.error.is_empty(), "{}", s.error)
}
fn safe(s: &mut Session) {
    s.db.as_mut().unwrap().switch(Mode::Safe).unwrap()
}
fn edit(s: &mut Session, text: &str) {
    s.col = 1;
    s.ask(Edit);
    ok(s);
    s.form.as_mut().unwrap().fields[0].1 = text.into();
    s.submit();
    ok(s)
}
fn check(s: &mut Session) {
    s.ask(Review);
    ok(s);
    s.submit();
    ok(s);
    assert_eq!(s.form.as_ref().unwrap().action, Confirm)
}
fn read(d: &TempDir, name: &str) -> String {
    Connection::open(d.path().join(name))
        .unwrap()
        .query_row("SELECT v FROM items WHERE id=1", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn protected() {
    let (_d, mut s) = fixture();
    for a in [Edit, Delete, Insert, Table, Column, Write] {
        s.ask(a);
        assert!(s.form.is_none())
    }
    safe(&mut s);
    s.ask(Edit);
    assert!(s.form.is_none());
    s.ask(Write);
    assert!(s.form.is_none());
    for sql in [
        "ATTACH ':memory:' AS other",
        "SELECT 1; DELETE FROM items",
        "PRAGMA user_version=9",
        "DELETE FROM items RETURNING *",
    ] {
        s.ask(Query);
        s.form.as_mut().unwrap().fields[0].1 = sql.into();
        s.submit();
        assert!(!s.error.is_empty(), "{sql}");
        s.cancel()
    }
}
#[test]
fn globalBackupCount() {
    let (dir, _) = fixture();
    let config = dir.path().join("config/settings.ini");
    let path = dir.path().join("test.db");
    let mut s = Session::withConfig(Some(path.clone()), Some(config.clone()));
    assert!(!config.exists());
    safe(&mut s);
    s.ask(Settings);
    s.form.as_mut().unwrap().fields[0].1 = "9".into();
    s.submit();
    ok(&s);
    assert!(!dir.path().join("test.db.sbl-backups").exists());
    edit(&mut s, "saved");
    check(&mut s);
    s.submit();
    ok(&s);
    let mut reopened = Session::withConfig(None, Some(config.clone()));
    assert_eq!(reopened.backups, 9);
    let (_other, second) = fixture();
    reopened.open(&second.db.unwrap().path).unwrap();
    assert_eq!(reopened.backups, 9);
    reopened.ask(Settings);
    reopened.form.as_mut().unwrap().fields[0].1 = "1".into();
    reopened.submit();
    ok(&reopened);
    reopened.open(&path).unwrap();
    assert_eq!(reopened.backups, 1);
    assert!(dir.path().join("test.db.bak1").exists());
    edit(&mut s, "second");
    check(&mut s);
    assert_eq!(s.backups, 1);
    crate::settings::save(&config, 7).unwrap();
    s.submit();
    assert!(s.error.contains("已变更"));
    assert_eq!(read(&dir, "test.db"), "saved");
    s.cancel();
    crate::settings::save(&config, 1).unwrap();
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(read(&dir, "test.db.bak"), "saved");
    assert!(!dir.path().join("test.db.bak1").exists());
}
#[test]
fn settingsNeverWriteDatabaseFiles() {
    let (dir, _) = fixture();
    let profile = tempfile::tempdir().unwrap();
    let config = profile.path().join("settings.ini");
    let path = dir.path().join("test.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "PRAGMA user_version=45; PRAGMA application_id=321;
         CREATE TABLE settings(backupCount INTEGER); INSERT INTO settings VALUES(8);",
        )
        .unwrap();
    let snapshot = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), std::fs::read(entry.path()).unwrap())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let set = |s: &mut Session, n: usize| {
        let before = snapshot();
        let manifest = crate::backup::manifestPath(&path).unwrap();
        let record = std::fs::read(&manifest).ok();
        let pending = s.pending();
        s.ask(Settings);
        s.form.as_mut().unwrap().fields[0].1 = n.to_string();
        s.submit();
        ok(s);
        assert_eq!(snapshot(), before);
        assert_eq!(std::fs::read(manifest).ok(), record);
        assert_eq!(s.pending(), pending);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            format!("backupCount={n}\n")
        );
    };
    let mut s = Session::withConfig(None, Some(config.clone()));
    set(&mut s, 4);
    s.open(&path).unwrap();
    assert_eq!(s.backups, 4);
    set(&mut s, 2);
    safe(&mut s);
    edit(&mut s, "first");
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(snapshot().len(), 2);
    edit(&mut s, "pending");
    set(&mut s, 6);
    assert_eq!(display(&s.grid.rows[0][1]), "pending");
    s.ask(Discard);
    s.submit();
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    set(&mut s, 1);
    s.ask(BackupList);
    s.submit();
    ok(&s);
    assert_eq!(display(&s.grid.rows[0][1]), "old");
    s.ask(BackupList);
    assert_eq!(s.backups, 1);
    assert_eq!(crate::settings::load(&config).unwrap(), 1);
    assert_eq!(read(&dir, "test.db"), "first");
}
#[test]
fn invalidGlobalSettings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.ini");
    let mut s = Session::withConfig(None, Some(path.clone()));
    s.ask(Settings);
    s.form.as_mut().unwrap().fields[0].1 = "0".into();
    s.submit();
    assert!(!s.error.is_empty() && !path.exists());
    s.cancel();
    s.ask(Settings);
    std::fs::write(&path, "foreign").unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "foreign");
    assert_eq!(s.backups, 3);
}
#[test]
fn recallQueryWithoutExecuting() {
    let (dir, mut s) = fixture();
    for sql in ["SELECT 1", "SELECT 2", "SELECT 1"] {
        s.ask(Query);
        s.form.as_mut().unwrap().fields[0].1 = sql.into();
        s.submit();
        ok(&s);
    }
    s.ask(Query);
    s.form.as_mut().unwrap().fields[0].1 = "draft".into();
    s.ask(Recent);
    assert_eq!(s.form.as_ref().unwrap().choices, ["SELECT 1", "SELECT 2"]);
    s.cancel();
    assert_eq!(s.form.as_ref().unwrap().fields[0].1, "draft");
    s.ask(Recent);
    s.form.as_mut().unwrap().fields[0].1 = "2".into();
    s.submit();
    ok(&s);
    assert_eq!(s.form.as_ref().unwrap().fields[0].1, "SELECT 2");
    assert_eq!(s.view.query, "SELECT 1");
    s.submit();
    assert_eq!(s.view.query, "SELECT 2");
    s.open(&dir.path().join("test.db")).unwrap();
    s.ask(Recent);
    assert!(s.form.is_none());
}
#[test]
fn duplicateTypedRow() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("rows.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,c,d,e,f,g,calc GENERATED ALWAYS AS (a||b));
        INSERT INTO t VALUES(1, '001', '', NULL, 'NULL', x'0061ff', 1.0, 'hex:xyz');
        INSERT INTO t(id,a) VALUES(2,zeroblob(70000));",
    )
    .unwrap();
    let mut s = Session::new(Some(path));
    s.ask(Duplicate);
    assert!(s.form.is_none());
    safe(&mut s);
    s.row = 1;
    s.ask(Duplicate);
    assert!(s.error.contains("仅预览"));
    s.row = 0;
    s.ask(Duplicate);
    ok(&s);
    let fields = &s.form.as_ref().unwrap().fields;
    assert_eq!(fields.len(), 8);
    assert!(fields[0].1.is_empty());
    s.submit();
    ok(&s);
    assert_eq!(&s.grid.rows[2][1..], &s.grid.rows[0][1..]);
    assert_eq!(s.pending(), 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    s.history(false).unwrap();
    assert_eq!(s.grid.rows.len(), 2);
}
#[test]
fn seekBothDirections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seek.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items(rowid TEXT, title TEXT);
        WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<257)
        INSERT INTO items(_rowid_,rowid,title) SELECT 7*i-800,
            CASE WHEN i%4=0 THEN 'yes' ELSE 'no' END,
            CASE WHEN i%4=2 THEN 'yes' ELSE 'no' END FROM seq;",
    )
    .unwrap();
    let mut s = Session::new(Some(path));
    s.ask(Filter);
    s.form.as_mut().unwrap().fields[0].1 = "yes".into();
    s.submit();
    ok(&s);
    assert!(s.grid.rowidOrder);
    s.col = 1;
    let mut seen = s.grid.keys.clone();
    for _ in 0..2 {
        s.page(true).unwrap();
        seen.extend(s.grid.keys.clone());
        assert_eq!(s.col, 1);
    }
    assert!(!s.grid.more);
    let expected: Vec<_> = (1..=128)
        .map(|i| vec![rusqlite::types::Value::Integer(i * 14 - 800)])
        .collect();
    assert_eq!(seen, expected);
    for i in [1, 0] {
        s.page(false).unwrap();
        assert_eq!(s.grid.keys, expected[i * 50..i * 50 + 50]);
        assert!(s.grid.more);
    }
    s.sort(1).unwrap();
    assert!(!s.grid.rowidOrder);
    s.page(true).unwrap();
    assert_eq!(s.view.page, 1);
}
#[test]
fn saveAndRotate() {
    let (d, mut s) = fixture();
    safe(&mut s);
    for t in ["a", "b", "c", "d"] {
        edit(&mut s, t);
        check(&mut s);
        s.submit();
        ok(&s)
    }
    for (file, value) in [
        ("test.db", "d"),
        ("test.db.bak1", "c"),
        ("test.db.bak2", "b"),
        ("test.db.bak3", "a"),
    ] {
        assert_eq!(read(&d, file), value)
    }
    s.backups = 1;
    edit(&mut s, "e");
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db.bak"), "d")
}
#[test]
fn onlyFinalConfirmationWrites() {
    for mode in [Mode::Safe, Mode::Full] {
        let (dir, mut s) = fixture();
        let path = dir.path().join("test.db");
        let original = std::fs::read(&path).unwrap();
        assert!(s.db.as_ref().unwrap().mode == Mode::Read);
        s.db.as_mut().unwrap().switch(mode).unwrap();
        edit(&mut s, "confirmed");
        check(&mut s);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        s.cancel();
        assert_eq!(s.pending(), 1);
        check(&mut s);
        s.submit();
        ok(&s);
        assert_eq!(read(&dir, "test.db"), "confirmed");
        assert_eq!(read(&dir, "test.db.bak1"), "old");
        s.open(&path).unwrap();
        assert!(s.db.as_ref().unwrap().mode == Mode::Read);
    }
}
#[test]
fn cancelAndUndo() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "x' OR 1");
    s.ask(Review);
    s.cancel();
    check(&mut s);
    s.cancel();
    assert_eq!(read(&d, "test.db"), "old");
    assert!(!d.path().join("test.db.bak1").exists());
    s.history(false).unwrap();
    assert_eq!(s.pending(), 0);
    s.history(true).unwrap();
    assert_eq!(display(&s.grid.rows[0][1]), "x' OR 1");
    assert_eq!(display(&s.grid.rows[1][1]), "more")
}
#[test]
fn conflict() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "new");
    check(&mut s);
    Connection::open(d.path().join("test.db"))
        .unwrap()
        .execute_batch("UPDATE items SET v='external'")
        .unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(s.pending(), 1);
    assert_eq!(read(&d, "test.db"), "external");
}
#[test]
fn unrelatedBackup() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "new");
    check(&mut s);
    let path = d.path().join("test.db.bak1");
    std::fs::write(&path, "mine").unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "mine");
    assert_eq!(read(&d, "test.db"), "old")
}
#[test]
fn wal() {
    let (d, mut s) = fixture();
    let path = d.path().join("test.db");
    drop(s.db.take());
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL;UPDATE items SET v='wal'")
        .unwrap();
    s.open(&path).unwrap();
    safe(&mut s);
    edit(&mut s, "new");
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db.bak1"), "wal");
}
#[test]
fn schemaAndRaw() {
    let (_d, mut s) = fixture();
    safe(&mut s);
    for (a, name) in [(Column, "new column"), (Index, "ix"), (Table, "sample")] {
        s.ask(a);
        s.form.as_mut().unwrap().fields[0].1 = name.into();
        s.submit();
        ok(&s);
    }
    check(&mut s);
    s.submit();
    ok(&s);
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    for sql in [
        "COMMIT",
        "ATTACH ':memory:' AS x",
        "VACUUM",
        "PRAGMA journal_mode=WAL",
        "UPDATE items SET v=1;DELETE FROM items",
    ] {
        s.ask(Write);
        s.form.as_mut().unwrap().fields[0].1 = sql.into();
        s.submit();
        assert!(!s.error.is_empty(), "{sql}");
        s.cancel()
    }
    s.ask(Write);
    s.form.as_mut().unwrap().fields[0].1 = "DROP TABLE sample".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s)
}

#[test]
fn foreignKeysAndTriggers() {
    for schema in [
        "CREATE TABLE child(x REFERENCES items(id) ON DELETE CASCADE);INSERT INTO child VALUES (1)",
        "CREATE TRIGGER on_delete AFTER DELETE ON items BEGIN UPDATE items SET v='trigger'; END;",
    ] {
        let (d, mut s) = fixture();
        let path = d.path().join("test.db");
        drop(s.db.take());
        Connection::open(&path)
            .unwrap()
            .execute_batch(schema)
            .unwrap();
        s.open(&path).unwrap();
        safe(&mut s);
        let i = s.objects.iter().position(|o| o.name == "items").unwrap();
        s.select(i).unwrap();
        s.ask(Delete);
        s.submit();
        assert!(!s.error.is_empty());
        assert_eq!(s.pending(), 0);
        assert_eq!(read(&d, "test.db"), "old")
    }
}

fn withDependencies(sql: &str) -> (TempDir, Session) {
    let (d, mut s) = fixture();
    let path = d.path().join("test.db");
    drop(s.db.take());
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA user_version=23; PRAGMA application_id=987; CREATE TABLE archive(id,v);",
    )
    .unwrap();
    db.execute_batch(sql).unwrap();
    s.open(&path).unwrap();
    s.select(s.objects.iter().position(|o| o.name == "items").unwrap())
        .unwrap();
    safe(&mut s);
    (d, s)
}
fn addColumn(s: &mut Session, name: &str) {
    s.ask(Column);
    s.form.as_mut().unwrap().fields[0].1 = name.into();
    s.submit();
}
#[test]
fn rejectBrokenDependencies() {
    for (schema, dependency) in [
        (
            "CREATE VIEW export AS SELECT * FROM items UNION ALL SELECT * FROM archive",
            "export",
        ),
        ("CREATE VIEW output AS SELECT * FROM items", "output"),
        (
            "CREATE TRIGGER copy AFTER INSERT ON archive BEGIN INSERT INTO items VALUES(new.id,new.v); END",
            "archive",
        ),
        (
            "CREATE TRIGGER copy AFTER UPDATE OF v ON items BEGIN INSERT INTO archive SELECT * FROM items; END",
            "items",
        ),
        (
            "CREATE VIEW feed AS SELECT id,v FROM archive; CREATE TRIGGER copy INSTEAD OF INSERT ON feed BEGIN INSERT INTO items VALUES(new.id,new.v); END",
            "feed",
        ),
    ] {
        for queued in [false, true] {
            let (d, mut s) = withDependencies(schema);
            s.db.as_mut().unwrap().queued = queued;
            addColumn(&mut s, "extra");
            if queued {
                ok(&s);
                check(&mut s);
                s.submit();
                assert_eq!(s.pending(), 1);
                assert_eq!(read(&d, "test.db.bak1"), "old");
            } else {
                assert_eq!(s.pending(), 0);
                assert!(!d.path().join("test.db.bak1").exists());
            }
            assert!(
                s.error.contains(dependency),
                "{schema} queued={queued} {}",
                s.error
            );
            let db = Connection::open(d.path().join("test.db")).unwrap();
            assert_eq!(db.prepare("SELECT * FROM items").unwrap().column_count(), 2);
            assert_eq!(crate::safety::identifiers(&db).unwrap(), (23, 987));
        }
    }
}
#[test]
fn compatibleDependenciesAreNotExecuted() {
    let (d,mut s) = withDependencies(
        "CREATE VIEW feed AS SELECT id,v FROM items;
         CREATE TRIGGER copy INSTEAD OF INSERT ON feed BEGIN INSERT INTO items(id,v) VALUES(new.id,new.v); END;
         CREATE TRIGGER trace AFTER UPDATE ON items BEGIN INSERT INTO archive VALUES(new.id,new.v); END;"
    );
    addColumn(&mut s, "_RowId_");
    assert!(s.error.contains("行号"));
    s.cancel();
    addColumn(&mut s, "extra");
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s);
    let db = Connection::open(d.path().join("test.db")).unwrap();
    assert_eq!(db.prepare("SELECT * FROM items").unwrap().column_count(), 3);
    assert_eq!(db.prepare("SELECT * FROM feed").unwrap().column_count(), 2);
    assert_eq!(
        db.query_row("SELECT count(*) FROM archive", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(crate::safety::identifiers(&db).unwrap(), (23, 987));
}
#[test]
fn deferredForeignKeyRollsBack() {
    let (d, mut s) = withDependencies(
        "CREATE TABLE child(x REFERENCES items(id) DEFERRABLE INITIALLY DEFERRED); INSERT INTO child VALUES(1)",
    );
    s.db.as_mut().unwrap().queued = true;
    edit(&mut s, "pending");
    s.ask(Delete);
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    assert!(
        s.error.contains("child") && s.error.contains("items"),
        "{}",
        s.error
    );
    assert_eq!(s.pending(), 2);
    assert_eq!(read(&d, "test.db"), "old");
    assert_eq!(read(&d, "test.db.bak1"), "old");
}
#[test]
fn rowLifecycle() {
    let (d, mut s) = fixture();
    safe(&mut s);
    s.ask(Insert);
    s.form.as_mut().unwrap().fields[1].1 = "text:001".into();
    s.submit();
    ok(&s);
    assert_eq!(display(&s.grid.rows[2][1]), "001");
    s.row = 1;
    s.ask(Delete);
    s.submit();
    ok(&s);
    assert_eq!(s.grid.rows.len(), 2);
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db"), "old");
    assert_eq!(display(&s.grid.rows[1][1]), "001")
}
#[test]
fn compositeAndQuotedIds() {
    let (d, mut s) = fixture();
    let path = d.path().join("test.db");
    drop(s.db.take());
    Connection::open(&path).unwrap().execute_batch("CREATE TABLE \"my\"\"table\"(a,b,c,PRIMARY KEY(a,c)) WITHOUT ROWID;INSERT INTO \"my\"\"table\" VALUES('x','test',1),('x','test',2)").unwrap();
    s.open(&path).unwrap();
    s.select(1).unwrap();
    safe(&mut s);
    edit(&mut s, "中文");
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(display(&s.grid.rows[0][1]), "中文");
    assert_eq!(display(&s.grid.rows[1][1]), "test")
}
#[test]
fn largeDatabaseQueuesAndCommits() {
    let (d, mut s) = fixture();
    let path = d.path().join("test.db");
    drop(s.db.take());
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE payload(data BLOB); INSERT INTO payload VALUES(zeroblob(67108864));",
    )
    .unwrap();
    s.open(&path).unwrap();
    safe(&mut s);
    s.col = 1;
    s.ask(Edit);
    s.form.as_mut().unwrap().fields[0].1 = "new".into();
    s.submit();
    ok(&s);
    assert!(s.db.as_ref().unwrap().queued);
    assert_eq!(s.pending(), 1);
    assert_eq!(s.rowMark(0), "~");
    assert_eq!(display(&s.grid.rows[0][1]), "new");
    assert_eq!(read(&d, "test.db"), "old");
    s.history(false).unwrap();
    assert_eq!(display(&s.grid.rows[0][1]), "old");
    s.history(true).unwrap();
    s.ask(Review);
    assert!(s.form.as_ref().unwrap().note.contains("尚未执行"));
    s.submit();
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db"), "new");
    assert_eq!(read(&d, "test.db.bak1"), "old");
    s.select(1).unwrap();
    assert!(display(&s.grid.rows[0][0]).contains("67108864"));
}
#[test]
fn terminalLayouts() {
    use ratatui::{Terminal, backend::TestBackend};
    let (_d, mut s) = fixture();
    safe(&mut s);
    s.col = 1;
    s.grid.rows[0][1] = rusqlite::types::Value::Blob(vec![42; 77]);
    for (w, h) in [
        (47, 16),
        (48, 16),
        (49, 17),
        (59, 8),
        (60, 16),
        (80, 24),
        (125, 36),
    ] {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        for a in [
            Help, Switch, Query, Settings, Table, Blob, Paste, Plan, Filter, CsvTable,
        ] {
            s.ask(a);
            t.draw(|f| crate::tui::draw(f, &s, true, 0)).unwrap();
            s.cancel()
        }
    }
}
#[test]
fn rejectDoesNotDiscardEarlierEdits() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "first");
    s.ask(Insert);
    s.form.as_mut().unwrap().fields[0].1 = "1".into();
    s.submit();
    assert!(!s.error.is_empty());
    s.cancel();
    assert_eq!(s.pending(), 1);
    assert_eq!(display(&s.grid.rows[0][1]), "first");
    edit(&mut s, "second");
    s.history(false).unwrap();
    assert_eq!(display(&s.grid.rows[0][1]), "first");
    s.history(true).unwrap();
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db"), "second");
    assert_eq!(read(&d, "test.db.bak1"), "old")
}
#[test]
fn ignoreLegacyBackupManifest() {
    let (dir, mut s) = fixture();
    let path = dir.path().join("test.db");
    let legacy = dir.path().join("test.db.sbl-backups");
    let manifest = crate::backup::manifestPath(&path).unwrap();
    safe(&mut s);
    edit(&mut s, "first");
    check(&mut s);
    s.submit();
    ok(&s);
    assert!(!legacy.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    assert!(manifest.exists());
    std::fs::write(&legacy, b"ignored").unwrap();
    assert!(!crate::backup::browse(&path).unwrap()[0].1.is_empty());
    edit(&mut s, "second");
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(std::fs::read(&legacy).unwrap(), b"ignored");
    assert_eq!(read(&dir, "test.db.bak2"), "old");
    assert_eq!(crate::backup::browse(&path).unwrap().len(), 2);
}

#[test]
fn editedBackupBlocksSave() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "A");
    check(&mut s);
    s.submit();
    ok(&s);
    let backup = d.path().join("test.db.bak1");
    std::fs::write(&backup, b"externally replaced").unwrap();
    edit(&mut s, "B");
    check(&mut s);
    s.submit();
    assert!(s.error.contains("外部修改"));
    assert_eq!(read(&d, "test.db"), "A");
    assert_eq!(s.pending(), 1);
    assert_eq!(std::fs::read(&backup).unwrap(), b"externally replaced")
}
#[test]
fn fullModeProtectsTransaction() {
    let (d, mut s) = fixture();
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    s.ask(Write);
    s.form.as_mut().unwrap().fields[0].1 = "PRAGMA user_version = 32".into();
    s.submit();
    ok(&s);
    let getVersion = || {
        Connection::open(d.path().join("test.db"))
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(getVersion(), 0);
    s.ask(Switch);
    assert!(s.form.is_none());
    check(&mut s);
    assert_eq!(getVersion(), 0);
    s.submit();
    ok(&s);
    assert_eq!(getVersion(), 32);
    s.open(&d.path().join("test.db")).unwrap();
    assert_eq!(s.mode(), Mode::Read)
}
#[test]
fn browseBackupPreservesOriginal() {
    let (d, mut s) = fixture();
    safe(&mut s);
    for v in ["A", "B", "C"] {
        edit(&mut s, v);
        check(&mut s);
        s.submit();
        ok(&s);
    }
    edit(&mut s, "D");
    s.ask(BackupList);
    s.form.as_mut().unwrap().fields[0].1 = "3".into();
    s.submit();
    ok(&s);
    assert!(s.backupOnly() && s.hasOriginal() && s.unsaved());
    assert_eq!(display(&s.grid.rows[0][1]), "old");
    s.requestQuit();
    assert_eq!(s.form.as_ref().unwrap().action, Quit);
    s.cancel();
    assert!(s.open(&d.path().join("test.db")).is_err());
    s.ask(BackupList);
    ok(&s);
    assert_eq!(s.mode(), Mode::Safe);
    assert_eq!(s.pending(), 1);
    assert_eq!(display(&s.grid.rows[0][1]), "D");
    assert_eq!(read(&d, "test.db"), "C");
    assert_eq!(read(&d, "test.db.bak1"), "B");
    assert_eq!(read(&d, "test.db.bak3"), "old");
}
#[test]
fn backupIsAlwaysReadOnly() {
    let (d, mut s) = fixture();
    for name in ["a.sqlite.bak", "b.db.bak2", "c.BAK123"] {
        let path = d.path().join(name);
        std::fs::copy(d.path().join("test.db"), &path).unwrap();
        s.open(&path).unwrap();
        for mode in [Mode::Full, Mode::Safe] {
            assert!(s.db.as_mut().unwrap().switch(mode).is_err());
        }
        for a in [Switch, Write, Review, Insert, Fill, BackupList, Edit, Table] {
            s.ask(a);
            assert!(s.form.is_none());
        }
        s.ask(Query);
        s.submit();
        ok(&s);
        assert_eq!(s.grid.rows.len(), 2);
    }
}
#[test]
fn changedBackupCannotReplaceSession() {
    let (d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "A");
    check(&mut s);
    s.submit();
    ok(&s);
    s.ask(BackupList);
    ok(&s);
    std::fs::write(d.path().join("test.db.bak1"), b"bad").unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert!(!s.backupOnly());
    assert_eq!(read(&d, "test.db"), "A");
}
#[test]
fn manageTable() {
    let (_d, mut s) = fixture();
    safe(&mut s);
    s.ask(DropTable);
    assert!(s.form.is_none());
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    s.ask(Structure);
    s.form.as_mut().unwrap().fields[0].1 = "2".into();
    s.submit();
    ok(&s);
    let fields = &mut s.form.as_mut().unwrap().fields;
    fields[0].1 = "v".into();
    fields[1].1 = "hello".into();
    s.submit();
    ok(&s);
    assert_eq!(s.grid.columns[1].name, "hello");
    s.ask(DropColumn);
    s.form.as_mut().unwrap().fields[0].1 = "hello".into();
    s.submit();
    ok(&s);
    s.ask(RenameTable);
    s.form.as_mut().unwrap().fields[0].1 = "renamed".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(s.view.table, "renamed");
    assert_eq!(s.grid.columns.len(), 1)
}
#[test]
fn cancelQueryPreservesStagedRow() {
    let (_d, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "pending");
    s.ask(Query);
    s.form.as_mut().unwrap().fields[0].1 =
        "WITH RECURSIVE t(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM t) SELECT sum(x) FROM t"
            .into();
    s.submitInteractive();
    let start = std::time::Instant::now();
    while s.poll() {
        s.job.as_mut().unwrap().cancel();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(start.elapsed().as_secs() < 3)
    }
    assert!(s.error.contains("取消"));
    assert_eq!(s.pending(), 1);
    assert_eq!(display(&s.grid.rows[0][1]), "pending");
    s.cancel();
    s.ask(Query);
    s.form.as_mut().unwrap().fields[0].1 = "SELECT v FROM items".into();
    s.submitInteractive();
    while s.poll() {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    ok(&s);
    assert_eq!(display(&s.grid.rows[0][0]), "pending");
}
#[test]
fn unmanagedBackupsAreOnlyBrowsed() {
    let (d, mut s) = fixture();
    std::fs::copy(d.path().join("test.db"), d.path().join("test.db.bak")).unwrap();
    s.ask(BackupList);
    s.submit();
    ok(&s);
    assert!(s.backupOnly());
    s.ask(BackupList);
    ok(&s);
    assert!(!s.backupOnly());
    assert!(!d.path().join("test.db.sbl-backups").exists());
}
#[test]
fn bigQueueErrorsRollBackAllWrites() {
    let (d, mut s) = fixture();
    safe(&mut s);
    s.db.as_mut().unwrap().queued = true;
    edit(&mut s, "first");
    s.ask(Insert);
    s.form.as_mut().unwrap().fields[0].1 = "1".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(read(&d, "test.db"), "old");
    assert_eq!(s.pending(), 2);
    s.cancel();
    s.history(false).unwrap();
    s.ask(Delete);
    s.submit();
    ok(&s);
    assert_eq!(s.rowMark(0), "-");
    s.history(false).unwrap();
    assert_eq!(s.rowMark(0), "~");
}

#[test]
fn commitBeyondPageCache() {
    let (d, mut s) = fixture();
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    s.ask(Write);
    s.form.as_mut().unwrap().fields[0].1 = "UPDATE items SET v=zeroblob(3145728) WHERE id=1".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s);
    let db = Connection::open(d.path().join("test.db")).unwrap();
    let size: i64 = db
        .query_row("SELECT length(v) FROM items WHERE id=1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(size, 3145728);
    assert_eq!(read(&d, "test.db.bak1"), "old");
}

#[test]
fn scriptRollbackAndTrigger() {
    let (dir, mut s) = fixture();
    s.ask(Script);
    assert!(s.form.is_none());
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    edit(&mut s, "first");
    for bad in [
        "COMMIT",
        "SELECT 1",
        "ATTACH ':memory:' AS other",
        "INSERT INTO items VALUES (1,'dup')",
    ] {
        s.ask(Script);
        s.form.as_mut().unwrap().fields[0].1 = format!("UPDATE items SET v='temporary'; {bad};");
        s.submit();
        assert!(!s.error.is_empty(), "{bad}");
        s.cancel();
        assert_eq!(s.pending(), 1);
    }
    s.ask(Script);
    s.form.as_mut().unwrap().fields[0].1="CREATE TABLE log(v TEXT); CREATE TRIGGER record AFTER UPDATE ON items BEGIN INSERT INTO log VALUES('a;b'); END; UPDATE items SET v=v||'!' WHERE id=1;".into();
    s.submit();
    ok(&s);
    assert_eq!(s.pending(), 2);
    s.history(false).unwrap();
    assert_eq!(s.pending(), 1);
    s.history(true).unwrap();
    check(&mut s);
    assert_eq!(read(&dir, "test.db"), "old");
    s.submit();
    ok(&s);
    assert_eq!(read(&dir, "test.db.bak1"), "old");
    assert_eq!(read(&dir, "test.db"), "first!");
    let c = Connection::open(dir.path().join("test.db")).unwrap();
    assert_eq!(
        c.query_row("SELECT v FROM log", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "a;b"
    );
}

#[test]
fn sqlEditorAndPlan() {
    let (_d, mut s) = fixture();
    assert_eq!(crate::sql::indent("  SELECT"), "      ");
    for a in [Query, Plan] {
        s.ask(a);
        s.form.as_mut().unwrap().fields[0].1 = "SELECT '标题',\n   FROM items".into();
        s.submit();
        assert!(s.error.contains("第 2 行，第 4 列"), "{}", s.error);
        s.cancel();
    }
    s.ask(Plan);
    s.form.as_mut().unwrap().fields[0].1 = "SELECT * FROM items".into();
    s.submit();
    ok(&s);
    assert!(!s.grid.rows.is_empty());
    assert_eq!(s.grid.columns[3].name, "detail");
}

#[test]
fn batchRollbackAndCopy() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("matrix.db");
    Connection::open(&p).unwrap().execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,v TEXT,n INTEGER CHECK(n>=0),g AS (n+1));INSERT INTO items VALUES(1,'a',1),(2,'b',2)").unwrap();
    let mut s = Session::new(Some(p));
    s.col = 1;
    s.anchor = Some((0, 1));
    s.row = 1;
    s.col = 2;
    s.copyCells().unwrap();
    assert_eq!(s.clipboard, "a\t1\nb\t2");
    assert!(s.matrixChange("x", true).is_err());
    safe(&mut s);
    assert!(s.matrixChange("1", false).is_err());
    s.ask(Paste);
    s.form.as_mut().unwrap().fields[0].1 = "x\t3\ny\t-4".into();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(s.pending(), 0);
    s.form.as_mut().unwrap().fields[0].1 = "text:001\t3\n\"a\tb\"\t4".into();
    s.submit();
    ok(&s);
    assert_eq!(s.pending(), 1);
    assert_eq!(display(&s.grid.rows[1][1]), "a\tb");
    s.history(false).unwrap();
    assert_eq!(display(&s.grid.rows[0][1]), "a");
    s.history(true).unwrap();
    check(&mut s);
    assert_eq!(read(&dir, "matrix.db"), "a");
    s.submit();
    ok(&s);
    assert_eq!(read(&dir, "matrix.db"), "001");
    s.row = 0;
    for col in [0, 3] {
        s.col = col;
        assert!(s.matrixChange("42", true).is_err());
    }
}

#[test]
fn queuedFill() {
    let (d, mut s) = fixture();
    s.db.as_mut().unwrap().queued = true;
    safe(&mut s);
    s.anchor = Some((0, 1));
    s.row = 1;
    s.col = 1;
    s.ask(Fill);
    s.form.as_mut().unwrap().fields[0].1 = "both".into();
    s.submit();
    ok(&s);
    assert!(s.grid.rows.iter().all(|r| display(&r[1]) == "both"));
    check(&mut s);
    assert_eq!(read(&d, "test.db"), "old");
    s.submit();
    ok(&s);
    assert_eq!(read(&d, "test.db"), "both");
}

#[test]
fn blobRoundTrip() {
    let (d, mut s) = fixture();
    let bytes: Vec<_> = (0..=255u8).cycle().take(70000).collect();
    let input = d.path().join("input.bin");
    let output = d.path().join("file.bin");
    std::fs::write(&input, &bytes).unwrap();
    s.col = 1;
    safe(&mut s);
    s.ask(Blob);
    s.form.as_mut().unwrap().fields[0].1 = input.display().to_string();
    s.submit();
    ok(&s);
    check(&mut s);
    assert_eq!(read(&d, "test.db"), "old");
    s.submit();
    ok(&s);
    drop(s);
    let mut s = Session::new(Some(d.path().join("test.db")));
    s.col = 1;
    s.ask(Blob);
    ok(&s);
    let f = s.form.as_mut().unwrap();
    assert_eq!(f.choices.len(), 1);
    f.blobPage(true, 16);
    assert!(f.note.contains("000000A0"));
    f.resizeBlob(100, 16);
    assert!(f.note.contains("第 1 / 44 页"));
    f.blobPage(true, 16);
    assert!(f.note.contains("00000640"));
    s.submit();
    ok(&s);
    for path in [
        &input,
        &d.path().join("test.db-wal"),
        &d.path().join("test.db.bak2"),
    ] {
        s.form.as_mut().unwrap().fields[0].1 = path.display().to_string();
        s.submit();
        assert!(!s.error.is_empty());
    }
    s.form.as_mut().unwrap().fields[0].1 = output.display().to_string();
    s.submit();
    ok(&s);
    assert!(!output.exists());
    s.submit();
    ok(&s);
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
    assert!(crate::editing::export(&output, b"collision").is_err());
}

#[test]
fn tableDesigner() {
    let (d, mut s) = fixture();
    safe(&mut s);
    s.ask(Table);
    let f = s.form.as_mut().unwrap();
    f.fields[0].1 = "songs".into();
    for name in ["title", "year", "discard"] {
        f.designerColumn(true);
        f.fields[f.focus].1 = name.into();
    }
    f.designerColumn(false);
    f.fields[6].1 = "INTEGER NOT NULL".into();
    s.submit();
    assert!(!s.error.is_empty());
    s.form.as_mut().unwrap().fields[6].1 = "INTEGER".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s);
    let c = Connection::open(d.path().join("test.db")).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT group_concat(name||' '||type) FROM pragma_table_info('songs')",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "id INTEGER,title TEXT,year INTEGER"
    );
}

#[test]
fn csvPreviewAndAtomicInsert() {
    let (d, mut s) = fixture();
    let input = d.path().join("rows.csv");
    std::fs::write(
        &input,
        "\u{feff}id,v\r\n3,\"a,\"\"b\"\"\nnext\"\r\n4,text:001\r\n",
    )
    .unwrap();
    s.ask(CsvImport);
    assert!(s.form.is_none());
    safe(&mut s);
    s.ask(CsvImport);
    s.form.as_mut().unwrap().fields[0].1 = input.display().to_string();
    s.submit();
    ok(&s);
    assert_eq!(s.pending(), 0);
    assert_eq!(s.form.as_ref().unwrap().action, CsvPreview);
    std::fs::write(&input, "id,v\n5,c\n1,fail").unwrap();
    s.submit();
    ok(&s);
    assert_eq!(s.pending(), 1);
    assert_eq!(display(&s.grid.rows[2][1]), "a,\"b\"\nnext");
    assert_eq!(display(&s.grid.rows[3][1]), "001");
    s.ask(CsvImport);
    s.form.as_mut().unwrap().fields[0].1 = input.display().to_string();
    s.submit();
    s.submit();
    assert!(!s.error.is_empty());
    s.cancel();
    assert_eq!(s.pending(), 1);
    let output = d.path().join("out.csv");
    s.ask(CsvExport);
    s.form.as_mut().unwrap().fields[0].1 = output.display().to_string();
    s.submit();
    ok(&s);
    assert!(!output.exists());
    s.submit();
    ok(&s);
    let data = std::fs::read(output).unwrap();
    assert_eq!(
        crate::csv::import("items", &s.grid, &data)
            .unwrap()
            .parts
            .len(),
        4
    );
    assert!(crate::csv::import("items", &s.grid, b"v,v\n1,2").is_err());
    assert!(crate::csv::import("items", &s.grid, b"bad\n1").is_err());
    check(&mut s);
    s.submit();
    ok(&s);
    assert_eq!(s.grid.rows.len(), 4);
}

#[test]
fn sortedIntegerKeyPages() {
    let dir = tempfile::tempdir().unwrap();
    for (i, key) in [
        "INTEGER PRIMARY KEY",
        "INTEGER PRIMARY KEY DESC",
        "INT PRIMARY KEY",
    ]
    .iter()
    .enumerate()
    {
        let p = dir.path().join(format!("sort{i}.db"));
        Connection::open(&p).unwrap().execute_batch(&format!("CREATE TABLE t(id {key});WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<120) INSERT INTO t SELECT 121-x FROM n")).unwrap();
        let mut s = Session::new(Some(p));
        for desc in [false, true] {
            s.sort(0).unwrap();
            assert_eq!(s.grid.rowidOrder, i == 0);
            let first = s.grid.rows.clone();
            s.page(true).unwrap();
            assert_eq!(display(&s.grid.rows[0][0]), if desc { "70" } else { "51" });
            s.page(true).unwrap();
            assert_eq!(s.grid.rows.len(), 20);
            s.page(false).unwrap();
            s.page(false).unwrap();
            assert_eq!(first, s.grid.rows);
        }
    }
}

#[test]
fn structureForms() {
    let (_d, mut s) = fixture();
    safe(&mut s);
    s.ask(Column);
    assert_eq!(s.form.as_ref().unwrap().fields.len(), 2);
    s.cancel();
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    s.ask(Column);
    let f = s.form.as_mut().unwrap();
    f.fields[0].1 = "parent".into();
    f.fields[1].1 = "INTEGER".into();
    f.fields[2].1 = "items".into();
    s.submit();
    ok(&s);
    s.col = 1;
    s.ask(Index);
    let f = s.form.as_mut().unwrap();
    f.fields[0].1 = "idx_v".into();
    f.fields[1].1 = "parent".into();
    f.fields[2].1 = "1".into();
    s.submit();
    ok(&s);
    check(&mut s);
    s.submit();
    ok(&s);
    s.ask(Structure);
    ok(&s);
    let note = &s.form.as_ref().unwrap().note;
    assert!(
        note.contains("parent → items.主键") && note.contains("idx_v  UNIQUE"),
        "{note}"
    );
}

#[test]
fn completeSql() {
    let (_d, s) = fixture();
    let suggest = |text| crate::sql::suggestions(text, &s.objects, &s.grid.columns).1;
    assert!(suggest("SELECT * FROM it").contains(&"\"items\"".into()));
    assert!(suggest("SELECT v").contains(&"\"v\"".into()));
    assert!(suggest("sel").contains(&"SELECT".into()));
    assert!(suggest("-- sel").is_empty() && suggest("SELECT 'it").is_empty());
}

#[test]
fn advancedFilterAndSort() {
    let (dir, mut s) = fixture();
    Connection::open(dir.path().join("test.db")).unwrap().execute_batch("ALTER TABLE items ADD COLUMN \"a,b\" REAL; WITH RECURSIVE t(n) AS (VALUES(3) UNION ALL SELECT n+1 FROM t WHERE n<130) INSERT INTO items SELECT n,'O''Neil',n%2 FROM t").unwrap();
    s.refresh().unwrap();
    s.ask(Filter);
    let fields = &mut s.form.as_mut().unwrap().fields;
    fields[0].1 = "neil".into();
    fields[1].1 =
        "(v = 'O''Neil' OR v IS NULL) AND id BETWEEN 5 AND 120 AND \"a,b\" >= -0.5".into();
    fields[2].1 = "\"a,b\" ASC, id DESC".into();
    s.submit();
    ok(&s);
    assert!(!s.grid.rowidOrder);
    let mut ids = vec![];
    loop {
        ids.extend(
            s.grid
                .rows
                .iter()
                .map(|r| display(&r[0]).parse::<i32>().unwrap()),
        );
        if !s.grid.more {
            break;
        }
        s.page(true).unwrap();
    }
    let mut expected = (5..=120).collect::<Vec<_>>();
    expected.sort_by_key(|n| (n % 2, -n));
    assert_eq!(ids, expected);
    s.page(false).unwrap();
    assert_eq!(display(&s.grid.rows[0][0]), expected[50].to_string());
    for (condition, sort) in [
        ("id=3; DELETE FROM items", ""),
        ("id IN (SELECT id FROM items)", ""),
        ("missing IS NULL", ""),
        ("id=1) OR (1", ""),
        ("", "id, id DESC"),
        ("", "v;DROP TABLE items"),
    ] {
        s.ask(Filter);
        let fields = &mut s.form.as_mut().unwrap().fields;
        fields[1].1 = condition.into();
        fields[2].1 = sort.into();
        s.submit();
        assert!(!s.error.is_empty() && s.form.is_some());
        assert_eq!(s.view.page, 1);
        s.cancel();
    }
    s.ask(Filter);
    for (_, value) in &mut s.form.as_mut().unwrap().fields {
        value.clear();
    }
    s.form.as_mut().unwrap().fields[1].1 = "v IS NOT NULL".into();
    s.submit();
    ok(&s);
    s.page(true).unwrap();
    assert_eq!(display(&s.grid.rows[0][0]), "51");
}

#[test]
fn streamScopesAndConfirmation() {
    let (dir, mut s) = fixture();
    safe(&mut s);
    edit(&mut s, "新,\"值\"\n");
    s.ask(Filter);
    let fields = &mut s.form.as_mut().unwrap().fields;
    fields[1].1 = "id IN (1)".into();
    fields[2].1 = "v DESC, id ASC".into();
    s.submit();
    ok(&s);
    for (range, source, want) in [
        ("1", "1", "id,v\r\n1,old\r\n2,more\r\n"),
        ("2", "1", "id,v\r\n1,old\r\n"),
        ("2", "2", "id,v\r\n1,\"新,\"\"值\"\"\n\"\r\n"),
        ("1", "2", "id,v\r\n1,\"新,\"\"值\"\"\n\"\r\n2,more\r\n"),
    ] {
        let p = dir.path().join(format!("out{range}{source}.csv"));
        s.ask(CsvTable);
        let fields = &mut s.form.as_mut().unwrap().fields;
        fields[0].1 = p.display().to_string();
        fields[1].1 = range.into();
        fields[2].1 = source.into();
        s.submit();
        ok(&s);
        assert!(!p.exists());
        assert_eq!(s.form.as_ref().unwrap().action, ExportConfirm);
        s.submit();
        ok(&s);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), want);
        assert_eq!(s.pending(), 1);
    }
    assert_eq!(read(&dir, "test.db"), "old");
}

#[test]
fn streamLargeValuesAndErrors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE t(i INTEGER PRIMARY KEY,b BLOB,v TEXT); WITH RECURSIVE t1(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM t1 WHERE i<70) INSERT INTO t SELECT i,zeroblob(66000),'001' FROM t1").unwrap();
    let s = Session::new(Some(path));
    let dest = dir.path().canonicalize().unwrap().join("all.csv");
    let export = |p: &std::path::Path| {
        crate::csv::stream(
            s.db.as_ref().unwrap(),
            &s.view,
            crate::csv::Scope {
                filtered: false,
                preview: false,
            },
            p,
        )
    };
    assert_eq!(export(&dest).unwrap(), 70);
    let bytes = std::fs::read(&dest).unwrap();
    assert!(
        bytes.len() > 8 * 1024 * 1024
            && bytes.starts_with(b"i,b,v\r\n1,hex:00")
            && bytes.ends_with(b",text:001\r\n")
    );
    assert!(export(&dest).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    db.execute_batch("INSERT INTO t VALUES(71,NULL,CAST(x'ff' AS TEXT))")
        .unwrap();
    let bad = dir.path().canonicalize().unwrap().join("bad.csv");
    assert!(export(&bad).is_err());
    assert!(!bad.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn sqlFormatting() {
    let sql = "select '甲,;''乙',X'AB',\"order by\" from (select 1 as \"order by\") where 1=1 -- from here\n and 2 > 1; select /* x; */ 3";
    let formatted = crate::sql::formatSql(sql).unwrap();
    assert!(formatted.contains("\nfrom (\n    select"));
    assert!(formatted.contains("-- from here\nand"));
    assert!(formatted.contains(";\nselect /* x; */ 3"));
    assert_eq!(crate::sql::formatSql(&formatted).unwrap(), formatted);
    Connection::open_in_memory()
        .unwrap()
        .execute_batch(&formatted)
        .unwrap();
    assert!(crate::sql::formatSql(&"x".repeat(262145)).is_err());
}

#[test]
fn queueExportRequiresExplicitDiskSource() {
    let (dir, mut s) = fixture();
    safe(&mut s);
    s.db.as_mut().unwrap().queued = true;
    edit(&mut s, "queued");
    s.ask(CsvTable);
    let out = dir.path().join("test.csv");
    let fields = &mut s.form.as_mut().unwrap().fields;
    fields[0].1 = out.display().to_string();
    fields[2].1 = "2".into();
    s.submit();
    assert!(s.error.contains("尚未执行"));
    assert!(!out.exists());
    s.form.as_mut().unwrap().fields[2].1 = "1".into();
    s.submit();
    ok(&s);
    std::fs::write(&out, b"keep").unwrap();
    s.submit();
    assert!(!s.error.is_empty());
    assert_eq!(std::fs::read(&out).unwrap(), b"keep");
    assert_eq!(s.pending(), 1);
    assert_eq!(read(&dir, "test.db"), "old");
}

#[test]
fn csvStreamMatchesPage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE t(\"a,b\",b,c,d,e,f,g,h); INSERT INTO t VALUES(NULL,'NULL','001',x'0102fe',1.5,5,'text:a,b','');").unwrap();
    let s = Session::new(Some(path));
    let dest = crate::backup::newTarget(&dir.path().join("table.csv")).unwrap();
    for n in [1, 0] {
        assert_eq!(
            crate::csv::stream(
                s.db.as_ref().unwrap(),
                &s.view,
                crate::csv::Scope {
                    filtered: false,
                    preview: false
                },
                &dest
            )
            .unwrap(),
            n
        );
        let bytes = std::fs::read(&dest).unwrap();
        if n == 1 {
            assert_eq!(bytes, crate::csv::page(&s.grid).unwrap());
        } else {
            assert_eq!(bytes, b"\"a,b\",b,c,d,e,f,g,h\r\n");
        }
        std::fs::remove_file(&dest).unwrap();
        db.execute_batch("DELETE FROM t").unwrap();
    }
}

fn dropFixture(sql: &str) -> (TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    Connection::open(&path).unwrap().execute_batch(sql).unwrap();
    let mut s = Session::new(Some(path));
    ok(&s);
    s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
    s.col = 1;
    (dir, s)
}

#[test]
fn dropColumnWithConstraints() -> anyhow::Result<()> {
    let (dir, mut s) = dropFixture(
        "CREATE TABLE messages(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        userName TEXT NOT NULL CHECK(length(trim(userName))>0),
        clientMessageId TEXT NOT NULL, roomId INTEGER, replyToId INTEGER,
        content TEXT DEFAULT 'userName,)',
        UNIQUE(userName,clientMessageId), UNIQUE(roomId,id),
        FOREIGN KEY(roomId,replyToId) REFERENCES messages(roomId,id),
        CONSTRAINT valid CHECK(userName <> content),
        CHECK(replyToId IS NULL OR replyToId < id)
    ) STRICT;
    CREATE INDEX byDay ON messages(roomId,substr(content,1,10),id);
    CREATE INDEX byName ON messages(lower(userName)) WHERE roomId>0;
    INSERT INTO messages VALUES(1,'a','x',1,NULL,'hello'),(4,'b','x',1,1,'world');
    UPDATE sqlite_sequence SET seq=99;",
    );
    s.view.condition = "userName = 'a'".into();
    s.view.sort = vec![("userName".into(), true), ("id".into(), false)];
    s.ask(DropColumn);
    s.submit();
    ok(&s);
    let f = s.form.as_ref().unwrap();
    assert_eq!(f.action, DropDependencies);
    for key in [
        "UNIQUE(userName,clientMessageId)",
        "CONSTRAINT valid",
        "byName",
    ] {
        assert!(f.note.contains(key));
    }
    assert!(!f.note.contains("byDay"));
    s.cancel();
    assert_eq!(s.pending(), 0);
    s.ask(DropColumn);
    s.submit();
    s.submit();
    ok(&s);
    assert_eq!(s.pending(), 1);
    assert!(s.view.condition.is_empty());
    assert_eq!(s.view.sort, vec![("id".into(), false)]);
    assert_eq!(s.grid.rows.len(), 2);
    assert_eq!(s.grid.columns.len(), 5);
    s.history(false)?;
    assert_eq!(s.grid.columns.len(), 6);
    s.history(true)?;
    let path = dir.path().join("test.db");
    Connection::open(&path)?.prepare("SELECT userName FROM messages")?;
    check(&mut s);
    s.submit();
    ok(&s);
    drop(s);
    Connection::open(dir.path().join("test.db.bak1"))?.prepare("SELECT userName FROM messages")?;
    let db = Connection::open(path)?;
    crate::safety::foreignKeys(&db)?;
    assert!(db.prepare("SELECT userName FROM messages").is_err());
    db.prepare("SELECT * FROM messages INDEXED BY byDay")?;
    assert!(
        db.prepare("SELECT * FROM messages INDEXED BY byName")
            .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT content FROM messages WHERE id=4 AND replyToId=1",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "world"
    );
    assert_eq!(
        db.query_row(
            "INSERT INTO messages(clientMessageId) VALUES('x') RETURNING id",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        100
    );
    assert!(
        db.execute(
            "INSERT INTO messages(clientMessageId,replyToId) VALUES('x',999)",
            []
        )
        .is_err()
    );
    assert!(
        db.execute(
            "INSERT INTO messages(clientMessageId,roomId) VALUES('x','bad')",
            []
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn dropColumnBlocksDependencies() {
    for (sql, reason) in [
        ("CREATE TABLE a(id, v, gen AS (v+1))", "其他列"),
        (
            "CREATE TABLE a(id, v UNIQUE); CREATE TABLE b(f REFERENCES a(v))",
            "外键",
        ),
        (
            "CREATE TABLE a(id, v UNIQUE); CREATE TRIGGER audit AFTER DELETE ON a BEGIN SELECT old.v; END",
            "audit",
        ),
        (
            "CREATE TABLE a(id, v); CREATE VIEW listed AS SELECT v FROM a",
            "listed",
        ),
        ("CREATE TABLE a(id, v PRIMARY KEY)", "主键"),
    ] {
        let (_dir, mut s) = dropFixture(sql);
        s.ask(DropColumn);
        s.submit();
        assert!(s.error.contains(reason), "{}", s.error);
        assert_eq!(s.pending(), 0);
    }
}

#[test]
fn dropColumnWithPartialIndex() -> anyhow::Result<()> {
    let (_dir, mut s) = dropFixture(
        "CREATE TABLE a(id,v);CREATE INDEX partial ON a(id) WHERE v IS NOT NULL; INSERT INTO a(rowid,id,v) VALUES(42,3,5)",
    );
    s.tab(true)?;
    s.row = 1;
    s.ask(DropColumn);
    assert_eq!(s.form.as_ref().unwrap().fields[0].1, "v");
    s.submit();
    ok(&s);
    assert!(s.form.as_ref().unwrap().note.contains("partial"));
    s.submit();
    ok(&s);
    s.tab(false)?;
    assert_eq!(s.grid.columns.len(), 1);
    assert_eq!(display(&s.grid.keys[0][0]), "42");
    Ok(())
}

#[test]
fn pageSizesAndTotals() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE t(id INTEGER PRIMARY KEY);
         WITH RECURSIVE nums(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM nums WHERE n<103)
         INSERT INTO t SELECT n FROM nums;",
        )
        .unwrap();
    let mut s = Session::new(Some(path));
    assert_eq!(s.pageLabel(), "第 1 / 3 页");
    s.page(true).unwrap();
    s.row = 45;
    for n in [10, 20, 50, 100] {
        s.resizePage(n).unwrap();
        assert_eq!(display(&s.grid.rows[s.row][0]), "96");
        assert_eq!(s.grid.rows.len(), n);
        s.page(true).unwrap();
        assert_eq!(s.grid.rows.len(), 3);
        assert!(!s.grid.more);
        s.page(false).unwrap();
        s.row = n - 5;
    }
    s.resizePage(10).unwrap();
    s.ask(Filter);
    s.form.as_mut().unwrap().fields[1].1 = "id<=20".into();
    s.submit();
    ok(&s);
    assert_eq!(s.pageLabel(), "第 1 / 2 页");
    s.page(true).unwrap();
    assert_eq!(s.pageLabel(), "第 2 / 2 页");
    s.ask(Query);
    s.form.as_mut().unwrap().fields[0].1 = "SELECT id FROM t LIMIT 23;".into();
    s.submit();
    ok(&s);
    s.queryDraft = Some("SELECT 1".into());
    s.page(true).unwrap();
    assert_eq!(s.pageLabel(), "第 2 / 3 页");
    assert_eq!(s.queryDraft.as_deref(), Some("SELECT 1"));
    s.tab(true).unwrap();
    assert_eq!(s.grid.total, 1);
    assert!(s.queryDraft.is_none());
    for action in [Help, Inspect, Structure] {
        s.ask(action);
        assert_eq!(s.form.as_ref().unwrap().accept(), "关闭");
        s.cancel();
    }
}

fn runQuery(s: &mut Session, sql: &str) {
    s.ask(Query);
    s.form.as_mut().unwrap().fields[0].1 = sql.to_owned();
    s.submit();
    ok(s);
}

#[test]
fn queryFocusFollowsJoinedSourceAndAlias() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("focus.db");
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE a(id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO a VALUES(1,'a');
         CREATE TABLE b(id INTEGER PRIMARY KEY, name TEXT, owner INTEGER);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<63)
         INSERT INTO b SELECT i*3-30, 'same', 1 FROM n;",
    )?;
    let mut s = Session::new(Some(path));
    s.resizePage(10)?;
    assert_eq!(s.view.table, "a");
    runQuery(
        &mut s,
        "SELECT a.name, b.id AS key, b.name AS label FROM a JOIN b ON a.id=b.owner ORDER BY b.id DESC",
    );
    s.page(true)?;
    s.row = 1;
    s.col = 2;
    let id = s.grid.rows[s.row][1].clone();
    s.closeQuery()?;
    assert_eq!(s.view.table, "b");
    assert_eq!((s.view.page, s.row, s.col), (5, 1, 1));
    assert_eq!(s.grid.rows[s.row][0], id);
    assert_eq!(s.view.size(), 10);
    assert!(s.message.is_empty());
    Ok(())
}

#[test]
fn queryFocusRestoresOriginalCellOnAmbiguity() -> anyhow::Result<()> {
    let (_dir, mut s) = fixture();
    s.ask(Filter);
    s.form.as_mut().unwrap().fields[1].1 = "id=2".into();
    s.submit();
    ok(&s);
    s.col = 1;
    s.rememberQueryStart();
    runQuery(&mut s, "SELECT id FROM items WHERE id=1");
    runQuery(&mut s, "SELECT count(*) AS v FROM items");
    s.closeQuery()?;
    assert!(s.view.condition.is_empty());
    assert_eq!((s.row, s.col), (1, 1));
    assert!(s.message.contains("无法定位"));
    for sql in [
        "SELECT upper(v) AS v FROM items",
        "SELECT v FROM items WHERE 0",
        "SELECT v FROM items WHERE 0 UNION ALL SELECT 'old'",
    ] {
        runQuery(&mut s, sql);
        s.closeQuery()?;
        assert_eq!((s.row, s.col), (1, 1));
        assert!(s.message.contains("无法定位"));
    }
    Ok(())
}

#[test]
fn queryFocusHandlesCompositeKeysAndDuplicateProjection() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("composite.db");
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE t(a TEXT,b INT,v TEXT,PRIMARY KEY(a,b DESC)) WITHOUT ROWID;
         INSERT INTO t VALUES('x',1,NULL),('x',2,NULL),('y',3,'ok');
         CREATE INDEX byValue ON t(v);",
    )?;
    let mut s = Session::new(Some(path));
    s.row = 2;
    s.col = 1;
    runQuery(&mut s, "SELECT v FROM t WHERE a='x' LIMIT 1");
    s.closeQuery()?;
    assert_eq!((s.row, s.col), (2, 1));
    assert!(s.message.contains("无法定位"));
    runQuery(&mut s, "SELECT v AS result,b,a FROM t WHERE a='x' AND b=1");
    s.closeQuery()?;
    assert_eq!(s.col, 2);
    assert_eq!(display(&s.grid.rows[s.row][1]), "1");
    assert!(s.message.is_empty());
    Ok(())
}
