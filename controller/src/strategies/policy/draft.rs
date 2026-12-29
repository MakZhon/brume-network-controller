//! Stateless browser drafts: the worker has no paths, store or process handles.
use super::*;
use crate::strategies::{ARGS_LIMIT, MAX_FILES, projection};
use data_encoding::BASE64;

pub(crate) const BASE: &[u8] = include_bytes!("../../../../docs/examples/m3f2/demo.json");
const DEMO: &[u8] = include_bytes!("../../../../docs/examples/m3f2/copies/demo.args");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    // Keep strict field and duplicate detection in the original catalog parser.
    catalog: String,
    #[serde(deserialize_with = "wire::objects")]
    copies: Vec<Upload>,
    #[serde(default, deserialize_with = "present")]
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    id: String,
    data: String,
}

#[derive(Serialize)]
struct Report<'a, P, Q> {
    copies: &'a Registry,
    project: P,
    diff: plan::Diff<'a>,
    explanation: Option<Q>,
}

fn demo_registry() -> Registry {
    let mut registry = Registry::default();
    registry.copies.push(projection("demo".into(), DEMO));
    registry
}

pub(crate) type Rules = BTreeMap<String, (BindingId, ComponentKey, TrafficFilter)>;

pub(crate) fn library_rules(input: &[u8]) -> Result<Rules, Error> {
    let catalog = parse_catalog(input)?;
    if objects(&catalog) > 512 {
        return Err(Error::Limit);
    }
    let mut rows = Rules::new();
    catalog.resolve_with(&demo_registry(), |id, target, filter| {
        rows.insert(id.0.clone(), (id.clone(), target.clone(), filter));
    })?;
    Ok(rows)
}

fn objects(catalog: &Catalog) -> usize {
    catalog
        .services
        .iter()
        .map(|s| 1 + s.components.len())
        .sum::<usize>()
        + catalog.domain_lists.len()
        + catalog.ip_lists.len()
        + catalog.strategies.len()
        + catalog.bindings.len()
}

