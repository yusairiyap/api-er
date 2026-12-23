//! Runs many requests: once through in order (functional) or under load
//! (performance). Progress goes out through a callback so the UI can draw live.

use crate::send::{Job, Progress, send};
use crate::vars::{Scope, VarMap};
use crate::{Exchange, Id, Inherited, Request};
use anyhow::{Context as _, Result};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Sleep that ends early on cancel.
    async fn sleep(&self, d: Duration) {
        let end = Instant::now() + d;
        while !self.is_cancelled() && Instant::now() < end {
            tokio::time::sleep((end - Instant::now()).min(Duration::from_millis(50))).await;
        }
    }

    async fn cancelled(&self) {
        while !self.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Put requests in the order someone chose. Ones that were added since go behind the one they
/// follow in the collection.
pub fn arrange(saved: Vec<Request>, order: &[Id]) -> Vec<Request> {
    if order.is_empty() {
        return saved;
    }
    let (mut known, mut new) = (vec![], vec![]);
    let mut before = None;
    for r in saved {
        let id = r.id.clone();
        match order.iter().position(|o| *o == id) {
            Some(at) => known.push((at, r)),
            None => new.push((before, r)),
        }
        before = Some(id);
    }
    known.sort_by_key(|k| k.0);
    let mut out: Vec<Request> = known.into_iter().map(|k| k.1).collect();
    for (before, r) in new {
        let at = before.and_then(|b| out.iter().position(|o| o.id == b)).map_or(0, |i| i + 1);
        out.insert(at, r);
    }
    out
}

#[derive(Clone)]
pub struct Plan {
    pub items: Vec<(Request, Inherited)>,
    pub scope: Scope,
    pub defaults: crate::http::HttpDefaults,
}

#[derive(Clone)]
pub struct FunctionalSpec {
    pub iterations: usize,
    pub delay_ms: u64,
    pub stop_on_error: bool,
    /// 1 runs in order and carries variables forward. More sends that many at once.
    pub parallel: usize,
    /// The very first request wakes the server up: the others wait until it is answered.
    pub warm_up: bool,
    /// One row per iteration; the last row repeats if there are more iterations.
    pub data: Vec<VarMap>,
}

/// Rows from a CSV or JSON data file.
pub fn read_data(name: &str, bytes: &[u8]) -> Result<Vec<VarMap>> {
    if name.to_lowercase().ends_with(".json") {
        let rows: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_slice(bytes).context("Expected a JSON list of objects")?;
        return Ok(rows
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|(k, v)| (k, v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())))
                    .collect()
            })
            .collect());
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut r = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
    let head = r.headers()?.clone();
    let mut out = vec![];
    for row in r.records() {
        let row = row?;
        out.push(head.iter().zip(row.iter()).map(|(k, v)| (k.trim().into(), v.into())).collect());
    }
    Ok(out)
}

/// What happens during a run. `item` counts within the plan.
pub enum Event {
    Started { iteration: usize, item: usize, progress: Progress },
    Done { iteration: usize, item: usize, exchange: Box<Exchange> },
}

