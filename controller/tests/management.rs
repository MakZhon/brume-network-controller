//! End-to-end loopback test, including a real orphaned recovery process.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "management/isolation.rs"]
mod isolation;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "management/probe.rs"]
mod probe;

use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Lab {
    dir: PathBuf,
    addr: String,
    child: Option<Child>,
    token: String,
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.kill();
        let _ = fs::remove_dir_all(&self.dir);
    }
}
impl Lab {
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            child.wait().unwrap();
        }
    }
    fn start(&mut self) {
        self.addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .to_string();
        self.child = Some(
            Command::new(env!("CARGO_BIN_EXE_brume-controller"))
                .current_dir(&self.dir)
                .env("BNC_MODE", "manage-local")
                .env("BNC_LISTEN", &self.addr)
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let start = Instant::now();
        let path = self.dir.join("local/m3c/token");
        loop {
            if let Ok(text) = fs::read_to_string(&path)
                && text.trim() != self.token
            {
                self.token = text.trim().into();
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "startup failed");
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(self.token.len(), 64);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    fn request(
        &self,
        path: &str,
        body: Value,
        status: u16,
        token: &str,
        origin: &str,
        host: &str,
    ) -> Value {
        let mut socket = TcpStream::connect(&self.addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        let (method, body) = if body.is_null() {
            ("GET", String::new())
        } else {
            ("POST", body.to_string())
        };
        write!(socket,"{method} /api/v1/management/{path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n{origin}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        let mut text = String::new();
        socket.read_to_string(&mut text).unwrap();
        assert!(
            text.starts_with(&format!("HTTP/1.1 {status} ")),
            "{path}: {}",
            text.lines().next().unwrap_or_default()
        );
        assert!(text.contains("no-store") && !text.contains(&self.token));
        if status != 200 {
            return Value::Null;
        }
        let data = text.split_once("\r\n\r\n").unwrap().1;
        assert!(!data.contains("--filter") && !data.contains("demo-page.invalid"));
        serde_json::from_str(data).unwrap()
    }
    fn call(&self, path: &str, body: Value, status: u16) -> Value {
        self.request(
            path,
            body,
            status,
            &self.token,
            &format!("Origin: http://{}\r\n", self.addr),
            &self.addr,
        )
    }
    fn state(&self) -> Value {
        self.call("state", Value::Null, 200)["state"].take()
    }
    fn plan(&self) -> Value {
        let p = self.call("preview", json!({"source":"candidate","id":"demo-v2"}), 200);
        assert_eq!(p["to"]["groups"][2]["filters"][0]["protocol"], "UDP");
        json!({"plan":p["plan"]})
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn draft_is_authenticated_bounded_and_stateless() {
    let dir = std::env::temp_dir().join(format!("bnc-draft-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut lab = Lab {
        dir,
        addr: String::new(),
        child: None,
        token: String::new(),
    };
    lab.start();
    let root = lab.dir.join("local/m3c");
    let initial = snapshot_files(&root);
    let mut body =
        json!({"catalog":include_str!("../../docs/examples/m3f2/demo.json"),"copies":[]});
    lab.request("draft", body.clone(), 401, "wrong", "", &lab.addr);
    lab.request(
        "draft",
        body.clone(),
        403,
        &lab.token,
        "",
        "example.invalid",
    );
    lab.request(
        "draft",
        body.clone(),
        403,
        &lab.token,
        "Origin: null\r\n",
        &lab.addr,
    );
    lab.call("draft?debug=1", body.clone(), 403);
    lab.call("preview", body.clone(), 413);
    assert_eq!(
        lab.call("draft", body.clone(), 200)["project"]["profiles"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    body["copies"] = json!([{"id":"extra","data":data_encoding::BASE64.encode(b"--filter-tcp=443 --hostlist=demo-page.invalid")}]);
    let report = lab.call("draft", body.clone(), 200);
    assert_eq!(report["copies"]["copies"][1]["groups"][0]["hostlist"], true);
    assert_eq!(report["diff"]["changes"], json!([]));
    body["copies"] = json!([]);
    assert_eq!(
        lab.call("draft", body, 200)["copies"]["copies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // JSON string quotes count toward the exact transport limit.
    lab.call("draft", json!("x".repeat(2 * 1024 * 1024 - 2)), 422);
    lab.call("draft", json!("x".repeat(2 * 1024 * 1024 - 1)), 413);
    assert!(snapshot_files(&root) == initial);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn snapshot_files(dir: &std::path::Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            out.extend(snapshot_files(&path));
        } else {
            out.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    out
}

#[test]
fn authenticated_local_switch_survives_api_loss() {
    let dir = std::env::temp_dir().join(format!("bnc-stand-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut lab = Lab {
        dir,
        addr: String::new(),
        child: None,
        token: String::new(),
    };
    lab.start();
    let root = lab.dir.join("local/m3c");
    lab.request("state", Value::Null, 401, "wrong", "", &lab.addr);
    lab.request("state", Value::Null, 403, &lab.token, "", "example.invalid");
    for origin in ["", "Origin: null\r\n", "Origin: http://example.invalid\r\n"] {
        lab.request("preview", json!({}), 403, &lab.token, origin, &lab.addr);
    }
    lab.call(
        "preview",
        json!({"source":"candidate","id":"demo-v2","path":"other"}),
        400,
    );
    assert_eq!(lab.state()["active"]["id"], "demo-v1");
    assert!(
        lab.call("preview", json!({"source":"candidate","id":"demo-v1"}), 200)["plan"].is_null()
    );
    let plan = lab.plan();
    let file = root.join("candidates/demo-v2.args");
    let bytes = fs::read(&file).unwrap();
    fs::write(&file, [&bytes[..], b"\n"].concat()).unwrap();
    lab.call("apply", plan, 409);
    fs::write(&file, &bytes).unwrap();
    let plan = lab.plan();
    let other = lab.plan();
    lab.call("apply", plan.clone(), 200);
    lab.call("apply", plan, 409);
    lab.call("apply", other, 409);
    let state = lab.state();
    assert_eq!(state["pending"]["stage"], "waiting");
    assert_eq!(state["active"]["id"], "demo-v2");
    let old = json!({"id":state["pending"]["id"],"generation":state["generation"]});
    lab.call("rollback", old.clone(), 200);
    lab.call("apply", lab.plan(), 200);
    lab.call("confirm", old, 409);
    let s = lab.state();
    lab.call(
        "confirm",
        json!({"id":s["pending"]["id"],"generation":s["generation"]}),
        200,
    );
    lab.kill();
    fs::remove_file(file).unwrap();
    lab.start();
    assert_eq!(lab.state()["confirmed"]["id"], "demo-v2");
    let prev = lab.call("preview", json!({"source":"previous"}), 200);
    lab.call("apply", json!({"plan":prev["plan"]}), 200);
    assert_eq!(lab.state()["active"]["id"], "demo-v1");
    lab.kill();
    let started = Instant::now();
    loop {
        let m: Value =
            serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
        let state = &m["state"];
        if state["pending"].is_null() {
            assert_eq!(state["active"]["id"], "demo-v2");
            assert_eq!(state["history"][0]["outcome"], "expired");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(67));
        thread::sleep(Duration::from_millis(500));
    }
}

#[tokio::test]
async fn read_only_router_has_no_management_actions() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let response = brume_controller::api::router()
        .oneshot(
            Request::post("/api/v1/management/apply")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
}
