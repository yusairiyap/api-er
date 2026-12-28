//! api-er, a small, happy API testing tool.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod color_card;
mod console;
mod cookies_view;
mod details;
mod env_menu;
mod float;
mod frost;
mod jump;
mod kv;
mod log_text;
mod logs_view;
mod mood;
mod peek;
mod range_picker;
mod repeat;
mod request_view;
mod response_view;
mod runner_view;
mod save_dialog;
mod settings_view;
mod shell;
#[cfg(all(test, windows))]
mod shots;
mod sidebar;
mod soft;
mod state;
mod suggest;
mod theme;
mod transfer;
mod tray;
mod ui;
mod usage;
mod wheel;
#[cfg(test)]
mod window_tests;
mod wizard;
mod zoom;

use api_er_core::store::Store;
use gpui_kit::assets::{Assets as DefaultAssets, icon_assets};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::borrow::Cow;
use std::time::Duration;

// Icons the component library does not ship by default. A name used in the app
// but missing here draws nothing; the test below catches that.
icon_assets!(
    ExtraIcons,
    [
        AppWindow,
        CalendarClock,
        GripVertical,
        ListPlus,
        Table,
        ArrowDownToLine,
        ArrowUpToLine,
        BadgeCheck,
        Braces,
        ChevronsDownUp,
        Circle,
        ClipboardPaste,
        Clock,
        Code,
        Columns2,
        Cookie,
        Crosshair,
        Download,
        ExternalLink,
        Eye,
        FolderPlus,
        Gauge,
        Group,
        Highlighter,
        KeyRound,
        Layers,
        Library,
        ListChecks,
        ListFilter,
        ListX,
        Move,
        PackageOpen,
        Palette,
        Pencil,
        Pin,
        PinOff,
        Plug,
        Redo2,
        RefreshCw,
        Repeat,
        Rows2,
        Save,
        Scissors,
        ScrollText,
        Send,
        Sparkles,
        SquareDashed,
        SunMoon,
        TextCursor,
        Timer,
        Trash,
        Undo2,
        Ungroup,
        Upload,
        WandSparkles,
        X
    ]
);

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(b) => Ok(Some(b)),
            None => DefaultAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut v = ExtraIcons.list(path)?;
        v.extend(DefaultAssets.list(path)?);
        Ok(v)
    }
}

const FONTS: [&[u8]; 6] = [
    include_bytes!("../assets/fonts/Figtree-Regular.ttf"),
    include_bytes!("../assets/fonts/Figtree-Medium.ttf"),
    include_bytes!("../assets/fonts/Figtree-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Figtree-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
];

/// Drop the font's request to have its stems moved onto whole pixels. That snapping is what
/// makes small text look hard and uneven next to other apps. Everything else stays as it is.
fn unsnapped(font: &[u8]) -> Vec<u8> {
    const SMOOTH: u8 = 0x02 | 0x08;
    let mut f = font.to_vec();
    let u16_at = |f: &[u8], i: usize| u16::from_be_bytes([f[i], f[i + 1]]) as usize;
    let u32_at = |f: &[u8], i: usize| (u16_at(f, i) << 16) | u16_at(f, i + 2);
    for table in (0..u16_at(&f, 4)).map(|n| 12 + n * 16) {
        if &f[table..table + 4] == b"gasp" {
            let at = u32_at(&f, table + 8);
            for range in 0..u16_at(&f, at + 2) {
                f[at + 7 + range * 4] = SMOOTH;
            }
        }
    }
    f
}

fn main() {
    let dir = Store::default_dir();
    if tray::wake(&dir) {
        return;
    }
    let store = match Store::open(&dir) {
        Ok(s) => s,
        Err(e) => {
            // Better a working app that forgets than one that does not start.
            eprintln!("api-er: {e:#}, using a temporary folder");
            Store::open(std::env::temp_dir().join("api-er")).expect("a writable folder")
        }
    };
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        // ClearType's coloured edges look harsh on light-on-dark text. Plain smoothing is softer.
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        cx.text_system().add_fonts(FONTS.map(|f| Cow::Owned(unsnapped(f))).to_vec()).expect("bundled fonts");
        state::init(store, cx);
        suggest::init(cx);
        shell::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1360.), px(860.)), cx)),
            window_min_size: Some(size(px(760.), px(520.))),
            app_id: Some("api-er".into()),
            ..TitleBar::window_options()
        };
        // Only in the real app: tests never reach the network.
        cx.spawn(async move |cx| {
            // Starting comes first.
            cx.background_executor().timer(Duration::from_secs(5)).await;
            loop {
                cx.update(|cx| state::state(cx).update(cx, |s, cx| s.look_for_update(cx)));
                cx.background_executor().timer(Duration::from_secs(3600)).await;
            }
        })
        .detach();
        cx.open_window(options, |window, cx| {
            window.set_window_title("api-er");
            frost::smooth(window);
            frost::backdrop(window, theme::skin(cx).bg, true);
            let shell = cx.new(|cx| shell::Shell::new(window, cx));
            let all = shell.downgrade();
            tray::install(window, cx, move |cx| {
                let _ = all.update(cx, |s, cx| s.keep_all(cx));
            });
            // The shell paints the backdrop itself. A second one under it would block the glass.
            cx.new(|cx| gpui_kit::base::Root::new(shell, window, cx).bg(transparent_black()))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::{Assets, FONTS, unsnapped};
    use gpui_kit::AssetSource as _;

    #[test]
    fn fonts_change_in_one_place_only() {
        for font in FONTS {
            let new = unsnapped(font);
            let changed: Vec<_> = (0..font.len()).filter(|i| font[*i] != new[*i]).collect();
            assert_eq!(changed.len(), 1);
            assert_eq!((font[changed[0]], new[changed[0]]), (0x0f, 0x0a));
        }
    }

    /// Every icon named in the sources must be embedded.
    #[test]
    fn icons_are_embedded() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = std::collections::BTreeSet::new();
        for f in std::fs::read_dir(src).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap();
            for part in text.split("IconName::").skip(1) {
                let name: String = part.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                // CircleCheck -> circle-check, Columns2 -> columns-2
                let mut file = String::new();
                for (i, c) in name.chars().enumerate() {
                    if i > 0 && (c.is_ascii_uppercase() || c.is_ascii_digit()) {
                        file.push('-');
                    }
                    file.push(c.to_ascii_lowercase());
                }
                if !name.is_empty() && Assets.load(&format!("icons/{file}.svg")).unwrap().is_none() {
                    missing.insert(name);
                }
            }
        }
        assert!(missing.is_empty(), "add to icon_assets!: {missing:?}");
    }
}
