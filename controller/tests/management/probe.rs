use super::*;

const ROUTE: &str = "probe/replay";

fn slow(lab: &Lab) -> TcpStream {
    let mut stream = TcpStream::connect(&lab.addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    write!(stream,"POST /api/v1/management/{ROUTE} HTTP/1.1\r\nHost: {0}\r\nOrigin: http://{0}\r\nAuthorization: Bearer {1}\r\nContent-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: 50\r\nConnection: close\r\n\r\n",lab.addr,lab.token).unwrap();
    let mut ack = [0; 25];
    stream.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream
}

#[test]
fn replay_is_bounded_authenticated_and_independent() {
    let dir = std::env::temp_dir().join(format!("bnc-probe-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut lab = Lab {
        dir,
        addr: String::new(),
        child: None,
        token: String::new(),
    };
    lab.start();
    for op in [
        "capabilities",
        "start",
        "status",
        "stop",
        "result",
        "clear",
        "decide",
    ] {
        let mut stream = TcpStream::connect(&lab.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(stream,"POST /api/v1/probe/{op} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",lab.addr).unwrap();
        let mut head = [0; 12];
        stream.read_exact(&mut head).unwrap();
        assert_eq!(&head, b"HTTP/1.1 404");
    }
    let data: Value = serde_json::from_str(include_str!(
        "../../../docs/examples/probe_replay/home.json"
    ))
    .unwrap();
    let state = lab.state();
    let db = lab.dir.join("local/m3f7");
    assert!(!db.exists());
    let expected = lab.call(ROUTE, data.clone(), 200);
    assert_eq!(expected["tested"], false);
    assert!(!db.exists());
    fs::write(&db, b"unavailable").unwrap();
    lab.call("library/state", Value::Null, 503);
    assert_eq!(lab.call(ROUTE, data.clone(), 200), expected);
    fs::remove_file(db).unwrap();
    let library = || {
        (
            lab.call("library/state", Value::Null, 200),
            lab.call("library/list", json!({}), 200),
        )
    };
    let before = library();
    let mut first = slow(&lab);
    let second = slow(&lab);
    lab.request(ROUTE, json!({}), 401, "wrong", "", &lab.addr);
    lab.call(ROUTE, data.clone(), 429);
    assert_eq!(lab.state(), state);
    drop(second);
    let mut response = String::new();
    first.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 408")
            && response.contains("no-store")
            && response.contains("\"timeout\"")
    );
    assert_eq!(lab.call(ROUTE, data, 200), expected);
    assert_eq!(library(), before);
    assert_eq!(lab.state(), state);
}

#[tokio::test]
async fn read_only_routes_exclude_replay() {
    use axum::{body::Body, http::Request};
    use brume_controller::{
        api,
        collector::{Collector, Scenario},
    };
    use tower::ServiceExt;
    // Frozen snapshots only; never initialize a platform collector.
    let snapshots = Collector::new(Scenario::Demo).unwrap().subscribe();
    for app in [
        api::router(),
        api::with_snapshots(snapshots.clone()),
        api::openwrt(snapshots, Ok(None)),
    ] {
        for op in [
            "capabilities",
            "start",
            "status",
            "stop",
            "result",
            "clear",
            "decide",
        ] {
            let req = Request::post(format!("/api/v1/probe/{op}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 404);
        }
        let res = app
            .oneshot(
                Request::post("/api/v1/management/probe/replay")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), 404);
    }
}
