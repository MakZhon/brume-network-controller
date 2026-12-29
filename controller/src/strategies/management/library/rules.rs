use super::*;

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub(super) struct Name {
    service_id: String,
    component_id: String,
    name: String,
}
type Pair = (String, u32);
type Selections = BTreeMap<String, Pair>;
pub(super) struct Document {
    pub generation: i64,
    catalog: Value,
    names: Vec<Name>,
    selected: Selections,
    rows: draft::Rules,
}
fn invalid() -> Error {
    error(
        422,
        "invalid_catalog",
        "Проверьте каталог, имена и ссылки: доступна только встроенная копия demo",
    )
}
fn resolve(raw: &[u8]) -> Result<draft::Rules> {
    draft::library_rules(raw).map_err(|_| invalid())
}
impl Document {
    pub fn assess(&self, report: Report, id: &str) -> Result<Report> {
        if !valid_id(id) {
            return Err(bad());
        }
        let (key, target, filter) = self.rows.get(id).ok_or_else(missing)?;
        let report = report.assess_rule(key.clone(), target.clone(), *filter);
        report.json_line()?;
        Ok(report)
    }
    fn assignment(
        &self,
        db: &Connection,
        methods: &Catalog,
        id: &str,
        (sid, rev): &Pair,
    ) -> Result<Value> {
        let s = revisions::load(db, sid, *rev)?;
        let report = self.assess(revisions::validate(methods, &s)?, id)?;
        let binding = &json!(report)["binding"];
        Ok(
            json!({"strategy_id":sid,"revision":rev,"name":s["name"],"status":binding["status"],"reason":binding["reason"],
            "can_confirm":binding["status"]=="needs_review","tested":false,"trial_status":"untested"}),
        )
    }
    fn check(&self, expected: i64) -> Result<()> {
        if self.generation != expected {
            return Err(conflict());
        }
        Ok(())
    }
}

pub(super) fn seed(db: &Connection, methods: &Catalog) -> Result<()> {
    for s in array(&parsed(include_str!("builtin.json").into())?)? {
        revisions::insert(db, methods, s, Some("builtin"))?;
    }
    let catalog: Value = serde_json::from_slice(draft::BASE).map_err(|_| invalid())?;
    let mut names = Vec::new();
    for service in array(&catalog["services"])? {
        for c in array(&service["components"])? {
            let component_id = text(&c["id"])?;
            let name = match component_id {
                "web" => "Сайт",
                "video" => "Видео",
                "voice" => "Голос",
                _ => return Err(invalid()),
            };
            names.push(Name {
                service_id: text(&service["id"])?.into(),
                component_id: component_id.into(),
                name: name.into(),
            });
        }
    }
    let selected = [
        ("youtube-video-tcp", "split"),
        ("youtube-video-quic", "datagram"),
        ("youtube-web", "window"),
        ("discord-web", "window"),
        ("discord-voice", "udp"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), (v.into(), 1)))
    .collect();
    db.execute("INSERT INTO catalog_state VALUES(1,1,1,'{}')", [])?;
    let doc = Document {
        generation: 1,
        catalog,
        names,
        selected,
        rows: resolve(draft::BASE)?,
    };
    write(db, &doc)?;
    verify(db, methods, &doc, None)?;
    audit(db, "seed", None, None, None, Some(1))
}

