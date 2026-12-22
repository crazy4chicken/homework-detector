use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

/// SQLite application id identifying databases owned by this server.
const APPLICATION_ID: i32 = 0x4857_4453;
/// Schema version stored in SQLite's user_version header field.
const SCHEMA_VERSION: i32 = 1;

const AUDIT_SCHEMA: &str = "
CREATE TABLE audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event TEXT NOT NULL,
    request_id TEXT NOT NULL,
    principal_id TEXT,
    run_id TEXT,
    at INTEGER NOT NULL,
    error_code TEXT,
    stage TEXT,
    cause TEXT
);
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
CREATE TRIGGER audit_no_replace BEFORE INSERT ON audit
WHEN NEW.id IS NOT NULL AND EXISTS (SELECT 1 FROM audit WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
";

/// Shared storage handle for the trusted local server database.
pub struct Store {
    pub(crate) conn: Connection,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInput,
    TokenExists,
    TokenNotFound,
    Storage,
    Denied(crate::policy::Rejection),
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Error::Storage
    }
}

impl Store {
    /// Create a new database with the full schema, or open an existing database
    /// only when it already carries this server's identity and schema version.
    ///
    /// `:memory:` creates a fresh in-memory database for tests. A new database
    /// is initialized in a unique staging file in the same directory and then
    /// published without replacing an existing path; existing databases are
    /// never modified by this function.
    pub fn create(path: &Path) -> Result<Self, Error> {
        if path == Path::new(":memory:") {
            let mut conn = open_connection(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            bootstrap(&mut conn)?;
            return Ok(Self { conn });
        }

        match std::fs::symlink_metadata(path) {
            Ok(_) => {
                let conn = open_existing(path)?;
                return Ok(Self { conn });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::Storage),
        }

        let (staging, mut conn) = stage_database(path)?;
        bootstrap(&mut conn)?;
        drop(conn);
        publish_staged(&staging, path)?;
        drop(staging);
        let conn = open_existing(path)?;
        Ok(Self { conn })
    }

    /// Open an existing database without creating, migrating, or otherwise
    /// modifying it. The database must carry this server's identity and schema
    /// version.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Ok(Self {
            conn: open_existing(path)?,
        })
    }
}

static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);

/// Owns a unique staging path so cleanup only ever removes the staging file
/// created by this process, never the published target.
struct StagingFile {
    path: PathBuf,
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn stage_database(target: &Path) -> Result<(StagingFile, Connection), Error> {
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    for _ in 0..64 {
        let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".homework-server-staging-{}-{sequence}",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                drop(file);
                let staging = StagingFile { path };
                let conn = open_connection(
                    &staging.path,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                return Ok((staging, conn));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Error::Storage),
        }
    }
    Err(Error::Storage)
}

/// Publish the initialized staging file under `target` only if no path exists
/// there yet. An existing path is left untouched for the caller to validate.
fn publish_staged(staging: &StagingFile, target: &Path) -> Result<(), Error> {
    match std::fs::hard_link(&staging.path, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(Error::Storage),
    }
}

fn open_connection(path: &Path, flags: OpenFlags) -> Result<Connection, Error> {
    Ok(Connection::open_with_flags(path, flags)?)
}

fn open_existing(path: &Path) -> Result<Connection, Error> {
    // Deliberately excludes SQLITE_OPEN_CREATE and SQLITE_OPEN_URI so an
    // absent path fails and URI-looking filenames are ordinary paths.
    let conn = open_connection(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    validate_existing(&conn)?;
    Ok(conn)
}

fn validate_existing(conn: &Connection) -> Result<(), Error> {
    let application_id: i32 = conn.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let schema_version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if application_id != APPLICATION_ID || schema_version != SCHEMA_VERSION {
        return Err(Error::Storage);
    }
    let has_audit: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'audit')",
        [],
        |row| row.get(0),
    )?;
    if has_audit != 1 {
        return Err(Error::Storage);
    }
    Ok(())
}

fn bootstrap(conn: &mut Connection) -> Result<(), Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    crate::identity::init(&tx)?;
    crate::queue::init(&tx)?;
    tx.execute_batch(AUDIT_SCHEMA)?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

/// Append an audit record. Callers pass the immediate transaction that also
/// performs the described state change so both commit or roll back together.
pub(crate) fn audit(
    tx: &Transaction<'_>,
    event: &'static str,
    request_id: &str,
    principal: Option<&str>,
    run_id: Option<&str>,
    at: i64,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, at, error_code, stage, cause) \
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL)",
        rusqlite::params![event, request_id, principal, run_id, at],
    )?;
    Ok(())
}

