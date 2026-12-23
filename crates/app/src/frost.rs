//! What Windows draws behind a frosted window, and no flicker while it is resized.
//!
//! When the size changes, the fresh edge shows only the backdrop until the next picture is
//! there. Two things keep that from being seen: the backdrop itself has the colour of the
//! window's frame, and the next picture is drawn right away.

use gpui_kit::{Hsla, Window, WindowBackgroundAppearance};

/// Whether the system tints the glass. If not, the shell has to paint the colour over it.
pub const TINTED: bool = cfg!(windows);

/// Put glass of this colour behind the window, or nothing when it is solid. `blur` is 0 to 2.
/// `new` when there was no glass before: only then does GPUI have to hear of it, and telling
/// it again would take the colour away for a moment.
pub fn backdrop(window: &Window, bg: Hsla, blur: u8, new: bool) {
    if bg.a >= 1. {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        return;
    }
    // Without this GPUI fills the picture with white before it draws.
    if new || !TINTED {
        let clear = blur == 0 && !TINTED;
        window.set_background_appearance(if clear {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Blurred
        });
    }
    // GPUI's own blur has no colour, so the same system call is made again with one.
    #[cfg(windows)]
    sys::tint(window, bg, blur);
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
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SIZE_MINIMIZED, WM_SIZE};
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

    /// The call GPUI makes for `Blurred`, which cannot be given a colour through GPUI.
    pub fn tint(window: &Window, bg: Hsla, blur: u8) {
        const ACRYLIC: u32 = 4;
        // Only a colour, a light blur, and the strong one. Windows takes no radius.
        let state = [2, 3, ACRYLIC][blur.min(2) as usize];
        const ACCENT_POLICY: u32 = 0x13;
        let Some(hwnd) = handle(window) else { return };
        let c = bg.to_rgb();
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        let color = byte(c.a).max(1) << 24 | byte(c.b) << 16 | byte(c.g) << 8 | byte(c.r);
        let mut accent = Accent { state, flags: if state == ACRYLIC { 0 } else { 2 }, color, animation: 0 };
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

    unsafe extern "system" fn on(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        // SAFETY: called by Windows with the window's own handle, on the window's thread.
        unsafe {
            // GPUI first: it takes in the new size.
            let r = DefSubclassProc(h, msg, w, l);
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
