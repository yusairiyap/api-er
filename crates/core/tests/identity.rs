//! Who a request says it is: cookies and OAuth 2, against a small shop on this computer.

use api_er_core::cookies::{Cookie, Jar};
use api_er_core::http::HttpDefaults;
use api_er_core::oauth::{self, Token, Tokens};
use api_er_core::runner::{FunctionalSpec, Plan, functional};
use api_er_core::send::{Job, send};
use api_er_core::vars::Scope;
use api_er_core::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What came in: method, path with its query, head, body.
type Seen = Arc<Mutex<Vec<(String, String, String, String)>>>;

/// `/token` hands out numbered tokens, `/login` a cookie, `/old` redirects with one.
async fn shop(lasts: u32) -> (String, Seen) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Seen::default();
    let all = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let all = all.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut b = [0u8; 4096];
                let (head, body) = loop {
                    let n = s.read(&mut b).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&b[..n]);
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let long = head.lines().find_map(|l| {
                        l.to_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok()
                    });
                    if body.len() >= long.unwrap_or(0) {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let mut words = head.split(' ');
                let (method, path) = (words.next().unwrap(), words.next().unwrap());
                let nth = {
                    let mut all = all.lock().unwrap();
                    all.push((method.into(), path.into(), head.clone(), body.clone()));
                    all.iter().filter(|s| s.1 == "/token").count()
                };
                let form: HashMap<_, _> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
                let (status, more, out) = match path {
                    "/token" if form.get("refresh_token").is_some_and(|r| r == "stale") => {
                        ("400 Bad Request", "", r#"{"error":"invalid_grant"}"#.to_owned())
                    }
                    "/token" => (
                        "200 OK",
                        "",
                        format!(
                            r#"{{"access_token":"t{nth}","token_type":"Bearer","expires_in":{lasts},"refresh_token":"r{nth}"}}"#
                        ),
                    ),
                    "/login" => ("200 OK", "Set-Cookie: visit=ada; Path=/; HttpOnly\r\n", String::new()),
                    "/old" => {
                        ("302 Found", "Set-Cookie: moved=1; Path=/\r\nLocation: /new\r\n", String::new())
                    }
                    _ => ("200 OK", "", String::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    out.len()
                );
                let _ = s.write_all((head + &out).as_bytes()).await;
            });
        }
    });
    (url, seen)
}

fn header(head: &str, name: &str) -> Option<String> {
    let line = head.lines().find(|l| l.to_lowercase().starts_with(&format!("{name}:")))?;
    Some(line.split_once(':')?.1.trim().to_owned())
}

fn ask(url: String, auth: Auth, d: &HttpDefaults) -> Job {
    Job::new(Request { url, auth, ..Default::default() }, Inherited::default(), Scope::default(), d.clone())
}

#[tokio::test]
async fn cookies_are_shared_shown_and_forgotten() {
    let (url, seen) = shop(60).await;
    let d = HttpDefaults::default();
    let (x, _) = send(ask(format!("{url}/login"), Auth::None, &d)).await;
    assert_eq!(x.error, None);
    // Another client, as the options differ: the cookies are the same.
    let mut j = ask(format!("{url}/me"), Auth::None, &d);
    j.request.options.follow_redirects = Some(false);
    let (x, _) = send(j).await;
    assert_eq!(header(&seen.lock().unwrap()[1].2, "cookie").as_deref(), Some("visit=ada"));
    // What went out is what is shown.
    assert!(x.sent.headers.contains(&("Cookie".into(), "visit=ada".into())), "{:?}", x.sent.headers);
    // Set on the way of a redirect, it is there for the next step.
    send(ask(format!("{url}/old"), Auth::None, &d)).await;
    let last = seen.lock().unwrap().last().unwrap().clone();
    assert_eq!((last.1.as_str(), header(&last.2, "cookie").as_deref()), ("/new", Some("visit=ada; moved=1")));
    // One's own header wins, alone.
    let mut j = ask(format!("{url}/me"), Auth::None, &d);
    j.request.headers.push(Param::new("Cookie", "mine=1"));
    let (x, _) = send(j).await;
    assert_eq!(header(&seen.lock().unwrap().last().unwrap().2, "cookie").as_deref(), Some("mine=1"));
    assert_eq!(x.sent.headers.iter().filter(|h| h.0 == "Cookie").count(), 1);

    d.jar.clear(None);
    http::reset_clients();
    send(ask(format!("{url}/me"), Auth::None, &d)).await;
    assert_eq!(header(&seen.lock().unwrap().last().unwrap().2, "cookie"), None);
    // By hand works at once, and another jar knows nothing of it.
    let domain = "127.0.0.1".into();
    d.jar.put(Cookie { name: "cart".into(), value: "7".into(), domain, ..Default::default() });
    send(ask(format!("{url}/me"), Auth::None, &d)).await;
    assert_eq!(header(&seen.lock().unwrap().last().unwrap().2, "cookie").as_deref(), Some("cart=7"));
    let other = HttpDefaults { jar: Arc::new(Jar::default()), ..d.clone() };
    send(ask(format!("{url}/me"), Auth::None, &other)).await;
    assert_eq!(header(&seen.lock().unwrap().last().unwrap().2, "cookie"), None);
}