pub(crate) fn evaluate(input: &[u8]) -> Result<Vec<u8>, String> {
    let wire::Object(input): wire::Object<Input> =
        serde_json::from_slice(input).map_err(|_| "Неверный формат запроса")?;
    if input.copies.len() >= MAX_FILES {
        return Err("Максимум 16 копий вместе с demo".into());
    }
    let mut registry = demo_registry();
    let mut total = 0;
    for upload in input.copies {
        if !valid_id(&upload.id) || registry.copies.iter().any(|c| c.id == upload.id) {
            return Err("Повтор или недопустимый ID копии".into());
        }
        if upload.data.len() > (ARGS_LIMIT as usize).div_ceil(3) * 4 {
            return Err("Размер копии больше 128 КиБ".into());
        }
        let bytes = BASE64
            .decode(upload.data.as_bytes())
            .map_err(|_| "Неверная кодировка файла")?;
        total += bytes.len();
        if bytes.len() as u64 > ARGS_LIMIT || total > 512 * 1024 {
            return Err("Лимит 128 КиБ на файл, 512 КиБ на все импорты".into());
        }
        std::str::from_utf8(&bytes).map_err(|_| "Нужен файл UTF-8 без повреждённых символов")?;
        registry.copies.push(projection(upload.id, &bytes));
    }
    let catalog = parse_catalog(input.catalog.as_bytes()).map_err(|e| e.to_string())?;
    if objects(&catalog) > 512 {
        return Err("До 512 объектов в каталоге".into());
    }
    let base = parse_catalog(BASE)
        .and_then(|c| c.resolve(&registry))
        .map_err(|e| e.to_string())?;
    let engine = catalog.resolve(&registry).map_err(|e| e.to_string())?;
    let explanation = input
        .query
        .as_ref()
        .map(|q| engine.explain(q.as_bytes()))
        .transpose()
        .map_err(|e| e.to_string())?;
    report_json(&Report {
        copies: &registry,
        project: engine.project(),
        diff: plan::diff(&base, &engine),
        explanation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn run(c: &Value, copies: Value) -> Result<Value, String> {
        let body = json!({"catalog":c.to_string(),"copies":copies,"query":r#"{"transport":"tcp","port":443,"domain":"youtube.com"}"#});
        evaluate(body.to_string().as_bytes()).map(|out| serde_json::from_slice(&out).unwrap())
    }
    fn file(id: &str, b: &[u8]) -> Value {
        json!({"id":id,"data":BASE64.encode(b)})
    }
    #[test]
    fn shared_snapshot_and_safe_projection() {
        let mut c: Value = serde_json::from_slice(BASE).unwrap();
        let copy = file(
            "x",
            b"--filter-tcp=443 --hostlist=secret.invalid --new --filter-tcp=443",
        );
        c["strategies"][0]["copy_id"] = json!("x");
        c["strategies"][1]["copy_id"] = json!("x");
        let r = run(&c, json!([copy])).unwrap();
        assert_eq!(r["diff"]["changes"].as_array().unwrap().len(), 3);
        assert_eq!(r["explanation"]["outcome"]["strategy"]["copy_id"], "x");
        assert_eq!(r["project"]["profiles"][1]["strategy"]["group"], 2);
        assert!(!r.to_string().contains("secret.invalid"));
        assert!(!r.to_string().contains(copy["data"].as_str().unwrap()));
        c["strategies"][0]["group"] = json!(3);
        assert!(run(&c, json!([copy])).is_err());
        c["strategies"][0]["group"] = json!(1);
        let partial = file("x", b"--filter-tcp=443 --unknown=private");
        assert!(run(&c, json!([partial])).is_err());
        let base: Value = serde_json::from_slice(BASE).unwrap();
        assert_eq!(
            run(&base, json!([partial])).unwrap()["copies"]["copies"][1]["parse"],
            "partial"
        );
    }
    #[test]
    fn inactive_declarations_and_order_are_distinct() {
        let mut c: Value = serde_json::from_slice(BASE).unwrap();
        let mut disabled = c["bindings"][0].clone();
        disabled["id"] = json!("disabled");
        disabled["enabled"] = json!(false);
        c["bindings"].as_array_mut().unwrap().push(disabled.clone());
        c["strategies"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"unused","copy_id":"demo","group":1}));
        assert_eq!(run(&c, json!([])).unwrap()["diff"]["changes"], json!([]));
        c["strategies"].as_array_mut().unwrap().pop();
        c["bindings"].as_array_mut().unwrap().pop();
        assert_eq!(run(&c, json!([])).unwrap()["diff"]["changes"], json!([]));
        c["bindings"].as_array_mut().unwrap().swap(0, 3);
        let result = run(&c, json!([])).unwrap();
        assert_eq!(result["diff"]["changes"], json!([]));
        assert_eq!(
            result["diff"]["evaluation_order"][0]["after"][0],
            "discord-web"
        );
        // 2 services + 4 components + 3 lists + 4 strategies + 5 rules.
        for n in 0..494 {
            disabled["id"] = json!(format!("off-{n}"));
            c["bindings"].as_array_mut().unwrap().push(disabled.clone());
        }
        assert!(run(&c, json!([])).is_ok());
        disabled["id"] = json!("too-many");
        c["bindings"].as_array_mut().unwrap().push(disabled);
        assert!(run(&c, json!([])).unwrap_err().contains("512"));
    }

    #[test]
    fn limits_and_utf8() {
        let c: Value = serde_json::from_slice(BASE).unwrap();
        for copies in [
            json!([file("demo", DEMO)]),
            json!([file("x", DEMO), file("x", DEMO)]),
            json!([file("x", &[255])]),
            json!([file("x", &vec![32; 131073])]),
        ] {
            assert!(run(&c, copies).is_err());
        }
        let mut files: Vec<_> = (0..15).map(|i| file(&i.to_string(), DEMO)).collect();
        assert!(run(&c, json!(files)).is_ok());
        files.push(file("more", DEMO));
        assert!(run(&c, json!(files)).is_err());
        let mut files: Vec<_> = (0..4)
            .map(|i| file(&i.to_string(), &vec![32; 131072]))
            .collect();
        assert!(run(&c, json!(files)).is_ok());
        files.push(file("more", b"x"));
        assert!(run(&c, json!(files)).is_err());
        let groups = "--filter-tcp=443 --new ".repeat(32) + "--filter-tcp=443";
        assert_eq!(
            run(&c, json!([file("x", groups.as_bytes())])).unwrap()["copies"]["copies"][1]["parse"],
            "unavailable"
        );
    }
}
