//! What api-er itself takes of the computer, for the corner of the status bar.

use crate::ui::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// How often it looks.
const EVERY: Duration = Duration::from_secs(2);

pub struct Usage {
    /// Processor time so far, and when that was read.
    last: Option<(Duration, Instant)>,
    /// Share of the whole processor, 0 to 100, as Task Manager counts.
    cpu: f64,
    ram: u64,
    _task: Task<()>,
}

impl Usage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let _task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                if this.update(cx, |u, cx| u.look(cx)).is_err() {
                    break;
                }
            }
        });
        let mut u = Self { last: None, cpu: 0., ram: 0, _task };
        u.look(cx);
        u
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let Some((busy, ram)) = sys::now() else { return };
        let at = Instant::now();
        if let Some((before, then)) = self.last.replace((busy, at)) {
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
            self.cpu = share(busy.saturating_sub(before), at - then, cores);
        }
        self.ram = ram;
        cx.notify();
    }
}

fn share(busy: Duration, passed: Duration, cores: usize) -> f64 {
    let all = passed.as_secs_f64() * cores as f64;
    if all > 0. { (busy.as_secs_f64() / all * 100.).min(100.) } else { 0. }
}

/// Log lines that came in since the last look, and their size.
static CAME: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

pub fn came(lines: usize, bytes: usize) {
    CAME[0].fetch_add(lines, Ordering::Relaxed);
    CAME[1].fetch_add(bytes, Ordering::Relaxed);
}

/// How fast logs come in. Shows nothing while that is slow.
#[derive(Default)]
pub struct Flow {
    /// What came in each of the last looks. CloudWatch brings lines in bursts, so one look says little.
    past: VecDeque<(usize, usize, Duration)>,
    lines: usize,
    bytes: usize,
    shows: bool,
}

impl Flow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        CAME.iter().for_each(|n| n.store(0, Ordering::Relaxed));
        cx.spawn(async move |this, cx| {
            loop {
                let then = Instant::now();
                cx.background_executor().timer(EVERY).await;
                let [lines, bytes] = [0, 1].map(|i| CAME[i].swap(0, Ordering::Relaxed));
                let passed = then.elapsed().max(EVERY);
                let done = this.update(cx, |f, cx| {
                    let was = f.shows;
                    f.count(lines, bytes, passed);
                    if was || f.shows {
                        cx.notify();
                    }
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::default()
    }

    fn count(&mut self, lines: usize, bytes: usize, passed: Duration) {
        self.past.push_back((lines, bytes, passed));
        if self.past.len() > 5 {
            self.past.pop_front();
        }
        let passed: Duration = self.past.iter().map(|p| p.2).sum();
        let each = |n: usize| (n as f64 / passed.as_secs_f64()).round() as usize;
        self.lines = each(self.past.iter().map(|p| p.0).sum());
        self.bytes = each(self.past.iter().map(|p| p.1).sum());
        // It takes more to show up than to stay, so it does not come and go.
        self.shows = self.lines >= if self.shows { 5 } else { 10 };
    }
}

/// `1,234,567`
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Render for Flow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let tip = format!("New log lines, {} each second", bytes(self.bytes));
        div().flex_none().when(self.shows, |d| {
            d.child(
                h_flex()
                    .id("log-flow")
                    .px_2()
                    .gap_1()
                    .text_xs()
                    .child(icon(IconName::ScrollText).xsmall().text_color(k.muted))
                    .child(div().text_color(k.text).font_family(CODE_FONT).child(thousands(self.lines)))
                    .child(div().text_color(k.muted).child("lines/s"))
                    .tip(tip)
                    .test_support(),
            )
        })
    }
}

impl Render for Usage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let part = |name: &'static str, value: String| {
            h_flex()
                .gap_1()
                .child(div().text_color(k.muted).child(name))
                .child(div().text_color(k.text).font_family(CODE_FONT).child(value))
        };
        h_flex()
            .id("usage")
            .flex_none()
            .px_2()
            .gap_3()
            .text_xs()
            .child(part("CPU", format!("{:.1}%", self.cpu)))
            .child(part("RAM", bytes(self.ram as usize)))
            .tip("What api-er uses")
            .test_support()
    }
}

#[cfg(windows)]
mod sys {
    use std::time::Duration;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::*;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    pub fn now() -> Option<(Duration, u64)> {
        let mut t = [FILETIME::default(); 4];
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: both only fill what they are given, for this process.
        let ok = unsafe {
            let me = GetCurrentProcess();
            let [made, ended, kernel, user] = &mut t;
            GetProcessTimes(me, made, ended, kernel, user) != 0
                && K32GetProcessMemoryInfo(me, &mut m, size) != 0
        };
        let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        ok.then(|| (Duration::from_nanos((ticks(t[2]) + ticks(t[3])) * 100), m.WorkingSetSize as u64))
    }
}

#[cfg(not(windows))]
mod sys {
    use std::time::Duration;

    /// From `/proc`, which counts in hundredths of a second and pages of 4 KB.
    pub fn now() -> Option<(Duration, u64)> {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // The name in brackets may hold spaces.
        let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        let n = |i: usize| rest.get(i)?.parse::<u64>().ok();
        Some((Duration::from_millis((n(11)? + n(12)?) * 10), n(21)? * 4096))
    }
}

#[cfg(test)]
mod tests {
    use super::{Flow, share, sys, thousands};
    use std::time::Duration;

    #[test]
    fn only_a_fast_log_shows_its_pace() {
        let two = Duration::from_secs(2);
        let mut f = Flow::default();
        let mut shows = |lines| {
            f.count(lines, 0, two);
            (f.lines, f.shows)
        };
        assert_eq!([shows(12), shows(48), shows(0)], [(6, false), (15, true), (10, true)]);
        // A burst is spread out, and forgotten after a while.
        let after: Vec<_> = (0..5).map(|_| shows(0)).collect();
        assert_eq!((after[0], after[4]), ((8, true), (0, false)));
        assert_eq!([0, 999, 1000, 1234567].map(thousands), ["0", "999", "1,000", "1,234,567"]);
    }

    #[test]
    fn counts_like_task_manager() {
        assert_eq!(share(Duration::from_secs(1), Duration::from_secs(2), 4), 12.5);
        assert_eq!(share(Duration::from_secs(1), Duration::ZERO, 4), 0.);
        if cfg!(any(windows, target_os = "linux")) {
            let (_, ram) = sys::now().unwrap();
            assert!(ram > 1 << 20, "{ram}");
        }
    }
}
