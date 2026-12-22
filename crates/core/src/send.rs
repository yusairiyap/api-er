//! The full trip of one request: scripts, variables, wire, tests.

use crate::http::{self, HttpDefaults};
use crate::script::{self, Info, ScriptOutput};
use crate::vars::Scope;
use crate::{ConsoleLine, Exchange, Inherited, Protocol, Request, TestResult, new_id};
use chrono::Local;

/// Everything needed to send a request away from the UI thread.
#[derive(Clone)]
pub struct Job {
    pub request: Request,
    pub inherited: Inherited,
    pub scope: Scope,
    pub defaults: HttpDefaults,
    pub info: Info,
}

impl Job {
    pub fn new(request: Request, inherited: Inherited, scope: Scope, defaults: HttpDefaults) -> Self {
        let info = Info {
            request_name: request.name.clone(),
            request_id: request.id.clone(),
            iteration: 0,
            iterations: 1,
        };
        Self { request, inherited, scope, defaults, info }
    }
}

fn absorb(x: &mut Exchange, o: ScriptOutput, stage: &str) -> bool {
    x.tests.extend(o.tests);
    x.console.extend(o.console);
    if let Some(e) = o.error {
        x.console.push(ConsoleLine { level: "error".into(), text: format!("{stage} script: {e}") });
        x.tests.push(TestResult { name: format!("{stage} script"), passed: false, message: e });
        return false;
    }
    true
}

/// QuickJS blocks, so scripts run on the blocking pool.
async fn run_script(
    code: String,
    mut scope: Scope,
    mut prepared: Option<http::Prepared>,
    response: Option<(crate::Response, crate::Timing)>,
    info: Info,
    defaults: HttpDefaults,
) -> (ScriptOutput, Scope, Option<http::Prepared>) {
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let r = response.as_ref().map(|(r, t)| (r, t));
        let o = script::run(&code, &mut scope, prepared.as_mut(), r, &info, &defaults, Some(rt));
        (o, scope, prepared)
    })
    .await
    .unwrap_or_else(|e| {
        let o = ScriptOutput { error: Some(e.to_string()), ..Default::default() };
        (o, Scope::default(), None)
    })
}

/// Never fails: problems end up in `Exchange::error`. The returned scope holds
/// variable changes made by scripts.
pub async fn send(job: Job) -> (Exchange, Scope) {
    let Job { request, inherited, mut scope, defaults, info } = job;
    let mut x = Exchange {
        id: new_id(),
        request_id: request.id.clone(),
        name: request.name.clone(),
        protocol: request.protocol,
        at: Local::now(),
        sent: Default::default(),
        response: None,
        timing: Default::default(),
        error: None,
        tests: vec![],
        console: vec![],
        steps: vec![],
    };

    if request.protocol == Protocol::Telnet {
        crate::telnet::exchange(&request, &scope, &defaults, &mut x).await;
        return (x, scope);
    }

    let mut prepared = http::prepare(&request, inherited.auth.as_ref(), &scope);
    let mut touched = false;
    let pre = inherited.pre.iter().chain([&request.scripts.pre]);
    for code in pre.filter(|c| !c.trim().is_empty()) {
        let before = scope.clone();
        let (o, s, p) = run_script(
            code.clone(),
            scope.clone(),
            Some(prepared.clone()),
            None,
            info.clone(),
            defaults.clone(),
        )
        .await;
        let ok = absorb(&mut x, o, "Pre-request");
        if !ok {
            x.error = x.tests.last().map(|t| format!("Pre-request script failed: {}", t.message));
            x.sent.method = prepared.method;
            x.sent.url = prepared.url;
            return (x, scope);
        }
        scope = s;
        touched |= p.as_ref().is_some_and(|p| *p != prepared);
        if touched {
            // The script touched the request itself: keep its edits, fill in new variables.
            prepared = resolve_again(p.unwrap_or(prepared), &scope);
        } else if scope != before {
            prepared = http::prepare(&request, inherited.auth.as_ref(), &scope);
        }
    }

    let out = http::execute(&request, &prepared, &defaults).await;
    x.sent = out.sent;
    x.timing = out.timing;
    match out.response {
        Ok(r) => x.response = Some(r),
        Err(e) => x.error = Some(e.to_string()),
    }

    if let Some(res) = x.response.clone() {
        let post = inherited.post.iter().chain([&request.scripts.post]);
        for code in post.filter(|c| !c.trim().is_empty()) {
            let (o, s, _) = run_script(
                code.clone(),
                scope.clone(),
                Some(prepared.clone()),
                Some((res.clone(), x.timing.clone())),
                info.clone(),
                defaults.clone(),
            )
            .await;
            if absorb(&mut x, o, "Test") {
                scope = s;
            }
        }
    }
    (x, scope)
}

fn resolve_again(mut p: http::Prepared, scope: &Scope) -> http::Prepared {
    p.url = scope.resolve(&p.url);
    for h in &mut p.headers {
        h.1 = scope.resolve(&h.1);
    }
    if let http::PreparedBody::Text(t) = &mut p.body {
        *t = scope.resolve(t);
    }
    p
}
