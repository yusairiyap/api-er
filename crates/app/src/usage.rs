//! What api-er itself takes of the computer, for the corner of the status bar.

use crate::ui::*;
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
    use super::{share, sys};
    use std::time::Duration;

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