/// Returns the scope after the run, with changes made by scripts.
pub async fn functional(
    plan: Plan,
    spec: FunctionalSpec,
    cancel: Cancel,
    on: impl Fn(Event) + Send + Sync + 'static,
) -> Scope {
    let mut scope = plan.scope.clone();
    let total = spec.iterations.max(1);
    let on = Arc::new(on);
    let failed = Arc::new(AtomicBool::new(false));
    let stop = {
        let (failed, cancel, stop_on) = (failed.clone(), cancel.clone(), spec.stop_on_error);
        move || cancel.is_cancelled() || (stop_on && failed.load(Ordering::Relaxed))
    };
    let gate = Arc::new(tokio::sync::Semaphore::new(spec.parallel.max(1)));
    let mut tasks = tokio::task::JoinSet::new();

    'all: for iter in 0..total {
        let data = spec.data.get(iter).or(spec.data.last()).cloned().unwrap_or_default();
        for (item, (req, inh)) in plan.items.iter().enumerate() {
            if stop() {
                break 'all;
            }
            scope.data = data.clone();
            let mut job = Job::new(req.clone(), inh.clone(), scope.clone(), plan.defaults.clone());
            job.info.iteration = iter;
            job.info.iterations = total;
            let started = Event::Started { iteration: iter, item, progress: job.progress.clone() };
            let done = move |x: Exchange| Event::Done { iteration: iter, item, exchange: Box::new(x) };
            let warming = spec.warm_up && (iter, item) == (0, 0);
            if spec.parallel > 1 && !warming {
                let permit = gate.clone().acquire_owned().await.expect("gate stays open");
                // The wait may have been for the one that failed.
                if stop() {
                    break 'all;
                }
                on(started);
                let (on, failed, cancel) = (on.clone(), failed.clone(), cancel.clone());
                tasks.spawn(async move {
                    let _permit = permit;
                    tokio::select! {
                        (x, _) = send(job) => {
                            if !x.ok() { failed.store(true, Ordering::Relaxed); }
                            on(done(x));
                        }
                        _ = cancel.cancelled() => {}
                    }
                });
            } else {
                on(started);
                tokio::select! {
                    (x, after) = send(job) => {
                        if !x.ok() { failed.store(true, Ordering::Relaxed); }
                        if spec.parallel <= 1 { scope = after; }
                        on(done(x));
                    }
                    _ = cancel.cancelled() => break 'all,
                }
            }
            if spec.delay_ms > 0 {
                cancel.sleep(Duration::from_millis(spec.delay_ms)).await;
            }
        }
        scope.local.clear();
    }
    while tasks.join_next().await.is_some() {}
    scope.data.clear();
    scope
}

/// The numbers worth knowing about a handful of response times.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spread {
    pub average: f64,
    pub median: f64,
    pub min: f64,
    pub max: f64,
}

/// `None` without any times.
pub fn spread(times: &[f64]) -> Option<Spread> {
    let mut t = times.to_vec();
    t.sort_by(f64::total_cmp);
    let (min, max) = (*t.first()?, *t.last()?);
    let mid = t.len() / 2;
    let median = if t.len() % 2 == 1 { t[mid] } else { (t[mid - 1] + t[mid]) / 2. };
    Some(Spread { average: t.iter().sum::<f64>() / t.len() as f64, median, min, max })
}

// ---- performance ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Load {
    /// Keep going for this long.
    Seconds(u64),
    /// Stop after this many requests in total.
    Requests(usize),
}

#[derive(Clone)]
pub struct LoadSpec {
    /// 1 is sequential: the next request starts when the previous one ends.
    pub users: usize,
    pub load: Load,
    /// Spread the start of the users over this many seconds.
    pub ramp_s: u64,
    pub think_ms: u64,
    /// Send the first request once before the clock starts, and count it nowhere.
    pub warm_up: bool,
}

/// Log-scaled latency histogram: constant memory, about 3% error.
#[derive(Clone)]
pub struct Histogram {
    buckets: Vec<u32>,
    count: u64,
    sum: f64,
    pub min: f64,
    pub max: f64,
}

const SUB: usize = 32;

impl Default for Histogram {
    fn default() -> Self {
        Self { buckets: vec![0; 40 * SUB], count: 0, sum: 0.0, min: f64::INFINITY, max: 0.0 }
    }
}

impl Histogram {
    pub fn add(&mut self, ms: f64) {
        let us = (ms * 1000.0).max(1.0);
        let ix = (us.log2() * SUB as f64) as usize;
        let last = self.buckets.len() - 1;
        self.buckets[ix.min(last)] += 1;
        self.count += 1;
        self.sum += ms;
        self.min = self.min.min(ms);
        self.max = self.max.max(ms);
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn mean(&self) -> f64 {
        if self.count == 0 { 0.0 } else { self.sum / self.count as f64 }
    }

    pub fn percentile(&self, p: f64) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let want = ((p / 100.0) * self.count as f64).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (i, n) in self.buckets.iter().enumerate() {
            seen += *n as u64;
            if seen >= want {
                let mid = 2f64.powf((i as f64 + 0.5) / SUB as f64) / 1000.0;
                return mid.clamp(self.min, self.max);
            }
        }
        self.max
    }

