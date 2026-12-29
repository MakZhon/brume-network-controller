use super::*;
use rusqlite::OpenFlags;
use std::{
    ffi::CString,
    fs::{self, File},
    os::unix::ffi::OsStrExt,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

const V1: &str = include_str!("001.sql");
const MAX_BYTES: u64 = 64 * 1024 * 1024;

fn ensure(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(unavailable()) }
}

fn inspect(path: &Path, dir: bool) -> Result<bool> {
    let m = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(unavailable()),
    };
    ensure(
        m.uid() == unsafe { libc::geteuid() }
            && if dir {
                m.is_dir() && m.mode() & 0o7777 == 0o700
            } else {
                m.is_file() && m.nlink() == 1 && m.mode() & 0o7777 == 0o600
            },
    )?;
    Ok(true)
}

fn publish(tmp: &Path, path: &Path) -> Result<()> {
    let from = CString::new(tmp.as_os_str().as_bytes()).map_err(|_| unavailable())?;
    let to = CString::new(path.as_os_str().as_bytes()).map_err(|_| unavailable())?;
    // SAFETY: both NUL-terminated paths live across the syscall. Atomic
    // no-replace avoids a crash window with two links to the published DB.
    ensure(
        unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } == 0,
    )
}

pub(super) struct Identity {
    path: std::path::PathBuf,
    device: u64,
    inode: u64,
}
impl Identity {
    pub(super) fn verify(&self) -> Result<()> {
        let dir = self.path.parent().ok_or_else(unavailable)?;
        ensure(inspect(dir, true)? && inspect(&self.path, false)?)?;
        let m = self.path.symlink_metadata()?;
        ensure(
            m.dev() == self.device && m.ino() == self.inode && (100..=MAX_BYTES).contains(&m.len()),
        )?;
        sidecars(dir, true)
    }
}
fn sidecars(dir: &Path, exists: bool) -> Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        if inspect(&dir.join(format!("library.sqlite3{suffix}")), false)? {
            ensure(exists && suffix == "-journal")?;
        }
    }
    Ok(())
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(350))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;
        PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
    )?;
    ensure(db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?)?;
    let size: i64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    ensure(size > 0)?;
    let pages = MAX_BYTES as i64 / size;
    db.pragma_update(None, "max_page_count", pages)?;
    ensure(db.query_row("PRAGMA max_page_count", [], |r| r.get::<_, i64>(0))? == pages)?;
    ensure(db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? == "delete")?;
    Ok(db)
}

#[cfg(test)]
#[test]
fn migration_failure_rolls_back_schema_and_version() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let sql = format!("{V1} INSERT INTO strategies(id,source) VALUES('split','builtin');");
    assert!(migrate(&mut db, &sql, &Catalog::embedded().unwrap()).is_err());
    assert!(schema(&db).unwrap().is_empty());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    integrity(&db).unwrap();
}

fn schema(db: &Connection) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn integrity(db: &Connection) -> Result<()> {
    ensure(!db.prepare("PRAGMA foreign_key_check")?.exists([])?)?;
    ensure(db.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? == "ok")
}

fn migrate(db: &mut Connection, sql: &str, methods: &Catalog) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(sql)?;
    rules::seed(&tx, methods)?;
    integrity(&tx)?;
    tx.commit()?;
    Ok(())
}

// Only a newly created private staging file can enter migration 001.
// Publish after commit, without replacing a competing owner's file.
pub(super) fn open(local: &Path, methods: &Catalog) -> Result<(Connection, Identity)> {
    let parent = local.symlink_metadata()?;
    ensure(
        parent.is_dir() && parent.uid() == unsafe { libc::geteuid() } && parent.mode() & 0o022 == 0,
    )?;
    let dir = local.join("m3f7");
    if !inspect(&dir, true)? {
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        ensure(inspect(&dir, true)?)?;
    }
    let path = dir.join("library.sqlite3");
    let exists = inspect(&path, false)?;
    sidecars(&dir, exists)?;
    if !exists {
        let tmp = dir.join(format!(".init-{}", super::super::random()?));
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| -> Result<()> {
            ensure(inspect(&tmp, false)?)?;
            migrate(&mut connect(&tmp)?, V1, methods)?;
            publish(&tmp, &path)
        })();
        if result.is_err() {
            fs::remove_file(&tmp)?;
        }
        result?;
        File::open(&dir)?.sync_all()?;
    }
    let m = path.symlink_metadata()?;
    let identity = Identity {
        path: path.clone(),
        device: m.dev(),
        inode: m.ino(),
    };
    identity.verify()?;
    let mut db = connect(&path)?;
    let tx = db.transaction()?;
    ensure(tx.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? == 1112425265)?;
    ensure(tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 1)?;
    let reference = Connection::open_in_memory()?;
    reference.execute_batch("PRAGMA foreign_keys=ON")?;
    ensure(reference.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?)?;
    reference.execute_batch(V1)?;
    ensure(schema(&tx)? == schema(&reference)?)?;
    integrity(&tx)?;
    // A foreign key cannot require a parent to have children. With our
    // positive, unique revision numbers, count == max means exactly 1..=max.
    let broken_history = "SELECT 1 FROM strategies s
        LEFT JOIN strategy_revisions r ON r.strategy_id=s.id
        GROUP BY s.id HAVING count(r.revision)=0 OR count(r.revision)<>max(r.revision)";
    ensure(!tx.prepare(broken_history)?.exists([])?)?;
    // Check the v1 envelope even for unassigned history. Method semantics
    // for historical versions are still checked on use, not on every open.
    let broken_steps = "SELECT 1 FROM strategy_revisions
        WHERE json_type(steps_json)<>'array' OR json_array_length(steps_json) NOT BETWEEN 1 AND 32";
    ensure(!tx.prepare(broken_steps)?.exists([])?)?;
    let doc = rules::read(&tx).map_err(|_| unavailable())?;
    rules::verify(&tx, methods, &doc, None).map_err(|_| unavailable())?;
    tx.commit()?;
    Ok((db, identity))
}
