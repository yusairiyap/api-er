//! The full trip of one request: scripts, variables, wire, tests.

use crate::http::{self, HttpDefaults};
use crate::oauth;
use crate::script::{self, Info, ScriptOutput};
use crate::vars::Scope;
use crate::{Auth, ConsoleLine, Exchange, Inherited, Protocol, Request, TestResult, new_id};
use chrono::Local;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// What a request on its way is busy with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    /// The scripts before it.
    Preparing,
    /// On the wire: connecting, or waiting for the server.
    Waiting,
    /// The scripts after it.
    Checking,
}

/// Tells anyone who holds a copy how far a request is.
#[derive(Clone, Default)]
pub struct Progress(Arc<AtomicU8>);

impl Progress {
    fn set(&self, s: Stage) {
        self.0.store(s as u8, Ordering::Relaxed);
    }
    pub fn stage(&self) -> Stage {
        match self.0.load(Ordering::Relaxed) {
            0 => Stage::Preparing,
            1 => Stage::Waiting,
            _ => Stage::Checking,
        }
    }
}

/// Everything needed to send a request away from the UI thread.
#[derive(Clone)]
pub struct Job {
    pub request: Request,
    pub inherited: Inherited,
    pub scope: Scope,
    pub defaults: HttpDefaults,
    pub info: Info,
    pub progress: Progress,
}

impl Job {
    pub fn new(request: Request, inherited: Inherited, scope: Scope, defaults: HttpDefaults) -> Self {
        let info = Info {
            request_name: request.name.clone(),
            request_id: request.id.clone(),
            iteration: 0,
            iterations: 1,
        };
        Self { request, inherited, scope, defaults, info, progress: Progress::default() }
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
    let Job { request, inherited, mut scope, defaults, info, progress } = job;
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
        progress.set(Stage::Waiting);
        crate::telnet::exchange(&request, &scope, &defaults, &mut x).await;
        return (x, scope);
    }

    // Scripts edit the request as written; variables go in once they are done.
    let mut request = request;
    let pre = inherited.pre.iter().cloned().chain([request.scripts.pre.clone()]);
    for code in pre.filter(|c| !c.trim().is_empty()) {
        let written = http::as_written(&request);
        let (o, s, after) =
            run_script(code, scope.clone(), Some(written.clone()), None, info.clone(), defaults.clone())
                .await;
        let ok = absorb(&mut x, o, "Pre-request");
        if !ok {
            x.error = x.tests.last().map(|t| format!("Pre-request script failed: {}", t.message));
            let p = http::prepare(&request, inherited.auth.as_ref(), &scope);
            x.sent.method = p.method;
            x.sent.url = p.url;
            return (x, scope);
        }
        scope = s;
        if let Some(after) = after {
            http::apply_edits(&mut request, &written, after);
        }
    }
    let auth = match &request.auth {
        Auth::Inherit => inherited.auth.as_ref(),
        a => Some(a),
    };
    let own = |h: &crate::Param| h.enabled && h.key.trim().eq_ignore_ascii_case("authorization");
    if let Some(Auth::OAuth2(o)) = auth
        && !request.headers.iter().any(own)
    {
        match oauth::token(o, &scope, &defaults).await {
            Ok((t, new)) => {
                if new {
                    let from = scope.resolve(&o.token_url);
                    let text =
                        format!("New access token from {}", from.split('?').next().unwrap_or_default());
                    x.console.push(ConsoleLine { level: "info".into(), text });
                }
                request.auth = Auth::Bearer { token: t.access };
            }
            Err(e) => {
                let p = http::prepare(&request, None, &scope);
                (x.sent.method, x.sent.url) = (p.method, p.url);
                x.error = Some(format!("{e:#}"));
                return (x, scope);
            }
        }
    }
    let prepared = http::prepare(&request, inherited.auth.as_ref(), &scope);

    progress.set(Stage::Waiting);
    let out = http::execute(&request, &prepared, &defaults).await;
    x.sent = out.sent;
    x.timing = out.timing;
    match out.response {
        Ok(r) => x.response = Some(r),
        Err(e) => x.error = Some(e.to_string()),
    }

    progress.set(Stage::Checking);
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
