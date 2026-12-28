//! Import and export in Postman's v2.x format, single files or zip dumps.
//! Things Postman has no field for travel under an `_apier` key it ignores.

use crate::store::KeptLogs;
use crate::vars::sync_params_from_url;
use crate::*;
use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};
use std::io::{Cursor, Read as _, Write as _};

const SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";
/// Holds the saved logs, in a file of their own.
const LOGS: &str = "_apier_logs";
/// On a collection that only carries what someone shared out of a bigger one.
const LOOSE: &str = "_apier_loose";
const MAX_ENTRY: u64 = 256 << 20;

#[derive(Default, Debug)]
pub struct Imported {
    pub collections: Vec<Collection>,
    /// Requests that were shared one by one, without a collection of their own.
    pub requests: Vec<Request>,
    pub environments: Vec<Environment>,
    pub globals: Vec<Var>,
    pub logs: Vec<KeptLogs>,
    /// Files that were not understood, with the reason.
    pub skipped: Vec<String>,
}

impl Imported {
    pub fn is_empty(&self) -> bool {
        self.collections.is_empty()
            && self.requests.is_empty()
            && self.environments.is_empty()
            && self.globals.is_empty()
            && self.logs.is_empty()
    }

    fn absorb(&mut self, o: Imported) {
        self.collections.extend(o.collections);
        self.requests.extend(o.requests);
        self.environments.extend(o.environments);
        self.globals.extend(o.globals);
        self.logs.extend(o.logs);
        self.skipped.extend(o.skipped);
    }

    /// "2 collections, 1 environment"
    pub fn summary(&self) -> String {
        let n = |n: usize, w: &str| match n {
            0 => None,
            1 => Some(format!("1 {w}")),
            n => Some(format!("{n} {w}s")),
        };
        [
            n(self.collections.len(), "collection"),
            n(self.requests.len(), "request"),
            n(self.environments.len(), "environment"),
            n(self.globals.len(), "global variable"),
            n(self.logs.len(), "saved log"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// Import anything: a collection, an environment, globals, or a zip of them.
pub fn import(name: &str, data: &[u8]) -> Result<Imported> {
    let mut out = Imported::default();
    if data.starts_with(b"PK\x03\x04") {
        let mut zip = zip::ZipArchive::new(Cursor::new(data)).context("The zip file is damaged")?;
        for i in 0..zip.len() {
            let f = zip.by_index(i)?;
            let entry = f.name().to_owned();
            if f.is_dir() || !entry.ends_with(".json") || entry.contains("__MACOSX") {
                continue;
            }
            let mut buf = vec![];
            f.take(MAX_ENTRY).read_to_end(&mut buf)?;
            // The dump's index file lists ids and holds nothing to import.
            if entry.rsplit('/').next() == Some("archive.json") {
                continue;
            }
            match import_json(&buf) {
                Ok(o) => out.absorb(o),
                Err(e) => out.skipped.push(format!("{entry}: {e:#}")),
            }
        }
    } else {
        out = import_json(data).with_context(|| format!("Cannot import {name}"))?;
    }
    if out.is_empty() {
        let why = out.skipped.first().cloned().unwrap_or_else(|| "nothing to import inside".into());
        bail!("{name}: {why}");
    }
    Ok(out)
}

fn import_json(data: &[u8]) -> Result<Imported> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let v: Value = serde_json::from_slice(data).context("Not a JSON file")?;
    let mut out = Imported::default();
    // Postman's API wraps documents: {"collection": {...}}
    let v = match v.get("collection").or_else(|| v.get("environment")) {
        Some(inner) if inner.is_object() => inner.clone(),
        _ => v,
    };
    if let Some(logs) = v.get(LOGS) {
        out.logs = serde_json::from_value(logs.clone()).context("Cannot read the saved logs")?;
    } else if v.get("item").is_some() {
        let c = collection_in(&v);
        if v[LOOSE] == true {
            out.requests = c.requests(None).into_iter().cloned().collect();
        } else {
            out.collections.push(c);
        }
    } else if v.get("values").is_some_and(Value::is_array) {
        let vars = vars_in(&v["values"]);
        if v["_postman_variable_scope"] == "globals" {
            out.globals = vars;
        } else {
            let mut e = Environment::new(text(&v["name"], "Imported environment"));
            e.vars = vars;
            out.environments.push(e);
        }
    } else if v.get("collections").is_some() || v.get("environments").is_some() {
        for key in ["collections", "environments"] {
            for c in v[key].as_array().into_iter().flatten() {
                match import_json(c.to_string().as_bytes()) {
                    Ok(o) => out.absorb(o),
                    Err(e) => out.skipped.push(format!("{}: {e:#}", text(&c["name"], key))),
                }
            }
        }
        out.globals.extend(vars_in(&v["globals"]));
    } else if v.get("requests").is_some() && v.get("order").is_some() {
        bail!("Collection format v1 is not supported, export it again as v2.1");
    } else {
        bail!("Not a Postman collection or environment");
    }
    Ok(out)
}

// ---- reading ---------------------------------------------------------------

fn text(v: &Value, default: &str) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => default.into(),
        Value::Object(o) => o.get("content").map_or(default.into(), |c| text(c, default)),
        v => v.to_string(),
    }
}

fn vars_in(v: &Value) -> Vec<Var> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| Var {
            key: text(x.get("key").unwrap_or(&x["id"]), ""),
            value: text(&x["value"], ""),
            enabled: x["enabled"] != false && x["disabled"] != true,
            secret: x["type"] == "secret",
        })
        .filter(|v| !v.key.is_empty())
        .collect()
}