    /// Counts over `n` equal-width latency bars between min and p99.
    pub fn bars(&self, n: usize) -> Vec<(f64, u64)> {
        if self.count == 0 || n == 0 {
            return vec![];
        }
        let (lo, hi) = (self.min, self.percentile(99.0).max(self.min + 0.001));
        let w = (hi - lo) / n as f64;
        let mut out: Vec<_> = (0..n).map(|i| (lo + w * i as f64, 0u64)).collect();
        for (i, c) in self.buckets.iter().enumerate().filter(|(_, c)| **c > 0) {
            let v = 2f64.powf((i as f64 + 0.5) / SUB as f64) / 1000.0;
            let at = ((v - lo) / w).max(0.0) as usize;
            out[at.min(n - 1)].1 += *c as u64;
        }
        out
    }
}

/// One second of a load test.
#[derive(Clone, Default)]
pub struct Tick {
    pub second: usize,
    pub errors: u64,
    pub users: usize,
    pub latency: Histogram,
}

#[derive(Clone, Default)]
pub struct LoadStats {
    pub total: Histogram,
    pub errors: u64,
    pub bytes: u64,
    pub ticks: Vec<Tick>,
    /// status code (0 = no response) -> count
    pub statuses: std::collections::BTreeMap<u16, u64>,
    /// request name -> latency and errors, in run order
    pub per_request: Vec<(String, Histogram, u64)>,
    /// First few distinct failures, for the "why" list.
    pub failures: Vec<(String, u64)>,
    pub elapsed_s: f64,
    /// The request before the test is out.
    pub warming: bool,
    pub done: bool,
}

impl LoadStats {
    pub fn rps(&self) -> f64 {
        if self.elapsed_s <= 0.0 { 0.0 } else { self.total.count() as f64 / self.elapsed_s }
    }

    pub fn error_rate(&self) -> f64 {
        if self.total.count() == 0 { 0.0 } else { self.errors as f64 / self.total.count() as f64 }
    }

    fn record(&mut self, second: usize, users: usize, item: usize, x: &Exchange) {
        while self.ticks.len() <= second {
            let n = self.ticks.len();
            self.ticks.push(Tick { second: n, users, ..Default::default() });
        }
        let (ms, ok) = (x.timing.total_ms, x.ok());
        self.total.add(ms);
        self.bytes += x.bytes() as u64;
        *self.statuses.entry(x.status()).or_default() += 1;
        let t = &mut self.ticks[second];
        t.latency.add(ms);
        t.users = users;
        let r = &mut self.per_request[item];
        r.1.add(ms);
        if !ok {
            t.errors += 1;
            self.errors += 1;
            r.2 += 1;
            let why = x.error.clone().unwrap_or_else(|| match x.tests.iter().find(|t| !t.passed) {
                Some(t) if x.status() < 400 => format!("{}: {}", t.name, t.message),
                _ if x.steps.iter().any(|s| s.matched == Some(false)) => "Expected reply not found".into(),
                _ => format!("HTTP {}", x.status()),
            });
            let room = self.failures.len() < 20;
            match self.failures.iter_mut().find(|f| f.0 == why) {
                Some(f) => f.1 += 1,
                None if room => self.failures.push((why, 1)),
                None => {}
            }
        }
    }
}

