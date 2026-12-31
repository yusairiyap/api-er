//! Runs pre-request and test scripts in QuickJS with a Postman-compatible `pm`.
//! The JavaScript half lives in `prelude.js`.

use crate::http::{HttpDefaults, Prepared, PreparedBody};
use crate::vars::{Scope, VarMap};
use crate::{ConsoleLine, Param, Request, Response, TestResult, Timing};
use anyhow::{Result, anyhow};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use md5::{Digest as _, Md5};
use rquickjs::context::EvalOptions;
use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use std::time::{Duration, Instant};

const PRELUDE: &str = include_str!("prelude.js");
/// Loaded only when a script asks for them.
fn library(name: String) -> Option<&'static str> {
    match name.as_str() {
        "moment" => Some(include_str!("../vendor/moment.min.js")),
        "lodash" => Some(include_str!("../vendor/lodash.min.js")),
        _ => None,
    }
}

/// The name scripts carry in stack traces, to tell their lines from ours.
const SCRIPT: &str = "user-script";
const LIMIT: Duration = Duration::from_secs(20);

/// State shared with the script, passed in and out as JSON.
#[derive(Serialize, Deserialize, Default)]
struct Io {
    globals: VarMap,
    collection: VarMap,
    env: VarMap,
    #[serde(default)]
    env_name: String,
    data: VarMap,
    local: VarMap,
    #[serde(default)]
    request: Option<JsRequest>,
    #[serde(default)]
    response: Option<JsResponse>,
    #[serde(default)]
    tests: Vec<TestResult>,
    #[serde(default)]
    console: Vec<ConsoleLine>,
    #[serde(default)]
    info: Info,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Info {
    pub request_name: String,
    pub request_id: String,
    pub iteration: usize,
    pub iterations: usize,
}

#[derive(Serialize, Deserialize, Clone)]
struct JsRequest {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct JsResponse {
    code: u16,
    status: String,
    headers: Vec<(String, String)>,
    body: String,
    time: f64,
    size: usize,
}

#[derive(Default, Debug)]
pub struct ScriptOutput {
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
    pub error: Option<String>,
}

/// Run one script. Variable changes land in `scope`, request edits in `prepared`.
pub fn run(
    code: &str,
    scope: &mut Scope,
    prepared: Option<&mut Prepared>,
    response: Option<(&Response, &Timing)>,
    info: &Info,
    defaults: &HttpDefaults,
    rt: Option<tokio::runtime::Handle>,
) -> ScriptOutput {
    let mut out = ScriptOutput::default();
    if code.trim().is_empty() {
        return out;
    }
    let io = Io {
        globals: scope.globals.clone(),
        collection: scope.collection.clone(),
        env: scope.env.clone(),
        env_name: scope.env_name.clone(),
        data: scope.data.clone(),
        local: scope.local.clone(),
        request: prepared.as_ref().map(|p| JsRequest {
            method: p.method.clone(),
            url: p.url.clone(),
            headers: p.headers.clone(),
            body: match &p.body {
                PreparedBody::Text(t) => Some(t.clone()),
                _ => None,
            },
        }),
        response: response.map(|(r, t)| JsResponse {
            code: r.status,
            status: r.status_text.clone(),
            headers: r.headers.clone(),
            body: r.text(),
            time: t.total_ms.round(),
            size: r.body.len(),
        }),
        info: info.clone(),
        ..Default::default()
    };
    match eval(code, &io, defaults.clone(), rt) {
        Ok((io, error)) => {
            scope.globals = io.globals;
            scope.collection = io.collection;
            scope.env = io.env;
            scope.local = io.local;
            out.tests = io.tests;
            out.console = io.console;
            out.error = error;
            if let (Some(p), Some(r)) = (prepared, io.request) {
                p.method = r.method;
                p.url = r.url;
                p.headers = r.headers;
                if let Some(b) = r.body {
                    p.body = PreparedBody::Text(b);
                }
            }
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    out
}

fn eval(
    code: &str,
    io: &Io,
    defaults: HttpDefaults,
    rt: Option<tokio::runtime::Handle>,
) -> Result<(Io, Option<String>)> {
    let runtime = Runtime::new()?;
    runtime.set_memory_limit(256 << 20);
    let start = Instant::now();
    runtime.set_interrupt_handler(Some(Box::new(move || start.elapsed() > LIMIT)));
    let ctx = Context::full(&runtime)?;
    let state = serde_json::to_string(io)?;
    ctx.with(|ctx| -> Result<(Io, Option<String>)> {
        let g = ctx.globals();
        let js = |e: rquickjs::Error| anyhow!("Script engine: {e}");
        g.set("__state", state).map_err(js)?;
        g.set("__hash", Function::new(ctx.clone(), hash).map_err(js)?).map_err(js)?;
        g.set("__b64", Function::new(ctx.clone(), b64).map_err(js)?).map_err(js)?;
        g.set("__unb64", Function::new(ctx.clone(), unb64).map_err(js)?).map_err(js)?;
        g.set("__library", Function::new(ctx.clone(), library).map_err(js)?).map_err(js)?;
        g.set("__dynamic", Function::new(ctx.clone(), |n: String| crate::vars::dynamic(&n)).map_err(js)?)
            .map_err(js)?;
        g.set(
            "__send",
            Function::new(ctx.clone(), move |spec: String| send_sync(&spec, &defaults, rt.as_ref()))
                .map_err(js)?,
        )
        .map_err(js)?;
        ctx.eval::<(), _>(PRELUDE).catch(&ctx).map_err(|e| anyhow!("prelude: {e}"))?;

        // A function body, so scripts may use `return` and their own `const pm`.
        let wrapped = format!("(function(){{{code}\n}}).call(globalThis);");
        // Not strict: Postman scripts may assign to undeclared names.
        let mut options = EvalOptions::default();
        options.strict = false;
        options.filename = Some(SCRIPT.into());
        let mut error =
            ctx.eval_with_options::<(), _>(wrapped, options).catch(&ctx).err().map(|e| tidy(&e.to_string()));
        // Drain promises and setTimeout callbacks.
        loop {
            while ctx.execute_pending_job() {}
            match ctx.eval::<bool, _>("__tick()").catch(&ctx) {
                Ok(true) if start.elapsed() < LIMIT => {}
                Ok(_) => break,
                Err(e) => {
                    error.get_or_insert(tidy(&e.to_string()));
                    break;
                }
            }
        }
        if start.elapsed() > LIMIT {
            error = Some(format!("Script stopped after {} seconds", LIMIT.as_secs()));
            return Ok((serde_json::from_str(&serde_json::to_string(io)?)?, error));
        }
        let back: String = ctx.eval("__finish()").catch(&ctx).map_err(|e| anyhow!("{e}"))?;
        Ok((serde_json::from_str(&back)?, error))
    })
}

fn tidy(e: &str) -> String {
    let mut s = e.trim().trim_start_matches("Exception generated by QuickJS: ").to_owned();
    if let Some(i) = s.find("    at ") {
        // The innermost frame that belongs to the script carries its line number.
        let line = s[i..]
            .lines()
            .find_map(|l| l.split_once(&format!("{SCRIPT}:")))
            .and_then(|(_, l)| l.split([':', ')']).next())
            .and_then(|l| l.parse::<u32>().ok());
        s.truncate(i);
        s = s.trim().to_owned();
        if let Some(l) = line {
            s = format!("{s} (line {l})");
        }
    }
    s
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

/// `key` is empty for a plain hash. Data and key arrive as hex.
fn hash(alg: String, data: String, key: Option<String>) -> String {
    let d = unhex(&data);
    macro_rules! go {
        ($t:ty) => {
            match key {
                Some(k) => {
                    let mut m = <Hmac<$t> as Mac>::new_from_slice(&unhex(&k)).expect("any key size");
                    m.update(&d);
                    hex(&m.finalize().into_bytes())
                }
                None => hex(&<$t>::digest(&d)),
            }
        };
    }
    match alg.as_str() {
        "MD5" => go!(Md5),
        "SHA1" => go!(Sha1),
        "SHA384" => go!(Sha384),
        "SHA512" => go!(Sha512),
        _ => go!(Sha256),
    }
}

fn b64(data_hex: String) -> String {
    base64::engine::general_purpose::STANDARD.encode(unhex(&data_hex))
}

fn unb64(text: String) -> String {
    let clean: String = text.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
    hex(&base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean).unwrap_or_default())
}

/// `pm.sendRequest`, run to completion so scripts read top to bottom.
fn send_sync(spec: &str, d: &HttpDefaults, rt: Option<&tokio::runtime::Handle>) -> String {
    let fail = |m: String| serde_json::json!({ "error": m }).to_string();
    let Some(rt) = rt else { return fail("pm.sendRequest is not available here".into()) };
    let Ok(r) = serde_json::from_str::<JsRequest>(spec) else {
        return fail("pm.sendRequest: expected a URL or a request object".into());
    };
    let req = Request {
        method: r.method,
        url: r.url,
        headers: r.headers.into_iter().map(|(k, v)| Param::new(k, v)).collect(),
        ..Default::default()
    };
    let mut p = crate::http::prepare(&req, None, &Scope::default());
    if let Some(b) = r.body {
        p.body = PreparedBody::Text(b);
    }
    let o = rt.block_on(crate::http::execute(&req, &p, d));
    match o.response {
        Ok(r) => serde_json::to_string(&JsResponse {
            code: r.status,
            status: r.status_text.clone(),
            headers: r.headers.clone(),
            body: r.text(),
            time: o.timing.total_ms.round(),
            size: r.body.len(),
        })
        .unwrap_or_default(),
        Err(e) => fail(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(code: &str, scope: &mut Scope, body: &str) -> ScriptOutput {
        let r = Response {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
            ..Default::default()
        };
        run(
            code,
            scope,
            None,
            Some((&r, &Timing::default())),
            &Info::default(),
            &HttpDefaults::default(),
            None,
        )
    }

    #[test]
    fn tests_and_variables() {
        let mut s = Scope::default();
        let o = go(
            r#"
            const j = pm.response.json();
            pm.test("status", () => pm.response.to.have.status(200));
            pm.test("value", () => { pm.expect(j.a).to.eql([1,2]); pm.expect(j.n).to.be.above(5); });
            pm.test("fails", () => pm.expect(j.n).to.equal(3));
            pm.environment.set("token", j.t);
            console.log("hi", j);
            tests["legacy"] = responseCode.code === 200;
            "#,
            &mut s,
            r#"{"a":[1,2],"n":7,"t":"abc"}"#,
        );
        assert_eq!(o.error, None);
        assert_eq!(o.tests.iter().map(|t| t.passed).collect::<Vec<_>>(), [true, true, false, true]);
        assert_eq!(o.tests[2].message, "expected 7 to equal 3");
        assert_eq!(s.env["token"], "abc");
        assert_eq!(o.console[0].text, r#"hi {"a":[1,2],"n":7,"t":"abc"}"#);
    }

    #[test]
    fn crypto_matches_known_vectors() {
        let mut s = Scope::default();
        let o = go(
            r#"
            pm.environment.set("md5", CryptoJS.MD5("abc").toString());
            pm.environment.set("mac", CryptoJS.HmacSHA256("what do ya want for nothing?", "Jefe").toString());
            pm.environment.set("b64", CryptoJS.enc.Base64.stringify(CryptoJS.SHA256("abc")));
            pm.environment.set("rt", atob(btoa("hello")));
            pm.environment.set("utf", CryptoJS.enc.Base64.parse("w6k=").toString(CryptoJS.enc.Utf8));
            "#,
            &mut s,
            "",
        );
        assert_eq!(o.error, None);
        assert_eq!(s.env["md5"], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(s.env["mac"], "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(s.env["b64"], "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
        assert_eq!(s.env["rt"], "hello");
        assert_eq!(s.env["utf"], "é");
    }

    #[test]
    fn pre_request_can_edit_the_request() {
        let mut s = Scope::default();
        let mut p = Prepared {
            method: "POST".into(),
            url: "http://x/".into(),
            headers: vec![("A".into(), "1".into())],
            body: PreparedBody::Text("{}".into()),
        };
        let o = run(
            r#"pm.request.headers.upsert({key:"a", value:"2"}); pm.request.headers.add({key:"X-Sig", value: pm.request.body.raw.length + ""});"#,
            &mut s,
            Some(&mut p),
            None,
            &Info::default(),
            &HttpDefaults::default(),
            None,
        );
        assert_eq!(o.error, None);
        assert_eq!(p.headers, vec![("A".into(), "2".into()), ("X-Sig".into(), "2".into())]);
    }

    #[test]
    fn the_environment_has_its_name() {
        let code = r#"pm.environment.set("who", pm.environment.name ?? "none");"#;
        let mut s = Scope { env_name: "Local".into(), ..Default::default() };
        assert_eq!(go(code, &mut s, "").error, None);
        assert_eq!(s.env["who"], "Local");

        let mut s = Scope::default();
        go(code, &mut s, "");
        assert_eq!(s.env["who"], "none");
    }

    #[test]
    fn errors_name_the_line() {
        let o = go("let a = 1;\nnope();", &mut Scope::default(), "");
        assert_eq!(o.error.unwrap(), "Error: nope is not defined (line 2)");
    }

    #[test]
    fn libraries_load_on_demand() {
        let mut s = Scope::default();
        let o = go(
            r#"
            var moment = require('moment');
            const _ = require("lodash");
            stamp = moment("2024-02-29T10:20:30").add(1, "year").format("YYYYMMDDHHmmss");
            pm.environment.set("stamp", stamp);
            pm.environment.set("now", moment().format("YYYY").length + Math.floor(Math.random() * 1));
            pm.environment.set("same", moment === require("moment"));
            pm.environment.set("pad", _.padStart("7", 3, "0"));
            "#,
            &mut s,
            "",
        );
        assert_eq!(o.error, None);
        assert_eq!(s.env["stamp"], "20250228102030");
        assert_eq!(s.env["now"], "4");
        assert_eq!(s.env["same"], "true");
        assert_eq!(s.env["pad"], "007");
        let o = go("_.chunk([1, 2], 1);", &mut s, "");
        assert_eq!(o.error, None);
        let o = go("\n\nrequire('left-pad');", &mut s, "");
        let e = o.error.unwrap();
        assert!(e.contains("'left-pad' is not included") && e.ends_with("(line 3)"), "{e}");
    }

    #[test]
    fn timers_and_promises_finish() {
        let mut s = Scope::default();
        let o =
            go("Promise.resolve(1).then(v => setTimeout(() => pm.globals.set('p', v + 1), 5));", &mut s, "");
        assert_eq!(o.error, None);
        assert_eq!(s.globals["p"], "2");
    }
}