fn params_in(v: &Value) -> Vec<Param> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let file = x["type"] == "file";
            let value = if file {
                // `src` is a path or a list of them.
                text(x["src"].get(0).unwrap_or(&x["src"]), "")
            } else {
                text(&x["value"], "")
            };
            Param {
                key: text(&x["key"], ""),
                value,
                enabled: x["disabled"] != true,
                note: text(&x["description"], ""),
                file,
            }
        })
        .collect()
}

fn auth_in(v: &Value) -> Auth {
    let Some(kind) = v["type"].as_str() else { return Auth::Inherit };
    // v2.1 stores a list of {key, value}, v2.0 a plain object.
    let get = |k: &str| match &v[kind] {
        Value::Array(a) => a.iter().find(|x| x["key"] == k).map(|x| text(&x["value"], "")),
        o => o.get(k).map(|x| text(x, "")),
    };
    let get_or = |k: &str| get(k).unwrap_or_default();
    match kind {
        "noauth" => Auth::None,
        "basic" => Auth::Basic { username: get_or("username"), password: get_or("password") },
        "bearer" => Auth::Bearer { token: get_or("token") },
        // With only a token in it, that is all there is to send.
        "oauth2" if get_or("accessTokenUrl").is_empty() => Auth::Bearer { token: get_or("accessToken") },
        "oauth2" => Auth::OAuth2(Box::new(OAuth2 {
            grant: match get_or("grant_type").as_str() {
                "client_credentials" => Grant::Client,
                "password_credentials" => Grant::Password,
                _ => Grant::Browser,
            },
            auth_url: get_or("authUrl"),
            token_url: get_or("accessTokenUrl"),
            client_id: get_or("clientId"),
            client_secret: get_or("clientSecret"),
            username: get_or("username"),
            password: get_or("password"),
            scope: get_or("scope"),
            audience: get_or("audience"),
            // Postman's own page cannot call back here.
            redirect: get("redirect_uri").filter(|r| !r.contains("postman")).unwrap_or_default(),
            in_body: get("client_authentication").as_deref() == Some("body"),
        })),
        "apikey" => Auth::ApiKey {
            key: get_or("key"),
            value: get_or("value"),
            in_query: get("in").as_deref() == Some("query"),
        },
        _ => Auth::Inherit,
    }
}

fn scripts_in(v: &Value) -> Scripts {
    let mut s = Scripts::default();
    for e in v.as_array().into_iter().flatten() {
        let code = match &e["script"]["exec"] {
            Value::Array(l) => l.iter().map(|x| text(x, "")).collect::<Vec<_>>().join("\n"),
            x => text(x, ""),
        };
        let code = code.replace("\r\n", "\n").replace('\r', "");
        let slot = if e["listen"] == "prerequest" { &mut s.pre } else { &mut s.post };
        if !code.trim().is_empty() {
            if !slot.is_empty() {
                slot.push('\n');
            }
            slot.push_str(&code);
        }
    }
    s
}