/// Runs the plan with many virtual users. Read `stats` at any time.
pub async fn load(plan: Plan, spec: LoadSpec, cancel: Cancel, stats: Arc<Mutex<LoadStats>>) {
    let plan = Arc::new(plan);
    {
        let mut s = stats.lock().unwrap();
        *s = LoadStats::default();
        s.per_request = plan.items.iter().map(|(r, _)| (r.name.clone(), Default::default(), 0)).collect();
    }
    if plan.items.is_empty() {
        stats.lock().unwrap().done = true;
        return;
    }
    if spec.warm_up {
        stats.lock().unwrap().warming = true;
        let (req, inh) = plan.items[0].clone();
        tokio::select! {
            _ = send(Job::new(req, inh, plan.scope.clone(), plan.defaults.clone())) => {}
            _ = cancel.cancelled() => {}
        }
        stats.lock().unwrap().warming = false;
    }
    let start = Instant::now();
    let issued = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let users = spec.users.max(1);
    let deadline = match spec.load {
        Load::Seconds(s) => Some(start + Duration::from_secs(s.max(1))),
        Load::Requests(_) => None,
    };
    let mut set = tokio::task::JoinSet::new();
    for u in 0..users {
        let (plan, stats, cancel, spec) = (plan.clone(), stats.clone(), cancel.clone(), spec.clone());
        let (issued, active) = (issued.clone(), active.clone());
        set.spawn(async move {
            let ramp = Duration::from_secs(spec.ramp_s).mul_f64(u as f64 / users as f64);
            cancel.sleep(ramp).await;
            active.fetch_add(1, Ordering::Relaxed);
            let mut scope = plan.scope.clone();
            let mut iter = 0;
            'user: loop {
                for (ix, (req, inh)) in plan.items.iter().enumerate() {
                    let out_of_time = deadline.is_some_and(|d| Instant::now() >= d);
                    let out_of_budget = matches!(spec.load, Load::Requests(n)
                        if issued.fetch_add(1, Ordering::Relaxed) >= n);
                    if cancel.is_cancelled() || out_of_time || out_of_budget {
                        break 'user;
                    }
                    let mut job = Job::new(req.clone(), inh.clone(), scope.clone(), plan.defaults.clone());
                    job.info.iteration = iter;
                    // Requests still running at the deadline are cut, not counted.
                    let end = async {
                        match deadline {
                            Some(d) => tokio::time::sleep_until(d.into()).await,
                            None => std::future::pending().await,
                        }
                    };
                    let (x, after) = tokio::select! {
                        r = send(job) => r,
                        _ = cancel.cancelled() => break 'user,
                        _ = end => break 'user,
                    };
                    scope = after;
                    let sec = start.elapsed().as_secs() as usize;
                    stats.lock().unwrap().record(sec, active.load(Ordering::Relaxed), ix, &x);
                    if spec.think_ms > 0 {
                        cancel.sleep(Duration::from_millis(spec.think_ms)).await;
                    }
                }
                iter += 1;
                scope.local.clear();
            }
            active.fetch_sub(1, Ordering::Relaxed);
        });
    }
    let clock = {
        let stats = stats.clone();
        tokio::spawn(async move {
            loop {
                stats.lock().unwrap().elapsed_s = start.elapsed().as_secs_f64();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    };
    while set.join_next().await.is_some() {}
    clock.abort();
    let mut s = stats.lock().unwrap();
    s.elapsed_s = start.elapsed().as_secs_f64();
    s.done = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_order_survives_changes() {
        let all = |ids: &str| -> Vec<crate::Request> {
            ids.chars().map(|c| crate::Request { id: c.into(), ..Default::default() }).collect()
        };
        let run = |saved: &str, order: &str| -> String {
            let order: Vec<_> = order.chars().map(String::from).collect();
            super::arrange(all(saved), &order).into_iter().map(|r| r.id).collect()
        };
        assert_eq!(run("abc", ""), "abc");
        assert_eq!(run("abc", "cab"), "cab");
        // b is gone; x and y came after a, z before everything.
        assert_eq!(run("zaxyc", "cba"), "zcaxy");
    }

    #[test]
    fn percentiles_are_close() {
        let mut h = Histogram::default();
        (1..=1000).for_each(|i| h.add(i as f64));
        for (p, want) in [(50.0, 500.0), (95.0, 950.0), (99.0, 990.0)] {
            let got = h.percentile(p);
            assert!((got - want).abs() / want < 0.04, "p{p} was {got}");
        }
        assert_eq!(h.bars(10).iter().map(|b| b.1).sum::<u64>(), 1000);
        assert_eq!(h.mean(), 500.5);
    }

    #[test]
    fn spread_of_a_few() {
        assert_eq!(spread(&[]), None);
        let s = spread(&[40., 10., 100., 30.]).unwrap();
        assert_eq!(s, Spread { average: 45., median: 35., min: 10., max: 100. });
        assert_eq!(spread(&[7.]).unwrap().median, 7.);
    }

    #[test]
    fn data_files() {
        let c = read_data("a.csv", "\u{feff}id,name\n1,\"a,b\"\n2,c\n".as_bytes()).unwrap();
        assert_eq!((c.len(), c[0]["name"].as_str()), (2, "a,b"));
        let j = read_data("a.JSON", br#"[{"id":1,"n":"x"}]"#).unwrap();
        assert_eq!(j[0]["id"], "1");
    }
}
