//! Only authenticated draft requests. The fixture's addresses are JSON data.
use super::*;
use std::collections::BTreeMap;

const BASE: &str = include_str!("../../../docs/examples/m3f2/demo.json");
const COPY: &[u8] = include_bytes!("../../../docs/examples/m3f2/copies/demo.args");
const MATRIX: &str = include_str!("../../../docs/examples/m3f5/matrix.json");
const VIDEO: &str = "youtube-video-tcp";

fn profiles(project: &Value) -> BTreeMap<String, Value> {
    assert_eq!(project["status"], "incomplete");
    assert_eq!(project["device"], "unverified");
    let rows = project["profiles"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    let mut result = BTreeMap::new();
    for row in rows {
        let mut profile = row.clone();
        for field in ["selectors_ref", "exclude_ref"] {
            if let Some(index) = row[field].as_u64() {
                profile[field] = project["selectors"].as_array().unwrap()[index as usize].clone();
            }
        }
        let id = row["binding_id"].as_str().unwrap().to_owned();
        assert!(result.insert(id, profile).is_none());
    }
    result
}

#[test]
fn m3f5_video_tcp_matrix() {
    let dir = std::env::temp_dir().join(format!("bnc-m3f5-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut lab = Lab {
        dir,
        addr: String::new(),
        child: None,
        token: String::new(),
    };
    lab.start();
    let initial = snapshot_files(&lab.dir);
    let base: Value = serde_json::from_str(BASE).unwrap();
    let cases: Vec<Value> = serde_json::from_str(MATRIX).unwrap();
    assert_eq!(cases.len(), 10);
    let extra = json!({"id":"video-alt","data":data_encoding::BASE64.encode(COPY)});
    let mut imported = base.clone();
    imported["strategies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"video-alt-tcp","copy_id":"video-alt","group":1}));
    let mut assigned = imported.clone();
    let target = assigned["bindings"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["id"] == VIDEO)
        .unwrap();
    target["strategy_id"] = json!("video-alt-tcp");
    let mut original = BTreeMap::new();
    for (stage, catalog) in [
        ("base", &base),
        ("import", &imported),
        ("assigned", &assigned),
        ("undo", &imported),
    ] {
        let copies = if stage == "base" {
            json!([])
        } else {
            json!([extra])
        };
        let mut changed = Vec::new();
        for case in &cases {
            let context = format!("{stage} / {} / {}", case["name"], case["query"]);
            let body = json!({"catalog":catalog.to_string(),"copies":copies,"query":case["query"].to_string()});
            let report = lab.call("draft", body, 200);
            let outcome = &report["explanation"]["outcome"];
            let expected = case.get(stage).unwrap_or(&case["expected"]);
            for field in [
                "decision",
                "binding_id",
                "service_id",
                "component_id",
                "strategy",
            ] {
                assert_eq!(outcome[field], expected[field], "{context}: {field}");
            }
            if outcome["strategy"] != case["expected"]["strategy"] {
                changed.push(case["name"].as_str().unwrap());
            }
            let diff = &report["diff"];
            assert!(
                diff.get("evaluation_order").is_none(),
                "{context}: unexpected reorder"
            );
            let changes = diff["changes"].as_array().unwrap();
            assert_eq!(
                changes.len(),
                usize::from(stage == "assigned"),
                "{context}: diff"
            );
            if let Some(change) = changes.first() {
                assert_eq!(change["binding_id"], VIDEO, "{context}");
                assert_eq!(
                    change["fields"],
                    json!(["strategy_id", "action"]),
                    "{context}"
                );
            }
            let projected = profiles(&report["project"]);
            if original.is_empty() {
                original = projected.clone();
            }
            let mut expected_profiles = original.clone();
            if stage == "assigned" {
                let video = expected_profiles.get_mut(VIDEO).unwrap();
                video["strategy"] = json!({"id":"video-alt-tcp","copy_id":"video-alt","group":1});
                video["group_filter"]["group"] = json!(1);
                video["group_filter"]["copy_id"] = json!("video-alt");
            }
            for (id, expected_profile) in expected_profiles {
                assert_eq!(
                    projected.get(&id),
                    Some(&expected_profile),
                    "{context}: profile {id}"
                );
            }
            assert_eq!(
                report["copies"]["copies"].as_array().unwrap().len(),
                if stage == "base" { 1 } else { 2 },
                "{context}"
            );
        }
        assert_eq!(
            changed,
            if stage == "assigned" {
                vec!["video-tcp"]
            } else {
                vec![]
            },
            "{stage}"
        );
        // Avoid printing file contents (including the temporary bearer) on failure.
        assert!(
            snapshot_files(&lab.dir) == initial,
            "{stage}: files changed"
        );
    }
}