fn url_in(v: &Value) -> (String, Vec<Param>) {
    let mut raw = match v {
        Value::Object(o) => match o.get("raw") {
            Some(r) => text(r, ""),
            None => {
                let join = |k: &str, sep: &str| match &v[k] {
                    Value::Array(a) => a.iter().map(|x| text(x, "")).collect::<Vec<_>>().join(sep),
                    x => text(x, ""),
                };
                let proto = text(&v["protocol"], "http");
                format!("{proto}://{}/{}", join("host", "."), join("path", "/"))
            }
        },
        v => text(v, ""),
    };
    // `/users/:id` path variables become their value.
    for p in v["variable"].as_array().into_iter().flatten() {
        let (k, val) = (text(&p["key"], ""), text(&p["value"], ""));
        if !k.is_empty() && !val.is_empty() {
            let mut parts: Vec<String> = raw.split('/').map(str::to_owned).collect();
            for part in &mut parts {
                if let Some(rest) = part.strip_prefix(&format!(":{k}"))
                    && (rest.is_empty() || rest.starts_with(['?', '#']))
                {
                    *part = format!("{val}{rest}");
                }
            }
            raw = parts.join("/");
        }
    }
    let query = params_in(&v["query"]);
    let mut params = sync_params_from_url(&raw, &query);
    for p in &mut params {
        if let Some(q) = query.iter().find(|q| q.enabled && q.key == p.key) {
            p.note = q.note.clone();
        }
    }
    (raw, params)
}

fn body_in(v: &Value) -> Body {
    if v["disabled"] == true {
        return Body::None;
    }
    match v["mode"].as_str() {
        Some("raw") => Body::Raw {
            text: text(&v["raw"], "").replace("\r\n", "\n"),
            lang: match v["options"]["raw"]["language"].as_str() {
                Some("xml") => RawLang::Xml,
                Some("html") => RawLang::Html,
                Some("javascript") => RawLang::JavaScript,
                Some("text") => RawLang::Text,
                Some("json") => RawLang::Json,
                _ if v["raw"].as_str().is_some_and(|s| s.trim_start().starts_with(['{', '['])) => {
                    RawLang::Json
                }
                _ => RawLang::Text,
            },
        },
        Some("urlencoded") => Body::UrlEncoded { fields: params_in(&v["urlencoded"]) },
        Some("formdata") => Body::Form { fields: params_in(&v["formdata"]) },
        Some("file") => Body::File { path: text(&v["file"]["src"], "") },
        Some("graphql") => Body::GraphQl {
            query: text(&v["graphql"]["query"], ""),
            variables: text(&v["graphql"]["variables"], "{}"),
        },
        _ => Body::None,
    }
}

fn request_in(v: &Value) -> Request {
    if let Ok(mut r) = serde_json::from_value::<Request>(v["_apier"].clone()) {
        r = r.duplicate();
        r.name = text(&v["name"], &r.name);
        return r;
    }
    let q = &v["request"];
    let (url, params) = url_in(if q.is_string() { q } else { &q["url"] });
    let behaviour = &v["protocolProfileBehavior"];
    Request {
        name: text(&v["name"], "Request"),
        method: text(&q["method"], "GET").to_uppercase(),
        url,
        params,
        headers: params_in(&q["header"]),
        body: body_in(&q["body"]),
        auth: auth_in(&q["auth"]),
        scripts: scripts_in(&v["event"]),
        options: RequestOptions {
            verify_tls: behaviour["strictSSL"].as_bool(),
            follow_redirects: behaviour["followRedirects"].as_bool(),
            ..Default::default()
        },
        docs: text(&q["description"], ""),
        examples: v["response"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| Example {
                id: new_id(),
                name: text(&e["name"], "Example"),
                status: e["code"].as_u64().unwrap_or(0) as u16,
                status_text: text(&e["status"], ""),
                headers: params_in(&e["header"]),
                body: text(&e["body"], ""),
                method: text(&e["originalRequest"]["method"], ""),
                url: url_in(&e["originalRequest"]["url"]).0,
                request_body: text(&e["originalRequest"]["body"]["raw"], ""),
            })
            .collect(),
        ..Default::default()
    }
}

