//! api-er, a small, happy API testing tool.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod console;
mod details;
mod jump;
mod kv;
mod logs_view;
mod mood;
mod request_view;
mod response_view;
mod runner_view;
mod save_dialog;
mod settings_view;
mod shell;
mod sidebar;
mod state;
mod theme;
mod transfer;
mod ui;
mod wizard;

use api_er_core::store::Store;
use gpui_kit::assets::{Assets as DefaultAssets, icon_assets};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::borrow::Cow;

// Icons the component library does not ship by default. A name used in the app
// but missing here draws nothing; the test below catches that.
icon_assets!(
    ExtraIcons,
    [
        ArrowDownToLine,
        Braces,
        Circle,
        Clock,
        Code,
        Columns2,
        Download,
        FolderPlus,
        Gauge,
        Layers,
        Library,
        ListChecks,
        ListFilter,
        ListX,
        PackageOpen,
        Pencil,
        Pin,
        PinOff,
        Plug,
        Rows2,
        Save,
        ScrollText,
        Send,
        Sparkles,
        SunMoon,
        Timer,
        Trash,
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

fn main() {
    let dir = Store::default_dir();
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
        cx.text_system().add_fonts(FONTS.map(Cow::Borrowed).to_vec()).expect("bundled fonts");
        state::init(store, cx);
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
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("api-er");
            cx.new(|cx| shell::Shell::new(window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::Assets;
    use gpui_kit::AssetSource as _;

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