fn write(db: &Connection, c: &Document) -> Result<()> {
    let mut shared = c.catalog.clone();
    let obj = shared.as_object_mut().ok_or_else(invalid)?;
    obj.remove("services");
    obj.remove("bindings");
    db.execute(
        "UPDATE catalog_state SET shared=?,generation=?",
        params![shared.to_string(), c.generation],
    )?;
    db.execute_batch("DELETE FROM rules; DELETE FROM components; DELETE FROM services;")?;
    let mut names = BTreeMap::new();
    for n in &c.names {
        if !printable(&n.name)
            || names
                .insert((n.service_id.as_str(), n.component_id.as_str()), &n.name)
                .is_some()
        {
            return Err(invalid());
        }
    }
    for (i, s) in array(&c.catalog["services"])?.iter().enumerate() {
        let service = text(&s["id"])?;
        db.execute(
            "INSERT INTO services VALUES(?,?,?)",
            params![service, text(&s["name"])?, i as i64],
        )?;
        for (j, component) in array(&s["components"])?.iter().enumerate() {
            let id = text(&component["id"])?;
            let name = names.remove(&(service, id)).ok_or_else(invalid)?;
            let mut conditions = component.clone();
            conditions.as_object_mut().ok_or_else(invalid)?.remove("id");
            db.execute(
                "INSERT INTO components VALUES(?,?,?,?,?)",
                params![service, id, name, j as i64, conditions.to_string()],
            )?;
        }
    }
    if !names.is_empty() {
        return Err(invalid());
    }
    for (i, b) in array(&c.catalog["bindings"])?.iter().enumerate() {
        let id = text(&b["id"])?;
        let pair = c.selected.get(id);
        db.execute(
            "INSERT INTO rules VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                text(&b["service_id"])?,
                text(&b["component_id"])?,
                i as i64,
                b["enabled"].as_bool(),
                b["priority"].as_i64(),
                b["filter"].to_string(),
                b.get("exclude").map(Value::to_string),
                text(&b["strategy_id"])?,
                pair.map(|p| &p.0),
                pair.map(|p| p.1)
            ],
        )?;
    }
    let restored = read(db)?;
    if restored.catalog != c.catalog || restored.selected != c.selected {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) fn read(db: &Connection) -> Result<Document> {
    let (generation, shared) =
        db.query_row("SELECT generation,shared FROM catalog_state", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut catalog = parsed(shared)?;
    if !catalog.is_object() {
        return Err(unavailable());
    }
    let mut names = Vec::new();
    let mut services = Vec::new();
    let mut stmt = db.prepare("SELECT id,name FROM services ORDER BY ordinal")?;
    let mut rows = stmt.query([])?;
    while let Some(s) = rows.next()? {
        let id: String = s.get(0)?;
        let mut components = Vec::new();
        let mut stmt=db.prepare("SELECT component_id,name,conditions FROM components WHERE service_id=? ORDER BY ordinal")?;
        let mut rows = stmt.query([&id])?;
        while let Some(r) = rows.next()? {
            let name = Name {
                service_id: id.clone(),
                component_id: r.get(0)?,
                name: r.get(1)?,
            };
            if !printable(&name.name) {
                return Err(unavailable());
            }
            let mut c = parsed(r.get(2)?)?;
            if !c.is_object() {
                return Err(unavailable());
            }
            c["id"] = json!(name.component_id);
            names.push(name);
            components.push(c);
        }
        services.push(json!({"id":id,"name":s.get::<_,String>(1)?,"components":components}));
    }
    let mut bindings = Vec::new();
    let mut selected = Selections::new();
    let mut stmt=db.prepare("SELECT id,service_id,component_id,enabled,priority,filter,exclusions,legacy_id,selected_strategy_id,selected_revision FROM rules ORDER BY ordinal")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let mut b = json!({"id":id,"service_id":r.get::<_,String>(1)?,"component_id":r.get::<_,String>(2)?,
            "enabled":r.get::<_,bool>(3)?,"priority":r.get::<_,u32>(4)?,"filter":parsed(r.get(5)?)?,"strategy_id":r.get::<_,String>(7)?});
        if let Some(v) = r.get(6)? {
            b["exclude"] = parsed(v)?
        }
        if let Some(sid) = r.get(8)? {
            selected.insert(id, (sid, r.get(9)?));
        }
        bindings.push(b);
    }
    catalog["services"] = Value::Array(services);
    catalog["bindings"] = Value::Array(bindings);
    let rows = resolve(catalog.to_string().as_bytes())?;
    Ok(Document {
        generation,
        catalog,
        names,
        selected,
        rows,
    })
}

pub(super) fn state(db: &Connection, methods: &Catalog) -> Result<Value> {
    let c = read(db)?;
    let mut rules = Vec::new();
    for b in array(&c.catalog["bindings"])? {
        let id = text(&b["id"])?;
        let legacy = array(&c.catalog["strategies"])?
            .iter()
            .find(|s| s["id"] == b["strategy_id"])
            .ok_or_else(invalid)?;
        let assignment = c
            .selected
            .get(id)
            .map(|p| c.assignment(db, methods, id, p))
            .transpose()?;
        rules.push(json!({"binding_id":id,"legacy_ref":legacy,"assignment":assignment}));
    }
    Ok(
        json!({"catalog_generation":c.generation,"catalog":c.catalog,"component_names":c.names,"rules":rules}),
    )
}

