//! What Windows draws behind a frosted window, and no flicker while it moves or changes size.
//!
//! Windows blurs late: while the window moves the glass trails behind, and a fresh edge shows
//! bare glass until the next picture is there. So the glass fills up with the colour of the
//! window's frame while that goes on, without any blur, and clears again right after. The
//! next picture is also drawn right away.

use gpui_kit::{Hsla, Window, WindowBackgroundAppearance};

/// Whether the system tints the glass. If not, the shell has to paint the colour over it.
pub const TINTED: bool = cfg!(windows);

/// Put glass of this colour behind the window, or nothing when it is solid.
/// `fade`: fill up and clear in steps when the window moves.
/// `new` when there was no glass before: only then does GPUI have to hear of it, and telling
/// it again would take the colour away for a moment.
pub fn backdrop(window: &Window, bg: Hsla, fade: bool, new: bool) {
    if bg.a >= 1. {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        #[cfg(windows)]
        sys::clear();
        return;
    }
    // Without this GPUI fills the picture with white before it draws.
    if new {
        window.set_background_appearance(WindowBackgroundAppearance::Blurred);
    }
    // GPUI's own blur has no colour, so the same system call is made again with one.
    #[cfg(windows)]
    sys::tint(window, bg, fade);
    #[cfg(not(windows))]
    let _ = fade;
}

/// How full of colour the glass is, on its way between clear and solid.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
struct Fill {
    /// 1 is solid.
    now: f32,
    /// What it rests at.
    rest: f32,
    /// Off: jump instead of fading.
    fade: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Fill {
    /// The next step. Filling up takes 6 of them, clearing 12.
    fn step(self, busy: bool) -> Self {
        let whole = 1. - self.rest;
        let now = match (self.fade, busy) {
            (false, true) => 1.,
            (false, false) => self.rest,
            (true, true) => (self.now + whole / 6.).min(1.),
            (true, false) => (self.now - whole / 12.).max(self.rest),
        };
        Self { now, ..self }
    }
}

/// Draw right after every size change instead of a moment later.
pub fn smooth(window: &Window) {
    #[cfg(windows)]
    sys::smooth(window);
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod sys {
    use super::*;
    use raw_window_handle::RawWindowHandle;
    use std::cell::Cell;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, KillTimer, SIZE_MINIMIZED, SWP_NOMOVE, SWP_NOSIZE, SetTimer, WINDOWPOS,
        WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_SIZE, WM_TIMER, WM_WINDOWPOSCHANGING,
    };
    use windows_sys::s;

    fn handle(window: &Window) -> Option<HWND> {
        // By its full name: `Window` has a `window_handle` of its own.
        match raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
            _ => None,
        }
    }

    #[repr(C)]
    struct Accent {
        state: u32,
        flags: u32,
        /// 0xAABBGGRR
        color: u32,
        animation: u32,
    }

    #[repr(C)]
    struct Attribute {
        kind: u32,
        data: *mut Accent,
        size: usize,
    }

    /// GPUI has a timer of its own on the window, number 1.
    const TIMER: usize = 0xa91e;
    const STEP: u32 = 15;

    #[derive(Clone, Copy)]
    struct Glass {
        /// 0x00BBGGRR
        color: u32,
        fill: Fill,
        /// Held by its title bar or an edge, and moved since.
        held: bool,
        moved: bool,
        until: Option<Instant>,
        /// The timer is on.
        running: bool,
    }

    thread_local! {
        /// The app has one window. `None` while it is solid.
        static GLASS: Cell<Option<Glass>> = const { Cell::new(None) };
    }

    pub fn clear() {
        GLASS.set(None);
    }

    pub fn tint(window: &Window, bg: Hsla, fade: bool) {
        let Some(hwnd) = handle(window) else { return };
        let c = bg.to_rgb();
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        let color = byte(c.b) << 16 | byte(c.g) << 8 | byte(c.r);
        let old = GLASS.get();
        let running = old.is_some_and(|g| g.running);
        // The timer brings it to its new rest by itself.
        let now = old.filter(|_| running).map_or(c.a, |g| g.fill.now.max(c.a));
        let g = Glass {
            color,
            fill: Fill { now, rest: c.a, fade },
            held: old.is_some_and(|g| g.held),
            moved: old.is_some_and(|g| g.moved),
            until: old.and_then(|g| g.until),
            running,
        };
        GLASS.set(Some(g));
        paint(hwnd, &g);
    }

