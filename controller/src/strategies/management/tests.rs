use super::*;

fn prepare(store: &Store) -> Operation {
    let s = store.load().unwrap();
    let choice = Choice::Candidate {
        id: "demo-v2".into(),
    };
    let (copy, _) = store.target(&s, &choice).unwrap();
    store
        .prepare(Plan {
            key: String::new(),
            generation: s.generation,
            expires: now().unwrap() + 5000,
            from: s.active,
            to: Revision {
                id: copy.id,
                sha256: copy.sha256,
            },
            choice,
        })
        .unwrap()
}

#[test]
fn refusal_verification_recovery_and_conflict() {
    let local = std::env::temp_dir().join(random().unwrap());
    let store = Store::open(&local, true).unwrap();
    let owner = store.initialize().unwrap();
    assert!(store.initialize().is_err());
    let base = store.load().unwrap().active;
    let file = local.join("m3c/manifest.json");
    let initial = fs::read(&file).unwrap();
    let unavailable = prepare(&store);
    assert!(store.activate(&unavailable, false, |_| panic!()).is_err());
    let s = store.load().unwrap();
    assert!(s.active == base && s.history[0].outcome == Outcome::NotReady);
    let failed = prepare(&store);
    assert!(store.activate(&failed, true, |_| false).is_err());
    let s = store.load().unwrap();
    assert!(s.active == base && s.history[0].outcome == Outcome::CheckFailed);
    let pending = prepare(&store);
    store.activate(&pending, true, |_| true).unwrap();
    drop(owner);
    let _owner = store.initialize().unwrap();
    let s = store.load().unwrap();
    assert!(s.active == base && s.history[0].outcome == Outcome::Restart);
    let fresh = prepare(&store);
    store.activate(&fresh, true, |_| true).unwrap();
    assert!(!store.watch(&pending, pending.deadline).unwrap());
    assert!(store.load().unwrap().active == fresh.to);
    assert!(
        store
            .decide(&fresh.id, fresh.generation, true, || Ok(fresh.deadline))
            .is_err()
    );
    assert!(store.load().unwrap().active == base);
    let mut expiring = prepare(&store);
    store.activate(&expiring, true, |_| true).unwrap();
    let mut pending = store.load().unwrap();
    expiring.deadline = now().unwrap();
    pending.pending.as_mut().unwrap().deadline = expiring.deadline;
    store.save(&pending).unwrap();
    let helper = Store::open(&local, false).unwrap();
    assert!(!helper.watch(&expiring, expiring.deadline).unwrap());
    assert!(store.load().unwrap().active == base);
    let p = prepare(&store);
    store.activate(&p, true, |_| true).unwrap();
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    fs::write(&file, initial).unwrap();
    assert!(store.load().is_err());
    m["state"]["active"]["id"] = "external".into();
    let modified = serde_json::to_vec(&m).unwrap();
    fs::write(&file, &modified).unwrap();
    assert!(store.watch(&p, p.deadline).is_err());
    assert!(store.decide(&p.id, p.generation, true, now).is_err());
    assert_eq!(fs::read(file).unwrap(), modified);
    fs::remove_dir_all(local).unwrap();
}

#[test]
fn helper_retries_io_without_accepting_a_changed_snapshot() {
    let local = std::env::temp_dir().join(random().unwrap());
    let store = Store::open(&local, true).unwrap();
    let _owner = store.initialize().unwrap();
    let p = prepare(&store);
    store.activate(&p, true, |_| true).unwrap();
    let helper = Store::open(&local, false).unwrap();
    let path = local.join(format!("m3c/{}.snap", p.from.sha256));
    let backup = path.with_extension("tmp");
    fs::rename(&path, &backup).unwrap();
    assert_eq!(helper.next_check(&p, p.deadline - 300).unwrap(), Some(300));
    assert_eq!(helper.next_check(&p, p.deadline).unwrap(), Some(1000));
    assert!(helper.next_check(&p, p.deadline + 5000).is_err());
    // An integrity error does not qualify for an I/O retry, even before expiry.
    fs::write(&path, b"changed").unwrap();
    assert!(helper.next_check(&p, p.deadline).is_err());
    fs::rename(&backup, &path).unwrap();
    assert!(helper.load().unwrap().active == p.to);
    assert_eq!(helper.next_check(&p, p.deadline + 1000).unwrap(), None);
    let s = helper.load().unwrap();
    assert!(s.active == p.from && s.pending.is_none());
    assert!(s.history.len() == 1 && s.history[0].outcome == Outcome::Expired);
    fs::remove_dir_all(local).unwrap();
}

#[test]
fn expired_rollback_succeeds_once_and_invalidates_the_helper() {
    let local = std::env::temp_dir().join(random().unwrap());
    let store = Store::open(&local, true).unwrap();
    let _owner = store.initialize().unwrap();
    let p = prepare(&store);
    store.activate(&p, true, |_| true).unwrap();
    store
        .decide(&p.id, p.generation, false, || Ok(p.deadline))
        .unwrap();
    assert!(store.decide(&p.id, p.generation, false, now).is_err());
    let next = prepare(&store);
    store.activate(&next, true, |_| true).unwrap();
    assert_eq!(store.next_check(&p, p.deadline + 1000).unwrap(), None);
    let s = store.load().unwrap();
    assert!(s.history.len() == 1 && s.history[0].outcome == Outcome::Expired);
    assert!(s.confirmed == p.from && s.operation(&next.id, next.generation).is_ok());
    fs::remove_dir_all(local).unwrap();
}