fn client(url: &str) -> OAuth2 {
    OAuth2 {
        grant: Grant::Client,
        token_url: format!("{url}/token"),
        client_id: "{{who}}".into(),
        client_secret: "a b".into(),
        scope: "orders".into(),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_gets_one_token_for_many_requests() {
    let (url, seen) = shop(3600).await;
    let d = HttpDefaults::default();
    let scope = Scope { env: [("who".into(), "shop".into())].into(), ..Default::default() };
    let o = client(&url);
    let inherited = Inherited { auth: Some(Auth::OAuth2(Box::new(o.clone()))), ..Default::default() };
    let r = Request { url: format!("{url}/orders"), ..Default::default() };
    let plan = Plan { items: vec![(r, inherited)], scope: scope.clone(), defaults: d.clone() };
    let spec = FunctionalSpec {
        iterations: 20,
        delay_ms: 0,
        stop_on_error: false,
        parallel: 10,
        warm_up: false,
        data: vec![],
    };
    functional(plan, spec, Default::default(), |_| {}).await;
    let seen = seen.lock().unwrap();
    let asked: Vec<_> = seen.iter().filter(|s| s.1 == "/token").collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].3, "grant_type=client_credentials&scope=orders");
    assert_eq!(header(&asked[0].2, "authorization").as_deref(), Some("Basic c2hvcDphK2I="));
    let sent: Vec<_> = seen.iter().filter(|s| s.1 == "/orders").collect();
    assert_eq!(sent.len(), 20);
    assert!(sent.iter().all(|s| header(&s.2, "authorization").as_deref() == Some("Bearer t1")));
    // Copied as code it is the same token, and without one a hint.
    let known = oauth::as_known(&Auth::OAuth2(Box::new(o.clone())), &scope, &d.tokens);
    assert_eq!(known, Auth::Bearer { token: "t1".into() });
    d.tokens.forget(&o, &scope);
    let known = oauth::as_known(&Auth::OAuth2(Box::new(o)), &scope, &d.tokens);
    assert_eq!(known, Auth::Bearer { token: "<access token>".into() });
}

#[tokio::test]
async fn a_token_that_is_over_is_renewed() {
    let (url, seen) = shop(3600).await;
    let d = HttpDefaults::default();
    let scope = Scope::default();
    let mut o = client(&url);
    (o.grant, o.username, o.password, o.in_body) = (Grant::Password, "ada".into(), "tea & milk".into(), true);
    let auth = Auth::OAuth2(Box::new(o.clone()));
    let (x, _) = send(ask(format!("{url}/a"), auth.clone(), &d)).await;
    assert_eq!(x.error, None);
    assert!(x.console[0].text.contains("New access token from"), "{:?}", x.console);
    let first = seen.lock().unwrap()[0].3.clone();
    assert!(first.contains("username=ada&password=tea+%26+milk&scope=orders"), "{first}");
    assert!(first.ends_with("client_id=%7B%7Bwho%7D%7D&client_secret=a+b"), "{first}");

    // Pretend an hour went by.
    let late = |refresh: &str| {
        let id = d.tokens.lasting().into_keys().next().unwrap();
        let past = chrono::Local::now() - chrono::TimeDelta::hours(1);
        let t = Token { access: "old".into(), refresh: refresh.into(), expires: Some(past), at: None };
        HttpDefaults { tokens: Arc::new(Tokens::new([(id, t)].into())), ..d.clone() }
    };
    let bearer = |seen: &Seen| header(&seen.lock().unwrap().last().unwrap().2, "authorization").unwrap();
    let d2 = late("r1");
    send(ask(format!("{url}/a"), auth.clone(), &d2)).await;
    assert_eq!(bearer(&seen), "Bearer t2");
    assert!(seen.lock().unwrap()[2].3.starts_with("grant_type=refresh_token&refresh_token=r1&"));
    assert_eq!(d2.tokens.of(&o, &scope).unwrap().refresh, "r2");
    // Refused, it asks from the start again: the password is still there.
    send(ask(format!("{url}/a"), auth, &late("stale"))).await;
    assert_eq!(bearer(&seen), "Bearer t4");

    // One's own header needs no token at all.
    let mut j = ask(format!("{url}/a"), Auth::OAuth2(Box::new(o)), &HttpDefaults::default());
    j.request.headers.push(Param::new("authorization", "mine"));
    let before = seen.lock().unwrap().len();
    send(j).await;
    assert_eq!((bearer(&seen).as_str(), seen.lock().unwrap().len()), ("mine", before + 1));
}