/// Append the correlated audit record for a run interrupted on restart,
/// including the persisted failure's request ID and redacted error tuple.
pub(crate) fn audit_interrupted(
    tx: &Transaction<'_>,
    run_id: &str,
    at: i64,
    failure: &crate::queue::RunFailure,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, at, error_code, stage, cause) \
         VALUES ('run_interrupted', ?1, NULL, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            failure.request_id,
            run_id,
            at,
            failure.code,
            failure.stage,
            failure.cause,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT_DB: AtomicU64 = AtomicU64::new(0);

    struct TempDb {
        path: PathBuf,
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-foundation-dir-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    impl TempDb {
        fn new() -> Self {
            let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-foundation-{}-{id}.sqlite",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            Self { path }
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM audit", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn memory_store_bootstraps_audit_table() {
        let store = Store::create(Path::new(":memory:")).unwrap();
        assert_eq!(count(&store), 0);
    }

    #[test]
    fn audit_is_append_only_and_ordered() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit(&tx, "first", "req-1", Some("alice"), Some("run-1"), 100).unwrap();
        audit(&tx, "second", "req-2", None, None, 200).unwrap();
        tx.commit().unwrap();

        let rows: Vec<(
            i64,
            String,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = store
            .conn
            .prepare(
                "SELECT id, event, principal_id, run_id, at, error_code, stage, cause \
                 FROM audit ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    1,
                    "first".to_owned(),
                    Some("alice".to_owned()),
                    Some("run-1".to_owned()),
                    100,
                    None,
                    None,
                    None
                ),
                (2, "second".to_owned(), None, None, 200, None, None, None),
            ]
        );

        assert!(
            store
                .conn
                .execute("UPDATE audit SET event = 'changed' WHERE id = 1", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute("DELETE FROM audit WHERE id = 1", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO audit (id, event, request_id, at) \
                 VALUES (1, 'replaced', 'req-replace', 300)",
                    [],
                )
                .is_err()
        );
        assert_eq!(count(&store), 2);
    }

    #[test]
    fn audit_rolls_back_with_transaction() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit(&tx, "rolled_back", "req-rollback", Some("alice"), None, 100).unwrap();
            assert_eq!(
                tx.query_row("SELECT COUNT(*) FROM audit", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            tx.rollback().unwrap();
        }
        assert_eq!(count(&store), 0);

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit(
            &tx,
            "committed",
            "req-commit",
            Some("bob"),
            Some("run-2"),
            200,
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(count(&store), 1);
    }

    #[test]
    fn audit_interrupted_records_failure_tuple_and_rolls_back() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let failure = crate::queue::RunFailure {
            code: "internal_error".to_owned(),
            stage: "execution".to_owned(),
            cause: "worker_interrupted".to_owned(),
            invariant: None,
            retryable: false,
            request_id: "req-interrupted".to_owned(),
            at: 777,
        };
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit_interrupted(&tx, "run-interrupted", 700, &failure).unwrap();
            assert_eq!(
                tx.query_row("SELECT COUNT(*) FROM audit", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            tx.rollback().unwrap();
        }
        assert_eq!(count(&store), 0);

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit_interrupted(&tx, "run-interrupted", 700, &failure).unwrap();
        tx.commit().unwrap();

        let row: (
            String,
            String,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = store
            .conn
            .query_row(
                "SELECT event, request_id, principal_id, run_id, at, error_code, stage, cause \
                 FROM audit",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "run_interrupted".to_owned(),
                "req-interrupted".to_owned(),
                None,
                Some("run-interrupted".to_owned()),
                700,
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("worker_interrupted".to_owned()),
            )
        );
    }

    #[test]
    fn file_store_create_round_trips_through_open() {
        let db = TempDb::new();
        {
            let mut store = Store::create(&db.path).unwrap();
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit(&tx, "created", "req-create", None, None, 1).unwrap();
            tx.commit().unwrap();
        }

        let reopened = Store::open(&db.path).unwrap();
        assert_eq!(count(&reopened), 1);
        let recreated = Store::create(&db.path).unwrap();
        assert_eq!(count(&recreated), 1);
    }

    #[test]
    fn create_stages_in_same_directory_and_removes_staging_file() {
        let dir = TempDir::new();
        let target = dir.path.join("store.sqlite");
        drop(Store::create(&target).unwrap());

        let mut names: Vec<String> = std::fs::read_dir(&dir.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["store.sqlite".to_owned()]);
        drop(Store::open(&target).unwrap());
    }

    #[test]
    fn publish_does_not_replace_existing_path_during_race() {
        let dir = TempDir::new();
        let target = dir.path.join("raced.sqlite");
        let unrelated = Connection::open(&target).unwrap();
        unrelated
            .execute_batch(
                "CREATE TABLE unrelated (value TEXT NOT NULL);
                 INSERT INTO unrelated (value) VALUES ('keep');",
            )
            .unwrap();
        drop(unrelated);
        let before = std::fs::read(&target).unwrap();

        let (staging, mut conn) = stage_database(&target).unwrap();
        bootstrap(&mut conn).unwrap();
        drop(conn);
        publish_staged(&staging, &target).unwrap();
        drop(staging);

        assert_eq!(std::fs::read(&target).unwrap(), before);
        let mut names: Vec<String> = std::fs::read_dir(&dir.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["raced.sqlite".to_owned()]);
        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }

    #[test]
    fn open_missing_database_does_not_create_it() {
        let db = TempDb::new();
        assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
        assert!(!db.path.exists());
    }

    #[test]
    fn existing_unrelated_database_is_rejected_without_modification() {
        for use_create in [false, true] {
            let db = TempDb::new();
            let unrelated = Connection::open(&db.path).unwrap();
            unrelated
                .execute_batch(
                    "CREATE TABLE unrelated (value TEXT NOT NULL);
                     INSERT INTO unrelated (value) VALUES ('keep');",
                )
                .unwrap();
            drop(unrelated);
            let before = std::fs::read(&db.path).unwrap();

            let result = if use_create {
                Store::create(&db.path)
            } else {
                Store::open(&db.path)
            };
            assert_eq!(result.err(), Some(Error::Storage));
            assert_eq!(std::fs::read(&db.path).unwrap(), before);

            let check = Connection::open(&db.path).unwrap();
            let value: String = check
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep");
            let tables: i64 = check
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'audit'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0);
        }
    }

    #[test]
    fn empty_existing_file_is_not_bootstrapped() {
        let db = TempDb::new();
        std::fs::write(&db.path, b"").unwrap();
        assert_eq!(Store::create(&db.path).err(), Some(Error::Storage));
        assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
        assert_eq!(std::fs::read(&db.path).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn wrong_schema_version_is_rejected() {
        let db = TempDb::new();
        drop(Store::create(&db.path).unwrap());
        let conn = Connection::open(&db.path).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(conn);
        assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
    }
}
