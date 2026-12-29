use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(super::super::random().unwrap());
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        Self(p)
    }
    fn open(&self) -> Library {
        Library::open(&self.0).unwrap()
    }
    fn path(&self) -> PathBuf {
        self.0.join("m3f7/library.sqlite3")
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}
fn call(l: &mut Library, op: &str, v: Value) -> Value {
    serde_json::from_slice(&l.run(op, v.to_string().as_bytes()).unwrap()).unwrap()
}
fn count(db: &Connection, q: &str) -> i64 {
    db.query_row(q, [], |r| r.get(0)).unwrap()
}
fn check(db: &Connection) {
    assert_eq!(count(db, "PRAGMA foreign_keys"), 1);
    assert!(
        !db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn keys_and_plans() {
    let tmp = Temp::new();
    let mut l = tmp.open();
    println!(
        "SQLite {}, seed {} bytes",
        rusqlite::version(),
        tmp.path().metadata().unwrap().len()
    );
    assert_eq!(
        call(&mut l, "state", json!({}))["rules"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    let db = &l.db;
    assert_eq!(
        count(
            db,
            "SELECT count(*) FROM components WHERE component_id='web'"
        ),
        2
    );
    for sql in [
        "INSERT INTO components SELECT * FROM components",
        "INSERT INTO strategy_revisions SELECT * FROM strategy_revisions",
        "UPDATE rules SET service_id='discord' WHERE component_id='video'",
        "UPDATE rules SET selected_revision=2",
        "UPDATE rules SET selected_strategy_id=NULL",
        "UPDATE rules SET selected_revision=NULL",
        "UPDATE rules SET enabled=2",
        "DELETE FROM strategy_revisions WHERE strategy_id='split'",
        "UPDATE strategy_revisions SET revision=4294967296 WHERE strategy_id='host'",
    ] {
        assert_eq!(
            db.execute(sql, []).unwrap_err().sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation),
            "{sql}"
        );
    }
    for (query, index) in [
        (
            "SELECT id FROM rules WHERE selected_strategy_id='split' AND selected_revision=1",
            "rule_usage",
        ),
        (
            "SELECT revision FROM strategy_revisions WHERE strategy_id='split' ORDER BY revision DESC",
            "sqlite_autoindex_strategy_revisions_1",
        ),
        (
            "SELECT max(revision) FROM strategy_revisions WHERE strategy_id='split'",
            "sqlite_autoindex_strategy_revisions_1",
        ),
    ] {
        let plan = db
            .query_row(&format!("EXPLAIN QUERY PLAN {query}"), [], |r| {
                r.get::<_, String>(3)
            })
            .unwrap();
        println!("{plan}");
        assert!(plan.contains(index));
    }
    check(db);
}

#[test]
fn reopen_and_no_reseed() {
    let tmp = Temp::new();
    let mut l = tmp.open();
    for item in array(&call(&mut l, "list", json!({}))["items"]).unwrap() {
        let s = call(
            &mut l,
            "get",
            json!({"strategy_id":item["strategy_id"],"revision":1}),
        );
        assert_eq!(s["tested"], false);
    }
    call(
        &mut l,
        "unassign",
        json!({"binding_id":"youtube-web","expected_generation":1}),
    );
    let s = call(&mut l, "state", json!({}));
    drop(l);
    assert_eq!(call(&mut tmp.open(), "state", json!({})), s);
}

#[test]
fn refuse_untrusted_files() {
    let tmp = Temp::new();
    drop(tmp.open());
    let p = tmp.path();
    let fail = || assert!(Library::open(&tmp.0).is_err());
    fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
    fail();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    let db = Connection::open(&p).unwrap();
    db.execute_batch("PRAGMA user_version=2").unwrap();
    drop(db);
    let before = fs::read(&p).unwrap();
    fail();
    assert_eq!(before, fs::read(&p).unwrap());
    fs::remove_file(&p).unwrap();
    symlink(tmp.0.join("other"), &p).unwrap();
    fail();
    fs::remove_file(&p).unwrap();
    let db = Connection::open(&p).unwrap();
    db.execute_batch(
        "CREATE TABLE other(x); PRAGMA user_version=1; PRAGMA application_id=1112425265",
    )
    .unwrap();
    drop(db);
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    for content in [fs::read(&p).unwrap(), vec![1; 512], vec![]] {
        fs::write(&p, &content).unwrap();
        fail();
        assert_eq!(fs::read(&p).unwrap(), content);
    }
}

#[test]
fn rollback_and_page_quota() {
    let tmp = Temp::new();
    let mut l = tmp.open();
    l.db.execute_batch(
        "CREATE TEMP TRIGGER fail BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'test'); END;",
    )
    .unwrap();
    let copy = br#"{"strategy_id":"split","revision":1}"#;
    assert!(l.run("copy", copy).is_err());
    assert_eq!(count(&l.db, "SELECT next_id FROM catalog_state"), 1);
    assert_eq!(count(&l.db, "SELECT count(*) FROM strategies"), 6);
    l.db.execute_batch("DROP TRIGGER fail").unwrap();
    let pages = count(&l.db, "PRAGMA page_count");
    l.db.pragma_update(None, "max_page_count", pages).unwrap();
    let mut n = 0;
    loop {
        match l.run("copy", copy) {
            Ok(_) => n += 1,
            Err(e) => {
                assert_eq!(e.1["code"], "quota");
                break;
            }
        }
    }
    assert!(n < 250);
    drop(l);
    let db = tmp.open().db;
    assert_eq!(count(&db, "SELECT count(*) FROM strategies"), 6 + n);
    assert_eq!(count(&db, "SELECT count(*) FROM strategy_revisions"), 6 + n);
    check(&db);
}

#[test]
fn count_limits_and_bounded_audit() {
    let tmp = Temp::new();
    let mut l = tmp.open();
    let copy = br#"{"strategy_id":"split","revision":1}"#;
    for _ in 0..250 {
        l.run("copy", copy).unwrap();
    }
    assert_eq!(l.run("copy", copy).unwrap_err().1["code"], "quota");
    let mut strategy = revisions::load(&l.db, "user-1", 1).unwrap();
    let obj = strategy.as_object_mut().unwrap();
    obj.remove("id");
    obj.remove("revision");
    for n in 1..=1793 {
        strategy["description"] = json!(format!("edit {n}"));
        let request = json!({"strategy_id":"user-1","expected_revision":n,"strategy":strategy});
        let result = l.run("revise", request.to_string().as_bytes());
        if n == 1793 {
            assert_eq!(result.unwrap_err().1["code"], "quota");
        } else {
            result.unwrap();
        }
    }
    drop(l);
    let db = tmp.open().db;
    assert_eq!(count(&db, "SELECT count(*) FROM strategies"), 256);
    assert_eq!(count(&db, "SELECT count(*) FROM strategy_revisions"), 2048);
    assert_eq!(count(&db, "SELECT count(*) FROM audit"), 256);
    assert_eq!(count(&db, "SELECT max(seq) FROM audit"), 2043);
    println!(
        "256 strategies / 2048 revisions: {} bytes",
        tmp.path().metadata().unwrap().len()
    );
    check(&db);
}

#[test]
fn two_connections_and_consistent_read() {
    let tmp = Temp::new();
    let mut one = tmp.open();
    let mut two = tmp.open();
    let sid = call(
        &mut one,
        "copy",
        json!({"strategy_id":"split","revision":1}),
    )["strategy_id"]
        .clone();
    let edit=json!({"strategy_id":sid,"expected_revision":1,
        "strategy":{"name":"v2","transport":"tcp","event":"data","steps":[{"id":"a","method":"multisplit","arguments":[]}]}}).to_string();
    let tx = one.db.transaction().unwrap();
    assert_eq!(count(&tx, "SELECT count(*) FROM strategy_revisions"), 7);
    // Reader prevents the competing writer's COMMIT in DELETE mode.
    assert_eq!(two.run("revise", edit.as_bytes()).unwrap_err().0, 503);
    assert_eq!(count(&tx, "SELECT count(*) FROM strategy_revisions"), 7);
    tx.commit().unwrap();
    two.run("revise", edit.as_bytes()).unwrap();
    assert_eq!(one.run("revise", edit.as_bytes()).unwrap_err().0, 409);
    assert_eq!(count(&one.db, "SELECT count(*) FROM strategy_revisions"), 8);
    assert_eq!(count(&one.db, "SELECT count(*) FROM audit"), 3);
    check(&one.db);
}
