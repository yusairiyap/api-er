//! The icon beside the clock, for those who want api-er to go on in the background when its
//! window is closed.

use crate::state::{settings, state};
use crate::ui::*;
use std::path::Path;

/// What the icon can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
// Only Windows has the icon that asks for a menu.
#[cfg_attr(not(windows), allow(dead_code))]
enum Ask {
    Show,
    Menu,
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
                    Ask::Menu => cx.defer(open_menu),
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

// ---- its menu ----------------------------------------------------------------------

/// The menu of the icon, a small window of its own: the main one is usually hidden then.
struct TrayMenu {
    at: Option<usize>,
    focus: FocusHandle,
    pick: fn(Ask),
}

const ITEMS: [(&str, IconName, Ask); 2] =
    [("Open api-er", IconName::AppWindow, Ask::Show), ("Quit", IconName::X, Ask::Quit)];
const WIDE: f32 = 11.;
const ROW: f32 = 2.;

/// The one that is open.
struct Open(AnyWindowHandle);
impl Global for Open {}

fn menu_window(size: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(Point::default(), size))),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // Shown once it is in its place.
        show: false,
        focus: false,
        ..Default::default()
    }
}

fn open_menu(cx: &mut App) {
    if let Some(Open(old)) = cx.try_global::<Open>() {
        let _ = old.update(cx, |_, window, _| window.remove_window());
    }
    let rem = 16. * settings(cx).scale;
    let size = size(px(WIDE * rem), px((ROW * ITEMS.len() as f32 + 0.5) * rem + 2.));
    cx.open_window(menu_window(size), move |window, cx| {
        cx.set_global(Open(window.window_handle()));
        window.set_rem_size(px(16. * settings(cx).scale));
        let m = cx.new(|cx| TrayMenu { at: None, focus: cx.focus_handle(), pick: sys::ask });
        m.read(cx).focus.clone().focus(window, cx);
        sys::beside_pointer(window, size);
        // Gone as soon as the person turns to something else.
        window
            .spawn(cx, async move |cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                    let gone = cx.update(|window, _| {
                        let gone = !sys::in_front(window);
                        if gone {
                            window.remove_window();
                        }
                        gone
                    });
                    if gone.unwrap_or(true) {
                        break;
                    }
                }
            })
            .detach();
        m
    })
    .detach_and_log_err(cx);
}

impl TrayMenu {
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let n = ITEMS.len();
        match e.keystroke.key.as_str() {
            "down" => self.at = Some(self.at.map_or(0, |a| (a + 1) % n)),
            "up" => self.at = Some(self.at.map_or(n - 1, |a| (a + n - 1) % n)),
            "escape" => window.remove_window(),
            "enter" => {
                if let Some(i) = self.at {
                    self.pick(i, window)
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn pick(&self, i: usize, window: &mut Window) {
        window.remove_window();
        (self.pick)(ITEMS[i].2);
    }
}

impl Render for TrayMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let rows = ITEMS.into_iter().enumerate().map(|(i, (name, picture, _))| {
            h_flex()
                .id(("tray", i))
                .h(rems(ROW))
                .px_2()
                .gap_2p5()
                .rounded(px(6.))
                .cursor_pointer()
                .when(self.at == Some(i), |d| d.bg(k.accent.opacity(0.18)))
                .hover(|d| d.bg(k.accent.opacity(0.18)))
                .child(icon(picture).small().text_color(k.muted))
                .child(name)
                .on_click(cx.listener(move |this, _, window, _| this.pick(i, window)))
                .test_support()
        });
        let card = v_flex()
            .size_full()
            .p_1()
            // Solid also when the main window is frosted.
            .bg(k.surface)
            .border_1()
            .border_color(k.border)
            .text_sm()
            .text_color(k.text)
            .font_family(crate::theme::UI_FONT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .children(rows);
        animate("tray-menu", 150, card, cx, |d, t| d.opacity(0.4 + 0.6 * t))
    }
}

/// Give a window that was never shown the size it should have.
#[cfg(all(test, windows))]
pub fn fit(window: &Window, size: Size<Pixels>) {
    if let Some(h) = crate::frost::handle(window) {
        sys::resize(h, size);
    }
}

#[cfg(test)]
mod tests {
    use super::{Ask, ITEMS, TrayMenu};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};
    use std::sync::Mutex;

    /// A real window, never shown. It needs a graphics card, so it runs when asked for:
    /// `cargo test -p api-er -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn a_hidden_window_gets_its_size() {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*};
        gpui_kit::application().run(|cx| {
            cx.open_window(super::menu_window(size(px(176.), px(74.))), |window, _cx| {
                let h = crate::frost::handle(window).unwrap();
                super::sys::resize(h, size(px(176.), px(74.)));
                let mut r = RECT::default();
                // SAFETY: a live window of this thread.
                let (dots, seen) = unsafe {
                    GetClientRect(h, &mut r);
                    (GetDpiForWindow(h) as f32 / 96., IsWindowVisible(h))
                };
                let want = ((176. * dots).ceil() as i32, (74. * dots).ceil() as i32);
                println!("inside {}x{} at {dots}", r.right, r.bottom);
                let good = (r.right, r.bottom) == want && seen == 0;
                std::process::exit(!good as i32);
                #[allow(unreachable_code)]
                gpui_kit::AppContext::new(_cx, |_| gpui_kit::Empty)
            })
            .detach();
        });
    }