    /// The call GPUI makes for `Blurred`, which cannot be given a colour through GPUI.
    fn paint(hwnd: HWND, g: &Glass) {
        const SOLID: u32 = 1;
        const ACRYLIC: u32 = 4;
        const ACCENT_POLICY: u32 = 0x13;
        // Solid needs no blur at all, which is what makes moving smooth.
        let (state, flags) = if g.fill.now >= 1. { (SOLID, 2) } else { (ACRYLIC, 0) };
        let alpha = ((g.fill.now.clamp(0., 1.) * 255.).round() as u32).max(1);
        let mut accent = Accent { state, flags, color: alpha << 24 | g.color, animation: 0 };
        let mut data = Attribute { kind: ACCENT_POLICY, data: &mut accent, size: size_of::<Accent>() };
        // SAFETY: the function has this shape since Windows 10, and copies what it is given.
        unsafe {
            let user32 = GetModuleHandleA(s!("user32.dll"));
            if let Some(f) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) {
                type Set = unsafe extern "system" fn(HWND, *mut Attribute) -> i32;
                let set: Set = std::mem::transmute(f);
                set(hwnd, &mut data);
            }
        }
    }

    /// The window is about to be elsewhere, or of another size.
    fn stir(h: HWND, sized: bool) {
        let Some(mut g) = GLASS.get() else { return };
        // Maximizing takes Windows a moment to show.
        g.until = Some(Instant::now() + Duration::from_millis(if sized { 260 } else { 120 }));
        g.moved = true;
        let jump = sized && g.fill.now < 1.;
        if jump {
            // The new edge is there at once, so there is no time to fade.
            g.fill.now = 1.;
        }
        let start = !g.running;
        g.running = true;
        GLASS.set(Some(g));
        if jump {
            paint(h, &g);
        }
        if start {
            // SAFETY: a live window of this thread.
            unsafe { SetTimer(h, TIMER, STEP, None) };
        }
    }

    fn hold(on: bool) {
        if let Some(mut g) = GLASS.get() {
            (g.held, g.moved) = (on, false);
            GLASS.set(Some(g));
        }
    }

    fn tick(h: HWND) {
        let glass = GLASS.get();
        let busy = glass.is_some_and(|g| (g.held && g.moved) || g.until.is_some_and(|t| Instant::now() < t));
        if let Some(mut g) = glass {
            let before = g.fill;
            g.fill = before.step(busy);
            g.running = busy || g.fill.now > g.fill.rest;
            GLASS.set(Some(g));
            if g.fill != before {
                paint(h, &g);
            }
            if g.running {
                return;
            }
        }
        // SAFETY: a live window of this thread.
        unsafe { KillTimer(h, TIMER) };
    }

    /// Whether this changes the place and the size.
    fn changes(h: HWND, to: &WINDOWPOS) -> (bool, bool) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a live window, and a place for the answer.
        if unsafe { IsIconic(h) != 0 || GetWindowRect(h, &mut r) == 0 } {
            return (false, false);
        }
        let place = to.flags & SWP_NOMOVE == 0 && (to.x, to.y) != (r.left, r.top);
        let size = to.flags & SWP_NOSIZE == 0 && (to.cx, to.cy) != (r.right - r.left, r.bottom - r.top);
        (place, size)
    }

    unsafe extern "system" fn on(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        match msg {
            WM_TIMER if w == TIMER => {
                tick(h);
                return 0;
            }
            WM_ENTERSIZEMOVE => hold(true),
            WM_EXITSIZEMOVE => hold(false),
            _ => {}
        }
        // SAFETY: called by Windows with the window's own handle, on the window's thread.
        unsafe {
            // GPUI first: it takes in the new size.
            let r = DefSubclassProc(h, msg, w, l);
            if msg == WM_WINDOWPOSCHANGING && l != 0 {
                let (place, size) = changes(h, &*(l as *const WINDOWPOS));
                if place || size {
                    stir(h, size);
                }
            }
            if msg == WM_SIZE && w != SIZE_MINIMIZED as usize {
                RedrawWindow(h, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
            }
            r
        }
    }

    pub fn smooth(window: &Window) {
        if let Some(h) = handle(window) {
            // SAFETY: a live window of this thread. The hook goes away with the window.
            unsafe { SetWindowSubclass(h, Some(on), 1, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Fill;

    #[test]
    fn glass_fills_up_and_clears_again() {
        for rest in [0.1, 0.6, 0.99] {
            let still = Fill { now: rest, rest, fade: true };
            assert_eq!(still.step(false), still);
            let full = (0..7).fold(still, |f, _| f.step(true));
            assert_eq!(full.now, 1.);
            assert!(full.step(false).now < 1.);
            assert_eq!((0..13).fold(full, |f, _| f.step(false)), still);
            let jump = Fill { fade: false, ..still };
            assert_eq!((jump.step(true).now, jump.step(true).step(false).now), (1., rest));
        }
    }
}