fn folder_in(v: &Value, name: String) -> Folder {
    Folder {
        id: new_id(),
        name,
        items: v["item"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                if i.get("item").is_some() {
                    Item::Folder(folder_in(i, text(&i["name"], "Folder")))
                } else {
                    Item::Request(Box::new(request_in(i)))
                }
            })
            .collect(),
        auth: auth_in(&v["auth"]),
        scripts: scripts_in(&v["event"]),
        docs: text(v.get("description").unwrap_or(&v["info"]["description"]), ""),
    }
}

fn collection_in(v: &Value) -> Collection {
    Collection {
        root: folder_in(v, text(&v["info"]["name"], "Imported collection")),
        vars: vars_in(&v["variable"]),
    }
}

// ---- writing -----------------------------------------------------------------

fn params_out(p: &[Param]) -> Value {
    p.iter()
        .map(|p| {
            let mut o = Map::new();
            o.insert("key".into(), json!(p.key));
            if p.file {
                o.insert("type".into(), json!("file"));
                o.insert("src".into(), json!(p.value));
            } else {
                o.insert("value".into(), json!(p.value));
            }
            if !p.enabled {
                o.insert("disabled".into(), json!(true));
            }
            if !p.note.is_empty() {
                o.insert("description".into(), json!(p.note));
            }
            Value::Object(o)
        })
        .collect()
}

/// Everything in a collection without its secrets. The variables are left to `vars_out`: someone
/// marked which of those are secret.
fn hushed(root: &Folder) -> Folder {
    let mut v = serde_json::to_value(root).expect("folders are written to disk like this");
    crate::vault::hush(&mut v);
    serde_json::from_value(v).expect("folders are read from disk like this")
}

fn auth_out(a: &Auth) -> Option<Value> {
    let kv = |l: &[(&str, &str)]| -> Value {
        l.iter().map(|(k, v)| json!({"key": k, "value": v, "type": "string"})).collect()
    };
    Some(match a {
        Auth::Inherit => return None,
        Auth::None => json!({"type": "noauth"}),
        Auth::Basic { username, password } => {
            json!({"type": "basic", "basic": kv(&[("username", username), ("password", password)])})
        }
        Auth::Bearer { token } => json!({"type": "bearer", "bearer": kv(&[("token", token)])}),
        Auth::ApiKey { key, value, in_query } => json!({"type": "apikey", "apikey": kv(&[
            ("key", key), ("value", value), ("in", if *in_query { "query" } else { "header" })])}),
        Auth::OAuth2(o) => json!({"type": "oauth2", "oauth2": kv(&[
            ("grant_type", match o.grant {
                Grant::Browser => "authorization_code_with_pkce",
                Grant::Client => "client_credentials",
                Grant::Password => "password_credentials",
            }),
            ("authUrl", &o.auth_url), ("accessTokenUrl", &o.token_url),
            ("clientId", &o.client_id), ("clientSecret", &o.client_secret),
            ("username", &o.username), ("password", &o.password),
            ("scope", &o.scope), ("audience", &o.audience), ("redirect_uri", &o.redirect),
            ("client_authentication", if o.in_body { "body" } else { "header" }),
            ("addTokenTo", "header")])}),
    })
}

fn events_out(s: &Scripts) -> Option<Value> {
    let ev = |listen: &str, code: &str| {
        json!({"listen": listen, "script": {"type": "text/javascript",
            "exec": code.split('\n').collect::<Vec<_>>()}})
    };
    let mut out = vec![];
    if !s.pre.trim().is_empty() {
        out.push(ev("prerequest", &s.pre));
    }
    if !s.post.trim().is_empty() {
        out.push(ev("test", &s.post));
    }
    (!out.is_empty()).then_some(Value::Array(out))
}

fn url_out(url: &str, params: &[Param]) -> Value {
    let no_query = url.split(['?', '#']).next().unwrap_or("");
    let (proto, rest) = match no_query.split_once("://") {
        Some((p, r)) => (Some(p), r),
        None => (None, no_query),
    };
    let mut seg = rest.split('/');
    let mut o = json!({
        "raw": url,
        "host": seg.next().unwrap_or("").split('.').collect::<Vec<_>>(),
        "path": seg.collect::<Vec<_>>(),
    });
    // A `{{host.name}}` must not be cut at its dot.
    if rest.starts_with("{{") {
        o["host"] = json!([rest.split('/').next()]);
    }
    if let Some(p) = proto {
        o["protocol"] = json!(p);
    }
    if !params.is_empty() {
        o["query"] = params_out(params);
    }
    o
}

