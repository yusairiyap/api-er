//! The icon beside the clock, for those who want api-er to go on in the background when its
//! window is closed.

use crate::state::{settings, state};
use crate::ui::*;
use std::path::Path;

/// What the icon can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Show,
    Quit,
}

/// Whether there is such a place on this system.
pub const THERE: bool = cfg!(windows);

/// Give this window its icon while the setting is on, and hide it instead of closing it.
/// `keep` saves everything, as nothing else does before the computer is switched off.
pub fn install(window: &mut Window, cx: &mut App, keep: impl Fn(&mut App) + 'static) {
    if !THERE {
        return;
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    sys::listen(window, tx);
    window
        .spawn(cx, async move |cx| {
            while let Some(ask) = rx.recv().await {
                let _ = cx.update(|window, cx| match ask {
                    Ask::Show => sys::show(window),
                    Ask::Quit => cx.quit(),
                });
            }
        })
        .detach();
    let mut on = settings(cx).tray;
    sys::icon(window, on);
    window
        .observe(&state(cx), cx, move |_, window, cx| {
            let now = settings(cx).tray;
            if std::mem::replace(&mut on, now) != now {
                sys::icon(window, now);
            }
        })
        .detach();
    cx.on_app_quit(|_| {
        sys::gone();
        async {}
    })
    .detach();
    window.on_window_should_close(cx, move |window, cx| {
        if !settings(cx).tray {
            sys::gone();
            return true;
        }
        keep(cx);
        sys::hide(window);
        false
    });
}

/// Started again while it waits beside the clock: that one shows itself, and `true` says there
/// is nothing left to do here. One of another build is asked to end first.
pub fn wake(home: &Path) -> bool {
    sys::wake(home)
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    pub fn listen(_: &Window, _: tokio::sync::mpsc::UnboundedSender<Ask>) {}
    pub fn icon(_: &Window, _: bool) {}
    pub fn show(_: &Window) {}
    pub fn hide(_: &Window) {}
    pub fn gone() {}
    pub fn wake(_: &Path) -> bool {
        false
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use crate::frost::handle;
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
    use std::time::Instant;
    use tokio::sync::mpsc::UnboundedSender;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use windows_sys::{core::BOOL, w};

    /// Something happened to the icon.
    const ICON: u32 = WM_APP + 71;
    /// Another api-er was started: 0 to show this one, 1 to end it.
    const AGAIN: u32 = WM_APP + 72;
    const HOME: windows_sys::core::PCWSTR = w!("api-er-home");
    const BUILD: windows_sys::core::PCWSTR = w!("api-er-build");

    static ASK: OnceLock<UnboundedSender<Ask>> = OnceLock::new();
    /// What Windows sends when its bar starts anew and has forgotten the icon.
    static BAR: OnceLock<u32> = OnceLock::new();
    /// The window whose icon is there, or 0.
    static SHOWN: AtomicIsize = AtomicIsize::new(0);
    /// It has said where it went.
    static TOLD: AtomicBool = AtomicBool::new(false);
    static MARKS: OnceLock<(isize, isize)> = OnceLock::new();

    fn mark(v: impl Hash) -> isize {
        let mut h = DefaultHasher::new();
        v.hash(&mut h);
        // Never 0, which means that there is none.
        (h.finish() as isize) | 1
    }

    /// The data in use, and the program file as it was at the start.
    fn marks(home: &Path) -> (isize, isize) {
        *MARKS.get_or_init(|| {
            let exe = std::env::current_exe().unwrap_or_default();
            let made = std::fs::metadata(&exe).and_then(|m| m.modified()).ok();
            (mark(home), mark((exe, made)))
        })
    }

    fn data(h: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
    }

    fn write(to: &mut [u16], text: &str) {
        for (to, c) in to.iter_mut().zip(text.encode_utf16()) {
            *to = c;
        }
    }

    unsafe fn add(h: HWND) {
        let mut d = data(h);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = ICON;
        write(&mut d.szTip, "api-er");
        // SAFETY: plain calls; icon 1 is the one of the exe.
        unsafe {
            let (x, y) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            let one = 1 as windows_sys::core::PCWSTR;
            d.hIcon = LoadImageW(GetModuleHandleW(std::ptr::null()), one, IMAGE_ICON, x, y, LR_SHARED) as _;
            Shell_NotifyIconW(NIM_ADD, &d);
        }
    }

    pub fn icon(window: &Window, on: bool) {
        let Some(h) = handle(window) else { return };
        if !on {
            return gone();
        }
        SHOWN.store(h as isize, Relaxed);
        // SAFETY: a live window of this thread.
        unsafe { add(h) };
    }

    pub fn gone() {
        let h = SHOWN.swap(0, Relaxed);
        if h != 0 {
            // SAFETY: at worst there is no such icon any more.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &data(h as HWND)) };
        }
    }

    pub fn show(window: &Window) {
        let Some(h) = handle(window) else { return };
        // SAFETY: a live window of this thread.
        unsafe {
            RemovePropW(h, HOME);
            RemovePropW(h, BUILD);
            ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
            SetForegroundWindow(h);
        }
    }

    pub fn hide(window: &Window) {
        let Some(h) = handle(window) else { return };
        // SAFETY: a live window of this thread.
        unsafe {
            if let Some((home, build)) = MARKS.get() {
                SetPropW(h, HOME, *home as _);
                SetPropW(h, BUILD, *build as _);
            }
            ShowWindow(h, SW_HIDE);
            if !TOLD.swap(true, Relaxed) {
                let mut d = data(h);
                d.uFlags = NIF_INFO;
                d.dwInfoFlags = NIIF_NONE;
                write(&mut d.szInfoTitle, "api-er is still running");
                write(&mut d.szInfo, "Click its icon to open it again. Right-click to quit.");
                Shell_NotifyIconW(NIM_MODIFY, &d);
            }
        }
    }

    pub fn listen(window: &Window, tx: UnboundedSender<Ask>) {
        let _ = ASK.set(tx);
        let Some(h) = handle(window) else { return };
        // SAFETY: a live window of this thread. The hook goes away with the window.
        unsafe {
            BAR.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
            SetWindowSubclass(h, Some(on), 2, 0);
        }
    }

    fn ask(a: Ask) {
        if let Some(tx) = ASK.get() {
            let _ = tx.send(a);
        }
    }

    unsafe extern "system" fn on(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        // SAFETY: called by Windows with the window's own handle, on the window's thread.
        unsafe {
            match msg {
                ICON => {
                    match l as u32 {
                        WM_LBUTTONUP | NIN_BALLOONUSERCLICK => ask(Ask::Show),
                        WM_RBUTTONUP => menu(h),
                        _ => {}
                    }
                    return 0;
                }
                AGAIN => {
                    ask(if w == 0 { Ask::Show } else { Ask::Quit });
                    return 0;
                }
                m if Some(&m) == BAR.get() && SHOWN.load(Relaxed) != 0 => add(h),
                _ => {}
            }
            DefSubclassProc(h, msg, w, l)
        }
    }

    unsafe fn menu(h: HWND) {
        // SAFETY: plain calls on a menu made and freed here.
        unsafe {
            let m = CreatePopupMenu();
            AppendMenuW(m, MF_STRING, 1, w!("Open api-er"));
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(m, MF_STRING, 2, w!("Quit"));
            SetMenuDefaultItem(m, 1, 0);
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Or the menu stays when one clicks elsewhere.
            SetForegroundWindow(h);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let picked = TrackPopupMenu(m, flags, at.x, at.y, 0, h, std::ptr::null());
            PostMessageW(h, WM_NULL, 0, 0);
            DestroyMenu(m);
            match picked {
                1 => ask(Ask::Show),
                2 => ask(Ask::Quit),
                _ => {}
            }
        }
    }

    /// Looks for a hidden window with the same data. `l` points to the mark and the answer.
    unsafe extern "system" fn look(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is what `find` passes, which waits for this.
        unsafe {
            let (home, found) = &mut *(l as *mut (isize, HWND));
            if GetPropW(h, HOME) as isize == *home {
                *found = h;
                return 0;
            }
        }
        1
    }

    fn find(home: isize) -> Option<HWND> {
        let mut out: (isize, HWND) = (home, std::ptr::null_mut());
        // SAFETY: `out` outlives the call.
        unsafe { EnumWindows(Some(look), &mut out as *mut _ as LPARAM) };
        (!out.1.is_null()).then_some(out.1)
    }

    pub fn wake(home: &Path) -> bool {
        let (home, build) = marks(home);
        let Some(h) = find(home) else { return false };
        // SAFETY: messages to a window that may be gone meanwhile, which only fails.
        unsafe {
            let same = GetPropW(h, BUILD) as isize == build;
            let mut id = 0;
            GetWindowThreadProcessId(h, &mut id);
            AllowSetForegroundWindow(id);
            PostMessageW(h, AGAIN, !same as usize, 0);
            if same {
                return true;
            }
            let since = Instant::now();
            while IsWindow(h) != 0 && since.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        false
    }
}