/// What a browser does with the address it is given.
async fn visit(url: &str) -> String {
    let u = url::Url::parse(url).unwrap();
    let to = (u.host_str().unwrap().to_owned(), u.port().unwrap());
    let mut c = tokio::net::TcpStream::connect(to).await.unwrap();
    let path = &u[url::Position::BeforePath..];
    c.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
    let mut out = String::new();
    c.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test]
async fn someone_signs_in_with_the_browser() {
    let (url, seen) = shop(3600).await;
    let d = HttpDefaults::default();
    let scope = Scope::default();
    let mut o = client(&url);
    o.grant = Grant::Browser;
    o.auth_url = "https://id.test/authorize?prompt=login".into();
    o.client_secret = String::new();
    // Nobody signed in: it says so, and does not open anything by itself.
    let auth = Auth::OAuth2(Box::new(o.clone()));
    let (x, _) = send(ask(format!("{url}/a"), auth.clone(), &d)).await;
    assert!(x.error.unwrap().contains("Sign in") && seen.lock().unwrap().is_empty());

    let go = |answer: &'static str| {
        let (o, scope, d) = (o.clone(), scope.clone(), d.clone());
        async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let browser = async {
                let page: String = rx.await.unwrap();
                let q: HashMap<_, _> = url::Url::parse(&page).unwrap().query_pairs().into_owned().collect();
                let back = &q["redirect_uri"];
                // Someone else on this computer tries first.
                let other = visit(&format!("{back}?code=evil&state=guess")).await;
                assert!(other.starts_with("HTTP/1.1 404"), "{other}");
                let shown = visit(&format!("{back}?{answer}&state={}", q["state"])).await;
                (q, shown)
            };
            let (t, seen) =
                tokio::join!(oauth::sign_in(&o, &scope, &d, move |page| tx.send(page).unwrap()), browser);
            (t, seen)
        }
    };
    let (t, (q, shown)) = go("code=abc").await;
    assert_eq!(t.unwrap().access, "t1");
    assert!(shown.contains("You are signed in"), "{shown}");
    assert_eq!(
        (q["prompt"].as_str(), q["response_type"].as_str(), q["scope"].as_str()),
        ("login", "code", "orders")
    );
    assert_eq!((q["code_challenge_method"].as_str(), q["code_challenge"].len()), ("S256", 43));
    let form: HashMap<_, _> =
        url::form_urlencoded::parse(seen.lock().unwrap()[0].3.as_bytes()).into_owned().collect();
    assert_eq!((form["code"].as_str(), &form["redirect_uri"]), ("abc", &q["redirect_uri"]));
    // The server can check that whoever asks is who started it.
    use base64::Engine as _;
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(form["code_verifier"].as_bytes());
    assert_eq!(base64::prelude::BASE64_URL_SAFE_NO_PAD.encode(hash), q["code_challenge"]);
    let (x, _) = send(ask(format!("{url}/a"), auth, &d)).await;
    assert_eq!(
        (x.error, x.sent.headers.contains(&("Authorization".into(), "Bearer t1".into()))),
        (None, true)
    );

    let (t, _) = go("error=access_denied&error_description=Not+today").await;
    assert_eq!(t.unwrap_err().to_string(), "The sign-in was refused: access_denied: Not today");
    assert!(d.tokens.of(&o, &scope).is_some(), "the one before stays");

    let bad = OAuth2 { auth_url: "file:///c:/x.exe".into(), ..o };
    let opened = oauth::sign_in(&bad, &scope, &d, |_| panic!("opened it")).await;
    assert!(opened.unwrap_err().to_string().contains("https://"));
}
