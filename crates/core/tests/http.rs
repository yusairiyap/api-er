//! End to end over real sockets against a tiny local server.

use api_er_core::http::HttpDefaults;
use api_er_core::runner::*;
use api_er_core::send::{Job, send};
use api_er_core::vars::Scope;
use api_er_core::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Echoes the request back as JSON. `/slow` waits, `/bad` is a 500, `/go` redirects.
async fn server() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut b = [0u8; 4096];
                loop {
                    let head = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        match s.read(&mut b).await {
                            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                            _ => return,
                        }
                    };
                    let text = String::from_utf8_lossy(&buf[..head]).into_owned();
                    let len = text
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    while buf.len() < head + len {
                        let n = s.read(&mut b).await.unwrap();
                        buf.extend_from_slice(&b[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[head..head + len]).into_owned();
                    buf.drain(..head + len);
                    let path = text.split(' ').nth(1).unwrap().to_owned();
                    if path.starts_with("/slow") {
                        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    }
                    let (code, extra) = match path.as_str() {
                        "/bad" => ("500 Internal Server Error", ""),
                        "/go" => ("302 Found", "Location: /landed\r\n"),
                        _ => ("200 OK", "X-Demo: yes\r\n"),
                    };
                    let out = serde_json::json!({"head": text, "path": path, "body": body}).to_string();
                    let msg = format!(
                        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{out}",
                        out.len()
                    );
                    if s.write_all(msg.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

fn job(r: Request, url: &str) -> Job {
    let mut scope = Scope::default();
    scope.env.insert("url".into(), url.into());
    Job::new(r, Inherited::default(), scope, HttpDefaults { proxy: String::new(), ..Default::default() })
}

fn get(path: &str) -> Request {
    Request { url: format!("{{{{url}}}}{path}"), ..Default::default() }
}

#[tokio::test]
async fn scripts_variables_and_body_reach_the_wire() {
    let url = server().await;
    let mut r = get("/pay?a={{x}}");
    r.method = "POST".into();
    r.headers.push(Param::new("X-Id", "{{id}}"));
    r.body = Body::Raw { text: r#"{"n": {{x}}}"#.into(), lang: RawLang::Json };
    r.scripts.pre = "pm.environment.set('x', 5); pm.variables.set('id', 'abc'); pm.request.headers.add({key:'X-Late', value:'{{x}}'})".into();
    r.scripts.post = r#"
        pm.test("ok", () => { pm.response.to.have.status(200); pm.response.to.have.header("X-Demo", "yes"); });
        pm.sendRequest(pm.environment.get("url") + "/second", (e, res) => pm.environment.set("second", res.json().path));
    "#.into();
    let (x, scope) = send(job(r, &url)).await;
    assert_eq!(x.error, None);
    assert!(x.ok(), "{:?}", x.tests);
    let v: serde_json::Value = serde_json::from_slice(&x.response.as_ref().unwrap().body).unwrap();
    assert_eq!(v["path"], "/pay?a=5");
    assert_eq!(v["body"], r#"{"n": 5}"#);
    let head = v["head"].as_str().unwrap();
    assert!(head.contains("X-Id: abc") && head.contains("X-Late: 5"), "{head}");
    assert!(head.contains("Content-Type: application/json"));
    assert_eq!(scope.env["second"], "/second");
    assert!(x.timing.total_ms >= x.timing.wait_ms && x.timing.connect_ms > 0.0);
    let log = transcript::full(&x, true);
    assert!(log.contains("--- Response ---\nHTTP/1.1 200 OK") && log.contains("[PASS] ok"));
}

/// A reference id made in the script, then a signature over the finished body.
#[tokio::test]
async fn pre_request_sees_the_request_as_written() {
    let url = server().await;
    let mut r = get("/sign");
    r.method = "POST".into();
    r.body = Body::Raw { text: r#"{"ref":"{{ref}}","sig":"{{sig}}"}"#.into(), lang: RawLang::Json };
    r.scripts.pre = r#"
        var moment = require('moment');
        const ref = pm.variables.get("ref") == "old" ? moment().format("YYYYMMDD") + "-1" : "wrong";
        pm.environment.set("ref", ref);
        const raw = pm.variables.replaceIn(pm.request.body.raw);
        pm.environment.set("sig", raw.includes(ref) ? CryptoJS.MD5(raw).toString().length : "stale");
        pm.request.headers.add({ key: "X-Ref", value: "{{ref}}" });
    "#
    .into();
    let mut j = job(r, &url);
    j.scope.env.insert("ref".into(), "old".into());
    let (x, scope) = send(j).await;
    assert_eq!(x.error, None);
    let v: serde_json::Value = serde_json::from_slice(&x.response.unwrap().body).unwrap();
    let id = &scope.env["ref"];
    assert!(id.ends_with("-1"));
    assert_eq!(v["body"], format!(r#"{{"ref":"{id}","sig":"32"}}"#));
    let head = v["head"].as_str().unwrap();
    assert!(
        head.contains(&format!("X-Ref: {id}")) && head.contains("Content-Type: application/json"),
        "{head}"
    );
}

/// One folder script that builds the body of every request below it, by request name.
#[tokio::test]
async fn folder_scripts_know_which_request_they_run_for() {
    let url = server().await;
    let mut r = get("/orders/create");
    r.name = "Create order".into();
    r.method = "POST".into();
    r.headers.push(Param::new("sku", "A1"));
    r.body = Body::Raw { text: "{{rawBody}}".into(), lang: RawLang::Text };
    let id = r.id.clone();
    let mut folder = Folder::new("Orders");
    folder.scripts.pre = r#"
        switch (String(request.name)) {
            case 'Create order': var obj = { sku: request.headers['sku'], step: request.url.split('/').pop() }; break;
        }
        pm.variables.set('rawBody', JSON.stringify(obj));
    "#
    .into();
    folder.scripts.post = "pm.test(request.name + '|' + (request.id === pm.info.requestId), () => {})".into();
    folder.items.push(Item::Request(Box::new(r.clone())));
    let mut c = Collection::new("Shop");
    c.root.items.push(Item::Folder(folder));

    let mut j = job(r, &url);
    j.inherited = c.inherited(&id);
    let (x, _) = send(j).await;
    assert_eq!(x.error, None);
    let v: serde_json::Value = serde_json::from_slice(&x.response.unwrap().body).unwrap();
    assert_eq!(v["body"], r#"{"sku":"A1","step":"create"}"#);
    assert_eq!(x.tests[0].name, "Create order|true");
}

#[tokio::test]
async fn timeouts_redirects_and_refusals_are_explained() {
    let url = server().await;
    let mut slow = get("/slow");
    slow.options.timeout_ms = Some(50);
    assert_eq!(send(job(slow, &url)).await.0.error.unwrap(), "No response within 50 ms");

    let (x, _) = send(job(get("/go"), &url)).await;
    assert!(x.response.unwrap().text().contains("/landed"));
    let mut stay = get("/go");
    stay.options.follow_redirects = Some(false);
    assert_eq!(send(job(stay, &url)).await.0.status(), 302);

    let (x, _) = send(job(get(""), "http://127.0.0.1:1")).await;
    assert!(x.error.unwrap().to_lowercase().contains("connect"));
}

#[tokio::test]
async fn functional_run_carries_variables_and_stops() {
    let url = server().await;
    let mut a = get("/a");
    a.scripts.post = "pm.environment.set('n', String(+(pm.environment.get('n') || 0) + 1))".into();
    let plan = |items: Vec<Request>| Plan {
        items: items.into_iter().map(|r| (r, Inherited::default())).collect(),
        scope: job(get(""), &url).scope,
        defaults: HttpDefaults::default(),
    };
    let spec = FunctionalSpec {
        iterations: 3,
        delay_ms: 0,
        stop_on_error: true,
        parallel: 1,
        warm_up: false,
        data: vec![],
    };
    let seen = Arc::new(Mutex::new(vec![]));
    let s = seen.clone();
    let scope = functional(plan(vec![a, get("/b/{{n}}")]), spec.clone(), Cancel::default(), move |e| {
        s.lock().unwrap().push(match e {
            Event::Started { iteration, item, .. } => (iteration, item, String::new()),
            Event::Done { iteration, item, exchange } => (iteration, item, exchange.sent.url),
        })
    })
    .await;
    assert_eq!(scope.env["n"], "3");
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    // Each is announced before it goes out.
    assert_eq!((seen.len(), &seen[10]), (12, &(2, 1, String::new())));
    assert!(seen[11].2.ends_with("/b/3"));

    let n = Arc::new(Mutex::new(0));
    let c = n.clone();
    functional(plan(vec![get("/bad"), get("/b")]), spec, Cancel::default(), move |e| {
        *c.lock().unwrap() += matches!(e, Event::Done { .. }) as usize
    })
    .await;
    assert_eq!(*n.lock().unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_warm_up_goes_first_and_alone() {
    let url = server().await;
    let plan = |path| Plan {
        items: vec![(get(path), Inherited::default())],
        scope: job(get(""), &url).scope,
        defaults: HttpDefaults::default(),
    };
    let spec = FunctionalSpec {
        iterations: 4,
        delay_ms: 0,
        stop_on_error: false,
        parallel: 4,
        warm_up: true,
        data: vec![],
    };
    let seen = Arc::new(Mutex::new(vec![]));
    let s = seen.clone();
    functional(plan("/slow"), spec, Cancel::default(), move |e| {
        s.lock().unwrap().push(match e {
            Event::Started { iteration, .. } => (iteration, false),
            Event::Done { iteration, .. } => (iteration, true),
        })
    })
    .await;
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    // Answered before the others go out, and those still go out together.
    assert_eq!(seen[..5], [(0, false), (0, true), (1, false), (2, false), (3, false)]);

    // Under load it comes on top and leaves no trace, in the time either.
    let stats = Arc::new(Mutex::new(LoadStats::default()));
    let spec = LoadSpec { users: 2, load: Load::Requests(4), ramp_s: 0, think_ms: 0, warm_up: true };
    let began = std::time::Instant::now();
    load(plan("/slow"), spec, Cancel::default(), stats.clone()).await;
    let took = began.elapsed().as_secs_f64();
    let s = stats.lock().unwrap();
    assert_eq!((s.total.count(), s.warming, s.done), (4, false, true));
    assert!(took - s.elapsed_s > 0.25, "{took} {}", s.elapsed_s);
}

#[tokio::test(flavor = "multi_thread")]
async fn load_test_counts_every_request() {
    let url = server().await;
    let plan = Plan {
        items: [get("/a"), get("/bad")].map(|r| (r, Inherited::default())).to_vec(),
        scope: job(get(""), &url).scope,
        defaults: HttpDefaults::default(),
    };
    let stats = Arc::new(Mutex::new(LoadStats::default()));
    let spec = LoadSpec { users: 8, load: Load::Requests(400), ramp_s: 0, think_ms: 0, warm_up: false };
    load(plan, spec, Cancel::default(), stats.clone()).await;
    let s = stats.lock().unwrap();
    assert!(s.done);
    assert_eq!(s.total.count(), 400);
    assert_eq!(s.errors, s.statuses[&500]);
    assert_eq!(s.statuses.values().sum::<u64>(), 400);
    assert_eq!(s.failures[0].0, "HTTP 500");
    assert_eq!(s.ticks.iter().map(|t| t.latency.count()).sum::<u64>(), 400);
}