fn body_out(b: &Body) -> Option<Value> {
    Some(match b {
        Body::None => return None,
        Body::Raw { text, lang } => json!({"mode": "raw", "raw": text,
            "options": {"raw": {"language": lang.label().to_lowercase()}}}),
        Body::UrlEncoded { fields } => json!({"mode": "urlencoded", "urlencoded": params_out(fields)}),
        Body::Form { fields } => json!({"mode": "formdata", "formdata": params_out(fields)}),
        Body::File { path } => json!({"mode": "file", "file": {"src": path}}),
        Body::GraphQl { query, variables } => {
            json!({"mode": "graphql", "graphql": {"query": query, "variables": variables}})
        }
    })
}

fn put(o: &mut Value, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        o[k] = v;
    }
}

fn request_out(r: &Request) -> Value {
    let mut q = json!({
        "method": r.method,
        "header": params_out(&r.headers),
        "url": url_out(&r.url, &r.params),
    });
    put(&mut q, "body", body_out(&r.body));
    put(&mut q, "auth", auth_out(&r.auth));
    put(&mut q, "description", (!r.docs.is_empty()).then(|| json!(r.docs)));
    let examples: Vec<Value> = r
        .examples
        .iter()
        .map(|e| {
            json!({
                "name": e.name, "code": e.status, "status": e.status_text,
                "header": params_out(&e.headers), "body": e.body,
                "originalRequest": {"method": e.method, "url": {"raw": e.url},
                    "header": [], "body": {"mode": "raw", "raw": e.request_body}},
            })
        })
        .collect();
    let mut o = json!({"name": r.name, "request": q, "response": examples});
    put(&mut o, "event", events_out(&r.scripts));
    let mut behaviour = Map::new();
    if let Some(v) = r.options.verify_tls {
        behaviour.insert("strictSSL".into(), json!(v));
    }
    if let Some(v) = r.options.follow_redirects {
        behaviour.insert("followRedirects".into(), json!(v));
    }
    if !behaviour.is_empty() {
        o["protocolProfileBehavior"] = Value::Object(behaviour);
    }
    let plain = RequestOptions {
        verify_tls: r.options.verify_tls,
        follow_redirects: r.options.follow_redirects,
        ..Default::default()
    };
    if r.protocol == Protocol::Telnet || !r.logs.is_empty() || r.follow != Follow::Auto || r.options != plain
    {
        o["_apier"] = serde_json::to_value(r).unwrap_or_default();
    }
    o
}

fn items_out(items: &[Item]) -> Value {
    items
        .iter()
        .map(|i| match i {
            Item::Request(r) => request_out(r),
            Item::Folder(f) => {
                let mut o = json!({"name": f.name, "item": items_out(&f.items)});
                put(&mut o, "auth", auth_out(&f.auth));
                put(&mut o, "event", events_out(&f.scripts));
                put(&mut o, "description", (!f.docs.is_empty()).then(|| json!(f.docs)));
                o
            }
        })
        .collect()
}

fn vars_out(v: &[Var], secrets: bool) -> Value {
    v.iter()
        .map(|v| {
            json!({"key": v.key, "enabled": v.enabled,
                "value": if v.secret && !secrets { "" } else { &v.value },
                "type": if v.secret { "secret" } else { "default" }})
        })
        .collect()
}

pub fn export_collection(c: &Collection, secrets: bool) -> String {
    let quiet = (!secrets).then(|| hushed(&c.root));
    let root = quiet.as_ref().unwrap_or(&c.root);
    let mut o = json!({
        "info": {"_postman_id": root.id, "name": root.name, "schema": SCHEMA},
        "item": items_out(&root.items),
    });
    put(&mut o["info"], "description", (!root.docs.is_empty()).then(|| json!(root.docs)));
    put(&mut o, "auth", auth_out(&root.auth));
    put(&mut o, "event", events_out(&root.scripts));
    if !c.vars.is_empty() {
        o["variable"] = vars_out(&c.vars, secrets);
        for v in o["variable"].as_array_mut().into_iter().flatten() {
            if v["enabled"] == false {
                v["disabled"] = json!(true);
            }
        }
    }
    serde_json::to_string_pretty(&o).unwrap_or_default()
}