// Confirmations survive renames, disabling and reordering. A changed target
// predicate (including a referenced list) requires a fresh review.
fn conditions<'a>(c: &'a Document, id: &str) -> Result<Vec<&'a Value>> {
    let b = array(&c.catalog["bindings"])?
        .iter()
        .find(|b| b["id"] == id)
        .ok_or_else(missing)?;
    let s = array(&c.catalog["services"])?
        .iter()
        .find(|s| s["id"] == b["service_id"])
        .ok_or_else(invalid)?;
    let component = array(&s["components"])?
        .iter()
        .find(|v| v["id"] == b["component_id"])
        .ok_or_else(invalid)?;
    let mut out = vec![component, &b["filter"], &b["exclude"]];
    for (field, lists) in [
        ("domain_list_ids", "domain_lists"),
        ("ip_list_ids", "ip_lists"),
    ] {
        let mut ids = std::collections::BTreeSet::new();
        for target in [component, &b["exclude"]]
            .into_iter()
            .chain(component["selectors"].as_array().into_iter().flatten())
        {
            for v in target[field].as_array().into_iter().flatten() {
                ids.insert(text(v)?);
            }
        }
        // Definitions are looked up by ID. Only normalize this comparison,
        // never the stored catalog or the evaluation order of bindings.
        let mut referenced = BTreeMap::new();
        for v in c.catalog[lists].as_array().into_iter().flatten() {
            let list_id = text(&v["id"])?;
            if ids.contains(list_id) {
                referenced.insert(list_id, v);
            }
        }
        out.extend(referenced.into_values());
    }
    Ok(out)
}

pub(super) fn verify(
    db: &Connection,
    methods: &Catalog,
    new: &Document,
    old: Option<&Document>,
) -> Result<()> {
    let mut blocked = Vec::new();
    for (id, pair) in &new.selected {
        let moved = new
            .rows
            .get(id)
            .is_none_or(|r| old.is_some_and(|o| o.rows[id].1 != r.1));
        let rejected = if moved {
            true
        } else {
            let a = new.assignment(db, methods, id, pair)?;
            a["status"] == "incompatible"
                || (a["status"] == "needs_review"
                    && if let Some(old) = old {
                        conditions(new, id)? != conditions(old, id)?
                    } else {
                        false
                    })
        };
        if rejected {
            blocked.push(json!({"binding_id":id,"strategy_id":pair.0,"revision":pair.1}))
        }
    }
    if !blocked.is_empty() {
        let mut e = error(
            409,
            "review_assignments",
            "Сначала пересмотрите и снимите указанные назначения",
        );
        e.1["usage"] = json!(blocked);
        return Err(e);
    }
    Ok(())
}

pub(super) fn save(
    db: &Connection,
    methods: &Catalog,
    expected: i64,
    raw: &RawValue,
    mut names: Vec<Name>,
) -> Result<Value> {
    let mut old = read(db)?;
    old.check(expected)?;
    let rows = resolve(raw.get().as_bytes())?;
    let catalog = serde_json::from_str(raw.get()).map_err(|_| bad())?;
    names.sort();
    old.names.sort();
    let changed = catalog != old.catalog || names != old.names;
    let generation = expected.checked_add(i64::from(changed)).ok_or_else(quota)?;
    if changed {
        let new = Document {
            generation,
            catalog,
            names,
            selected: old.selected.clone(),
            rows,
        };
        verify(db, methods, &new, Some(&old))?;
        write(db, &new)?;
        audit(db, "catalog", None, None, None, Some(generation))?;
    }
    Ok(json!({"catalog_generation":generation,"changed":changed}))
}

pub(super) fn select(
    db: &Connection,
    methods: &Catalog,
    op: &str,
    id: &str,
    expected: i64,
    pair: Option<Pair>,
    accept: bool,
) -> Result<Value> {
    let c = read(db)?;
    c.check(expected)?;
    if !valid_id(id) {
        return Err(bad());
    }
    if !c.rows.contains_key(id) {
        return Err(missing());
    }
    let assignment = pair
        .as_ref()
        .map(|p| c.assignment(db, methods, id, p))
        .transpose()?;
    let mut generation = expected;
    let changed = op != "assess" && pair.as_ref() != c.selected.get(id);
    if op == "assign"
        && let Some(ref a) = assignment
    {
        let mut e = match a["status"].as_str() {
            Some("incompatible") => {
                Some(error(422, "incompatible", "Версия несовместима с правилом"))
            }
            Some("needs_review") if !accept => Some(error(
                409,
                "needs_review",
                "Подтвердите предупреждение для этой версии и поколения",
            )),
            _ => None,
        };
        if let Some(mut e) = e.take() {
            e.1["assignment"] = a.clone();
            e.1["catalog_generation"] = json!(expected);
            return Err(e);
        }
    }
    if changed {
        generation = expected.checked_add(1).ok_or_else(quota)?;
        let sid = pair.as_ref().map(|p| p.0.as_str());
        let rev = pair.as_ref().map(|p| p.1);
        db.execute(
            "UPDATE rules SET selected_strategy_id=?,selected_revision=? WHERE id=?",
            params![sid, rev, id],
        )?;
        db.execute("UPDATE catalog_state SET generation=?", [generation])?;
        audit(db, op, sid, rev, Some(id), Some(generation))?;
    }
    Ok(
        json!({"catalog_generation":generation,"binding_id":id,"assignment":assignment,"changed":changed}),
    )
}
