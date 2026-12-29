use super::*;

pub(super) fn check(
    methods: &Catalog,
    id: &str,
    revision: u32,
    raw: &str,
    inventory: Option<Box<RawValue>>,
) -> Result<(Value, Report)> {
    let fields = raw.strip_prefix('{').ok_or_else(bad)?;
    let inv = inventory
        .map(|v| format!(",\"inventory\":{}", v.get()))
        .unwrap_or_default();
    // Keep every original step byte (including whitespace); validate again after compaction.
    let request = format!(
        "{{\"schema\":1{inv},\"strategy\":{{\"id\":{},\"revision\":{revision},{fields}}}",
        json!(id)
    );
    methods
        .checked_snapshot(request.as_bytes())
        .map_err(Into::into)
}

pub(super) fn validate(methods: &Catalog, s: &Value) -> Result<Report> {
    let raw = json!({"schema":1,"strategy":s}).to_string();
    Ok(methods.checked_snapshot(raw.as_bytes())?.1)
}

pub(super) fn insert(
    db: &Connection,
    methods: &Catalog,
    s: &Value,
    source: Option<&str>,
) -> Result<()> {
    validate(methods, s)?;
    let id = text(&s["id"])?;
    let rev = s["revision"].as_i64().ok_or_else(bad)?;
    if let Some(source) = source {
        if db.query_row("SELECT count(*) FROM strategies", [], |r| {
            r.get::<_, i64>(0)
        })? >= 256
        {
            return Err(quota());
        }
        db.execute(
            "INSERT INTO strategies(id,source) VALUES(?,?)",
            params![id, source],
        )?;
    }
    if db.query_row("SELECT count(*) FROM strategy_revisions", [], |r| {
        r.get::<_, i64>(0)
    })? >= 2048
    {
        return Err(quota());
    }
    db.execute("INSERT INTO strategy_revisions(strategy_id,revision,name,description,transport,event,steps_json,schema_version)
        VALUES(?,?,?,?,?,?,?,1)",params![id,rev,text(&s["name"])?,s["description"].as_str(),text(&s["transport"])?,text(&s["event"])?,s["steps"].to_string()])?;
    Ok(())
}

pub(super) fn load(db: &Connection, id: &str, rev: u32) -> Result<Value> {
    if !valid_id(id) || rev == 0 {
        return Err(bad());
    }
    let (name,description,transport,event,steps)=db.query_row(
        "SELECT name,description,transport,event,steps_json FROM strategy_revisions WHERE strategy_id=? AND revision=?",
        params![id,rev],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))
    ).optional()?.ok_or_else(missing)?;
    let mut s = json!({"id":id,"revision":rev,"name":name,"transport":transport,"event":event,"steps":parsed(steps)?});
    if let Some(d) = description {
        s["description"] = json!(d)
    }
    Ok(s)
}