/// One request as a file of its own. For Postman it is a collection with one request in it.
pub fn export_request(r: &Request, secrets: bool) -> String {
    let mut c = Collection::new(&r.name);
    c.root.items = vec![Item::Request(Box::new(r.clone()))];
    let mut v: Value = serde_json::from_str(&export_collection(&c, secrets)).unwrap_or_default();
    v[LOOSE] = json!(true);
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn export_logs(logs: &[KeptLogs]) -> String {
    serde_json::to_string_pretty(&json!({ LOGS: logs })).unwrap_or_default()
}

pub fn export_environment(e: &Environment, secrets: bool) -> String {
    let o = json!({"id": e.id, "name": e.name, "values": vars_out(&e.vars, secrets),
        "_postman_variable_scope": "environment"});
    serde_json::to_string_pretty(&o).unwrap_or_default()
}

pub fn export_globals(v: &[Var], secrets: bool) -> String {
    let o = json!({"id": new_id(), "name": "Globals", "values": vars_out(v, secrets),
        "_postman_variable_scope": "globals"});
    serde_json::to_string_pretty(&o).unwrap_or_default()
}

/// Everything in one zip, laid out like Postman's own data export.
pub fn export_zip(
    collections: &[Collection],
    environments: &[Environment],
    globals: &[Var],
    logs: &[KeptLogs],
    secrets: bool,
) -> Result<Vec<u8>> {
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    let opt = zip::write::SimpleFileOptions::default();
    let mut add = |name: String, data: String| -> Result<()> {
        z.start_file(name, opt)?;
        z.write_all(data.as_bytes())?;
        Ok(())
    };
    let ids =
        |l: Vec<&Id>| -> Map<String, Value> { l.into_iter().map(|i| (i.clone(), json!(true))).collect() };
    add(
        "archive.json".into(),
        json!({"collection": ids(collections.iter().map(|c| &c.root.id).collect()),
               "environment": ids(environments.iter().map(|e| &e.id).collect())})
        .to_string(),
    )?;
    for c in collections {
        add(format!("collection/{}.json", c.root.id), export_collection(c, secrets))?;
    }
    for e in environments {
        add(format!("environment/{}.json", e.id), export_environment(e, secrets))?;
    }
    if !globals.is_empty() {
        add("globals.json".into(), export_globals(globals, secrets))?;
    }
    if !logs.is_empty() {
        add("logs.json".into(), export_logs(logs))?;
    }
    Ok(z.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "info": {"name": "Shop", "schema": "x"},
      "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{t}}"}]},
      "variable": [{"key": "url", "value": "http://h"}],
      "item": [
        {"name": "Orders", "event": [{"listen": "prerequest", "script": {"exec": ["a;", "b;"]}}],
         "item": [
          {"name": "Pay", "protocolProfileBehavior": {"strictSSL": false},
           "event": [{"listen": "test", "script": {"exec": "pm.test('x', () => {})"}}],
           "request": {"method": "POST",
             "header": [{"key": "A", "value": "1"}, {"key": "B", "value": "2", "disabled": true}],
             "body": {"mode": "raw", "raw": "{\r\n}", "options": {"raw": {"language": "json"}}},
             "url": {"raw": "{{url}}/o/:id?x=1", "host": ["{{url}}"], "path": ["o", ":id"],
                     "query": [{"key": "x", "value": "1"}, {"key": "y", "value": "2", "disabled": true}],
                     "variable": [{"key": "id", "value": "42"}]}},
           "response": [{"name": "OK", "code": 200, "status": "OK", "body": "{}", "header": [],
                         "originalRequest": {"method": "POST", "url": {"raw": "{{url}}/o/42"}}}]}]},
        {"name": "Ping", "request": "http://h/ping"}
      ]}"#;

    #[test]
    fn saved_logs_travel_too() {
        use crate::logs::{Chip, Look, Term, Use};
        let kind = LogKind::CloudWatch {
            profile: "shop".into(),
            region: "eu-west-1".into(),
            groups: vec!["/till".into()],
            query: "fields @message".into(),
            minutes: 5,
            between: None,
        };
        let logs = vec![LogSource { id: "l".into(), name: "Till".into(), kind }];
        let mut term = Term::typed("\u{5}0", Use::Mark).unwrap();
        term.hue = Some(4);
        let look = Look { off: vec!["l".into()], chips: vec![Chip::from(&term)], ..Default::default() };
        let set = crate::store::LogSet { id: "s".into(), name: "Failed payments".into(), logs };
        let all = [KeptLogs { set, look }];
        let i = import("x.zip", &export_zip(&[], &[], &[], &all, false).unwrap()).unwrap();
        assert_eq!((i.logs.as_slice(), i.summary().as_str()), (&all[..], "1 saved log"));
        assert!(import("x.json", br#"{"_apier_logs": [{"id": 1}]}"#).is_err());
        assert_eq!(import("till.json", export_logs(&all).as_bytes()).unwrap().logs, all);
    }

    #[test]
    fn one_request_travels_alone() {
        let r = Request {
            name: "Pay".into(),
            url: "{{url}}/pay".into(),
            auth: Auth::Bearer { token: "abc".into() },
            ..Request::default()
        };
        let i = import("pay.json", export_request(&r, false).as_bytes()).unwrap();
        assert_eq!((i.summary().as_str(), i.collections.len()), ("1 request", 0));
        let got = &i.requests[0];
        assert_eq!((got.name.as_str(), got.url.as_str()), ("Pay", "{{url}}/pay"));
        assert_ne!(got.id, r.id);
        assert_eq!(got.auth, Auth::Bearer { token: String::new() }, "its secrets stay here");
        // A telnet request goes along as a whole, and gets a new id too.
        let t = Request { name: "Ping".into(), ..Request::telnet() };
        let i = import("ping.json", export_request(&t, false).as_bytes()).unwrap();
        assert!(i.requests[0].protocol == Protocol::Telnet && i.requests[0].id != t.id);
    }

    #[test]
    fn reads_postman_v21() {
        let i = import("s.json", SAMPLE.as_bytes()).unwrap();
        let c = &i.collections[0];
        assert_eq!((c.root.name.as_str(), c.vars.len()), ("Shop", 1));
        let all = c.requests(None);
        assert_eq!(all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Pay", "Ping"]);
        let pay = all[0];
        assert_eq!(pay.url, "{{url}}/o/42?x=1");
        assert_eq!(pay.params.len(), 2);
        assert!(!pay.params[1].enabled && !pay.headers[1].enabled);
        assert_eq!(pay.options.verify_tls, Some(false));
        assert_eq!(pay.examples[0].status, 200);
        let inh = c.inherited(&pay.id);
        assert_eq!(inh.auth, Some(Auth::Bearer { token: "{{t}}".into() }));
        assert_eq!(inh.pre, ["a;\nb;"]);
        assert_eq!(all[1].url, "http://h/ping");
    }

    /// Ids are fresh on every import, so compare with ids blanked.
    fn shape(c: &Collection) -> String {
        let re = regex::Regex::new("[0-9a-f]{8}-[0-9a-f-]{27}").unwrap();
        re.replace_all(&serde_json::to_string(c).unwrap(), "ID").into_owned()
    }

    #[test]
    fn zip_round_trip_is_lossless() {
        let mut c = import("s.json", SAMPLE.as_bytes()).unwrap().collections.remove(0);
        let mut t = Request::telnet();
        t.logs.push(LogSource {
            id: new_id(),
            name: "app".into(),
            kind: LogKind::Local { path: "C:/logs".into(), pattern: "*.log".into() },
        });
        c.root.items.push(Item::Request(Box::new(t)));
        let mut e = Environment::new("Dev");
        e.vars = vec![Var::new("a", "1"), Var { secret: true, ..Var::new("k", "s3cret") }];
        let g = vec![Var::new("g", "9")];

        let z = export_zip(&[c.clone()], &[e.clone()], &g, &[], true).unwrap();
        let back = import("w.zip", &z).unwrap();
        assert_eq!(shape(&back.collections[0]), shape(&c));
        assert_eq!(back.environments[0].vars, e.vars);
        assert_eq!(back.globals, g);
        assert!(back.skipped.is_empty());

        let z = export_zip(&[c], &[e], &g, &[], false).unwrap();
        assert_eq!(import("w.zip", &z).unwrap().environments[0].vars[1].value, "");
    }

    #[test]
    fn secrets_leave_only_when_asked() {
        let hush = || "hush".to_owned();
        let auths = [
            Auth::Basic { username: "ada".into(), password: hush() },
            Auth::Bearer { token: hush() },
            Auth::ApiKey { key: "X-Shop".into(), value: hush(), in_query: false },
        ];
        // Telnet requests are also written whole.
        let both = |a: Auth| [(a.clone(), Protocol::Http), (a, Protocol::Telnet)];
        for (auth, protocol) in auths.into_iter().flat_map(both) {
            let r = Request {
                auth: auth.clone(),
                protocol,
                url: format!("http://ada:{0}@a.test/?api_key={0}&page=2", hush()),
                params: vec![Param::new("api_key", hush()), Param::new("page", "2")],
                headers: vec![Param::new("Cookie", hush()), Param::new("Accept", "*/*")],
                body: Body::Form { fields: vec![Param::new("user_token", hush())] },
                ..Default::default()
            };
            let mut c = Collection::new("Shop");
            let mut inner = c.root.clone();
            inner.id = "inner".into();
            inner.auth = auth.clone();
            inner.items = vec![Item::Request(Box::new(r))];
            c.root.auth = auth;
            c.root.items = vec![Item::Folder(inner)];
            c.vars =
                vec![Var { secret: true, ..Var::new("pin", hush()) }, Var::new("token_url", "http://t.test")];
            let out = export_collection(&c, false);
            assert!(!out.contains("hush"), "{out}");
            for kept in ["*/*", "page=2", "http://t.test", "http://ada@a.test"] {
                assert!(out.contains(kept), "{kept}: {out}");
            }
            assert!(import("a", out.as_bytes()).is_ok());
            assert!(export_collection(&c, true).matches("hush").count() >= 8);
        }
        // The name of a variable gives nothing away.
        let mut c = Collection::new("Shop");
        c.root.auth = Auth::Bearer { token: "{{pin}}".into() };
        assert!(export_collection(&c, false).contains("{{pin}}"));
    }

    #[test]
    fn oauth_2_goes_both_ways_and_its_secrets_only_when_asked() {
        let o = OAuth2 {
            grant: Grant::Client,
            token_url: "{{host}}/token".into(),
            client_id: "shop".into(),
            client_secret: "hush".into(),
            password: "{{pass}}".into(),
            scope: "orders".into(),
            in_body: true,
            ..Default::default()
        };
        let auth = Auth::OAuth2(Box::new(o.clone()));
        let mut c = Collection::new("A");
        c.root.auth = auth.clone();
        let mut plain = Request { auth: auth.clone(), ..Default::default() };
        // One that travels whole under `_apier` too.
        let http_version = HttpVersion::Http1;
        let whole =
            Request { options: RequestOptions { http_version, ..Default::default() }, ..plain.clone() };
        plain.name = "Plain".into();
        c.root.items = [plain, whole].map(|r| Item::Request(Box::new(r))).into();
        let back = |secrets| {
            let text = export_collection(&c, secrets);
            (import("a", text.as_bytes()).unwrap().collections.remove(0), text)
        };
        let (all, _) = back(true);
        assert!(all.root.auth == auth && all.requests(None).iter().all(|r| r.auth == auth));
        let (some, text) = back(false);
        assert!(!text.contains("hush") && text.contains("{{pass}}"), "{text}");
        let without = Auth::OAuth2(Box::new(OAuth2 { client_secret: String::new(), ..o }));
        assert!(some.root.auth == without && some.requests(None).iter().all(|r| r.auth == without));
        // As older exports have it.
        let old = json!({"type": "oauth2", "oauth2": [{"key": "accessToken", "value": "abc"}]});
        assert_eq!(auth_in(&old), Auth::Bearer { token: "abc".into() });
    }

    #[test]
    fn explains_what_is_wrong() {
        let e = import("a.json", b"{}").unwrap_err();
        assert!(format!("{e:#}").contains("Not a Postman collection"));
        assert!(import("a.zip", b"PK\x03\x04junk").is_err());
    }
}