    static PICKED: Mutex<Vec<Ask>> = Mutex::new(vec![]);

    #[gpui_kit::test]
    fn the_menu_of_the_icon_works_by_mouse_and_keys(cx: &mut TestAppContext) {
        crate::window_tests::open("tray", cx);
        for keys in [false, true] {
            let w = cx.open_window(size(px(180.), px(80.)), |window, cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                TrayMenu { at: None, focus, pick: |a| PICKED.lock().unwrap().push(a) }
            });
            cx.update_window(w.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.find(("tray", 1usize)).bounds().bottom() <= px(80.));
                if keys {
                    window.press("down", cx);
                    window.press("down", cx);
                    window.press("enter", cx);
                } else {
                    window.click(("tray", 0usize), cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            assert!(cx.update_window(w.into(), |_, _, _| ()).is_err(), "closed again");
        }
        assert_eq!(*PICKED.lock().unwrap(), [ITEMS[0].2, ITEMS[1].2]);
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    pub fn listen(_: &Window, _: tokio::sync::mpsc::UnboundedSender<Ask>) {}
    pub fn icon(_: &Window, _: bool) {}
    pub fn show(_: &Window) {}
    pub fn hide(_: &Window) {}
    pub fn gone() {}
    pub fn beside_pointer(_: &Window, _: Size<Pixels>) {}
    pub fn in_front(_: &Window) -> bool {
        false
    }
    pub fn ask(_: Ask) {}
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
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::*;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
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

    pub fn ask(a: Ask) {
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
                        WM_RBUTTONUP => ask(Ask::Menu),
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

    /// Make the inside of a window this large. One that starts hidden does not get the size it
    /// was opened with.
    pub fn resize(h: HWND, size: Size<Pixels>) {
        // SAFETY: plain calls on a live window of this thread, with structures made here.
        unsafe {
            let dots = GetDpiForWindow(h) as f32 / 96.;
            let want = [size.width, size.height].map(|v| (f32::from(v) * dots).ceil() as i32);
            let mut edge = [0, 0];
            // The second time with what its frame takes, if it has one.
            for _ in 0..2 {
                let (wide, high) = (want[0] + edge[0], want[1] + edge[1]);
                SetWindowPos(
                    h,
                    std::ptr::null_mut(),
                    0,
                    0,
                    wide,
                    high,
                    SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
                );
                let mut inside = RECT::default();
                GetClientRect(h, &mut inside);
                edge = [wide - inside.right, high - inside.bottom];
            }
        }
    }

    /// Put the menu's window beside the pointer, inside the screen, and in front.
    pub fn beside_pointer(window: &Window, size: Size<Pixels>) {
        let Some(h) = handle(window) else { return };
        // SAFETY: plain calls on a live window of this thread, with structures made here.
        unsafe {
            let round = DWMWCP_ROUND;
            DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &raw const round as _, 4);
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut m);
            // Onto that screen first: its scale may be another, which changes the size.
            let quiet = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER;
            SetWindowPos(h, std::ptr::null_mut(), at.x, at.y, 0, 0, quiet);
            resize(h, size);
            let mut r = RECT::default();
            GetWindowRect(h, &mut r);
            let (wide, high) = (r.right - r.left, r.bottom - r.top);
            let left = at.x.min(m.rcWork.right - wide).max(m.rcWork.left);
            let top = (at.y - high).max(m.rcWork.top);
            SetWindowPos(h, HWND_TOPMOST, left, top, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW);
            SetForegroundWindow(h);
        }
    }

    /// Whether the person is still at this window.
    pub fn in_front(window: &Window) -> bool {
        // SAFETY: takes nothing.
        handle(window).is_some_and(|h| h == unsafe { GetForegroundWindow() })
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