fn source(db: &Connection, id: &str) -> Result<String> {
    if !valid_id(id) {
        return Err(bad());
    }
    db.query_row("SELECT source FROM strategies WHERE id=?", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or_else(missing)
}
fn editable(db: &Connection, id: &str, expected: u32) -> Result<()> {
    if expected == 0 {
        return Err(bad());
    }
    if source(db, id)? != "user" {
        return Err(error(
            409,
            "builtin",
            "Сначала создайте копию встроенной стратегии",
        ));
    }
    let latest: u32 = db.query_row(
        "SELECT max(revision) FROM strategy_revisions WHERE strategy_id=?",
        [id],
        |r| r.get(0),
    )?;
    if latest != expected {
        return Err(conflict());
    }
    Ok(())
}
pub(super) fn save(
    db: &Connection,
    methods: &Catalog,
    op: &str,
    previous: Option<(&str, u32)>,
    raw: &str,
) -> Result<Value> {
    let (id, revision) = if let Some((id, n)) = previous {
        editable(db, id, n)?;
        (id.to_owned(), n.checked_add(1).ok_or_else(quota)?)
    } else {
        let next: i64 = db.query_row(
            "UPDATE catalog_state SET next_id=next_id+1 RETURNING next_id-1",
            [],
            |r| r.get(0),
        )?;
        (format!("user-{next}"), 1)
    };
    let (s, _) = check(methods, &id, revision, raw, None)?;
    if let Some((_, n)) = previous {
        let mut old = load(db, &id, n)?;
        old["revision"] = json!(revision);
        if old == s {
            return Ok(json!({"strategy_id":id,"revision":n,"changed":false}));
        }
    }
    insert(db, methods, &s, previous.is_none().then_some("user"))?;
    audit(db, op, Some(&id), Some(revision), None, None)?;
    Ok(json!({"strategy_id":id,"revision":revision,"changed":true}))
}
fn usage(db: &Connection, id: &str, rev: Option<u32>) -> Result<Vec<Value>> {
    let sql = if rev.is_some() {
        "SELECT id,selected_revision,enabled FROM rules WHERE selected_strategy_id=?1 AND selected_revision=?2 ORDER BY ordinal"
    } else {
        "SELECT id,selected_revision,enabled FROM rules WHERE selected_strategy_id=?1 AND ?2 IS NULL ORDER BY ordinal"
    };
    Ok(db.prepare(sql)?.query_map(params![id,rev],|r|Ok(json!({
        "binding_id":r.get::<_,String>(0)?,"revision":r.get::<_,u32>(1)?,"enabled":r.get::<_,bool>(2)?
    })))?.collect::<rusqlite::Result<_>>()?)
}
pub(super) fn delete(db: &Connection, id: &str, expected: u32) -> Result<Value> {
    editable(db, id, expected)?;
    let refs = usage(db, id, None)?;
    if !refs.is_empty() {
        let mut e = error(409, "in_use", "Сначала снимите назначения");
        e.1["usage"] = json!(refs);
        return Err(e);
    }
    db.execute("DELETE FROM strategy_revisions WHERE strategy_id=?", [id])?;
    db.execute("DELETE FROM strategies WHERE id=?", [id])?;
    audit(db, "delete", Some(id), Some(expected), None, None)?;
    Ok(json!({"deleted":id}))
}

fn resources(report: &Value) -> Result<Vec<Value>> {
    let mut entries = BTreeMap::new();
    for step in array(&report["steps"])? {
        for (key, name) in step["outputs"].as_object().ok_or_else(unavailable)? {
            entries.insert(("step",text(name)?),json!({"name":name,"source":"step","producer":{"step_id":step["id"],"key":key},"consumers":[]}));
        }
        for i in array(&step["inputs"])? {
            let entry = entries
                .entry((text(&i["source"])?, text(&i["name"])?))
                .or_insert_with(
                    || json!({"name":i["name"],"source":"external","producer":null,"consumers":[]}),
                );
            entry["consumers"]
                .as_array_mut()
                .ok_or_else(unavailable)?
                .push(json!({"step_id":step["id"],"key":i["key"]}));
        }
    }
    Ok(entries.into_values().collect())
}
pub(super) fn get(db: &Connection, methods: &Catalog, id: &str, rev: u32) -> Result<Value> {
    let s = load(db, id, rev)?;
    let report = json!(validate(methods, &s)?);
    Ok(
        json!({"strategy":s,"source":source(db,id)?,"resources":resources(&report)?,"usage":usage(db,id,Some(rev))?,"compatibility":report["compatibility"],"valid":true}),
    )
}
pub(super) fn page(db: &Connection, id: Option<&str>, offset: u32, limit: u32) -> Result<Value> {
    if !(1..=50).contains(&limit) {
        return Err(bad());
    }
    if let Some(id) = id {
        source(db, id)?;
    }
    let predicate = if id.is_some() {
        "s.id=?1 ORDER BY r.revision DESC"
    } else {
        "?1 IS NULL AND r.revision=(SELECT max(revision) FROM strategy_revisions WHERE strategy_id=s.id) ORDER BY s.id"
    };
    let sql=format!("SELECT s.id,s.source,r.revision,r.name,r.description,r.transport,r.event,r.created_at,
        (SELECT count(*) FROM rules WHERE selected_strategy_id=s.id AND selected_revision=r.revision),
        (SELECT count(*) FROM rules WHERE selected_strategy_id=s.id)
        FROM strategies s JOIN strategy_revisions r ON r.strategy_id=s.id WHERE {predicate} LIMIT ?2 OFFSET ?3");
    let mut items=db.prepare(&sql)?.query_map(params![id,limit+1,offset],|r|Ok(json!({
        "strategy_id":r.get::<_,String>(0)?,"source":r.get::<_,String>(1)?,"revision":r.get::<_,u32>(2)?,
        "name":r.get::<_,String>(3)?,"description":r.get::<_,Option<String>>(4)?,"transport":r.get::<_,String>(5)?,
        "event":r.get::<_,String>(6)?,"created_at":r.get::<_,i64>(7)?,"references":r.get::<_,u32>(8)?,
        "total_references":r.get::<_,u32>(9)?,"tested":false,"trial_status":"untested"
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let next = (items.len() > limit as usize).then(|| offset + limit);
    items.truncate(limit as usize);
    Ok(json!({"items":items,"next_offset":next}))
}
