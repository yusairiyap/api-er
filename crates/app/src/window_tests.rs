//! The whole window, driven without ever being shown.

use crate::state::state;
use crate::ui::{EditorState, Input, InputState};
use crate::{shell, state, suggest};
use api_er_core::store::{Page, PaneState, Session, Settings, Store, TabState};
use api_er_core::{Environment, Var};
use gpui_kit::base::Root;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, Window, div, point, px, size,
};
use std::time::Duration;

fn var(key: &str, value: &str) -> Var {
    Var { key: key.into(), value: value.into(), enabled: true, secret: false }
}

/// A window on its own data folder, with the variables pane open.
pub fn open(name: &str, cx: &mut TestAppContext) -> AnyWindowHandle {
    let dir = std::env::temp_dir().join(format!("api-er-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        state::init(store, cx);
        suggest::init(cx);
        shell::bind_keys(cx);
        state(cx).update(cx, |s, cx| {
            let mut env = Environment::new("Local");
            env.vars = vec![var("host", "one")];
            let id = env.id.clone();
            s.save_environment(env, cx);
            s.save_globals(vec![var("a", "1"), var("b", "2")], cx);
            s.edit_settings(cx, |s| {
                s.active_env = Some(id);
                s.onboarded = true;
                s.vars_open = true;
                s.animations = false;
            });
        });
    });
    let w = cx.open_window(size(px(1360.), px(860.)), |window, cx| {
        let shell = cx.new(|cx| shell::Shell::new(window, cx));
        Root::new(shell, window, cx)
    });
    cx.run_until_parked();
    w.into()
}

fn click(at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    // Some buttons only appear under the pointer.
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

/// Key and value of each global on screen, without the spare row.
fn globals(window: &mut Window, cx: &mut App) -> String {
    window.render_frame(cx);
    let vars = state(cx).read(cx).globals.clone();
    vars.iter().map(|v| format!("{}={}", v.key, v.value)).collect::<Vec<_>>().join(" ")
}

#[gpui_kit::test]
fn a_removed_variable_comes_back(cx: &mut TestAppContext) {
    let w = open("undo", cx);
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut Window, &mut App)| {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .unwrap();
        // Tables save shortly after the last change.
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| globals(window, cx)).unwrap()
    };
    // From the top: the environment's one, its spare one, then the globals a and b. There is no
    // button to remove a row here: emptied and left, it is gone.
    // A window in the background hears nothing of a field being left.
    cx.update_window(w, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    let remove = |window: &mut Window, cx: &mut App| {
        assert!(window.find_all_by_label("Remove").is_empty());
        for (field, ix) in [("Name", 2), ("Value", 2), ("Value", 3)] {
            click(window.find_all_by_label(field)[ix].bounds().center(), window, cx);
            if ix == 2 {
                window.press("ctrl-a", cx);
                window.press("backspace", cx);
            }
            window.render_frame(cx);
        }
    };
    assert_eq!(act(cx, &remove), "b=2");
    // Two of the environment, then b and the spare one.
    act(cx, &|w, _| assert_eq!(w.find_all_by_label("Value").len(), 4));
    assert_eq!(act(cx, &|w, cx| w.press("ctrl-z", cx)), "a=1 b=2");
    assert_eq!(act(cx, &|w, cx| w.press("ctrl-y", cx)), "b=2");
    assert_eq!(act(cx, &|w, cx| w.click("undo", cx)), "a=1 b=2");
    // Typing in a value: values are the environment's, its spare one, then a.
    let typed = act(cx, &|w, cx| {
        click(w.find_all_by_label("Value")[2].bounds().center(), w, cx);
        w.press("end", cx);
        w.input("23", cx);
    });
    assert_eq!(typed, "a=123 b=2");
    assert_eq!(act(cx, &|w, cx| w.press("ctrl-z", cx)), "a=1 b=2");
    assert_eq!(act(cx, &|w, cx| w.press("ctrl-shift-z", cx)), "a=123 b=2");
}

#[gpui_kit::test]
fn the_space_between_environment_and_globals_moves(cx: &mut TestAppContext) {
    let w = open("split", cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        // The names, top to bottom: the environment's and the globals'.
        let name = |w: &Window| w.find_all("open")[1].bounds().origin;
        let before = name(window);
        let from = point(before.x, before.y - px(12.));
        window.drag(from, from - point(px(0.), px(150.)), cx);
        window.render_frame(cx);
        let moved = f32::from(before.y - name(window).y);
        assert!((moved - 150.).abs() < 6., "moved {moved}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn resting_on_a_variable_shows_its_value(cx: &mut TestAppContext) {
    struct Fields(Entity<InputState>, Entity<EditorState>);
    impl Render for Fields {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(suggest::field(&self.0, Input::new(&self.0), cx))
                .child(div().h(px(200.)).child(suggest::code(&self.1, cx)))
        }
    }
    open("peek", cx);
    let mut fields = None;
    let w = cx.open_window(size(px(700.), px(400.)), |window, cx| {
        let line = suggest::line("{{host}}/x/{{nope}}", "", "", window, cx);
        let code = suggest::script("pm.globals.get(\"b\")", "", window, cx);
        fields = Some((line.clone(), code.clone()));
        let v = cx.new(|_| Fields(line, code));
        Root::new(v, window, cx)
    });
    let (line, code) = fields.unwrap();
    let seen = |i: usize, range: std::ops::Range<usize>, cx: &mut TestAppContext| {
        let card = |w: &Window| w.try_find("peek-card").is_some();
        cx.update_window(w.into(), |_, window, cx| {
            // Off whatever was there before.
            window.pointer_move(point(px(650.), px(390.)), None, cx);
            window.render_frame(cx);
            assert!(!card(window));
            let at = match i {
                0 => line.read(cx).range_to_bounds(&range),
                _ => code.read(cx).range_to_bounds(&range),
            };
            window.pointer_move(at.unwrap().center(), None, cx);
            window.render_frame(cx);
            assert!(!card(window), "not at once");
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            let says = ["host: one", "nope: Add it to the environment or the globals", "b: 2"];
            let hit = says.into_iter().find(|s| window.try_find_by_label(s).is_some());
            assert_eq!(hit.is_some(), card(window));
            hit
        })
        .unwrap()
    };
    assert_eq!(seen(0, 0..8, cx), Some("host: one"));
    assert_eq!(seen(0, 8..11, cx), None);
    assert_eq!(seen(0, 11..19, cx), Some("nope: Add it to the environment or the globals"));
    assert_eq!(seen(1, 16..17, cx), Some("b: 2"));
    assert_eq!(seen(1, 0..9, cx), None);
}

#[gpui_kit::test]
fn the_column_of_names_can_be_dragged(cx: &mut TestAppContext) {
    let w = open("columns", cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        let line = |w: &Window| w.find_all(("names", 0usize))[0].bounds().center();
        let before = line(window);
        window.drag(before, before + point(px(60.), px(0.)), cx);
        window.render_frame(cx);
        let moved = f32::from(line(window).x - before.x);
        assert!((moved - 60.).abs() < 6., "moved {moved}");
        // The globals below follow, so the two halves stay in line.
        assert_eq!(window.find_all(("names", 0usize))[1].bounds().center().x, line(window).x);
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = state(cx).read(cx);
        assert!(s.settings.vars_names > 0.4 && s.settings.pair_names == 0.34);
        assert_eq!(
            s.store.load::<api_er_core::store::Settings>("settings").vars_names,
            s.settings.vars_names
        );
    });
}

#[gpui_kit::test]
fn long_text_shows_its_end(cx: &mut TestAppContext) {
    struct Field(Entity<InputState>, Pixels);
    impl Render for Field {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().w(self.1).child(suggest::field(&self.0, Input::new(&self.0), cx))
        }
    }
    open("end", cx);
    let mut made = None;
    let w = cx.open_window(size(px(700.), px(400.)), |window, cx| {
        let e = suggest::line("https://example.test/a/long/path/to/v6", "", "", window, cx);
        let v = cx.new(|_| Field(e.clone(), px(200.)));
        made = Some((e, v.clone()));
        Root::new(v, window, cx)
    });
    let (e, v) = made.unwrap();
    let at_end = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            let i = e.read(cx);
            let len = i.text().len();
            let last = i.range_to_bounds(&(len - 1..len)).unwrap();
            let field = i.input_bounds();
            assert_eq!(i.cursor(), len);
            assert!(
                last.right() <= field.right() && last.right() > field.right() - px(30.),
                "{last:?} {field:?}"
            );
        })
        .unwrap();
    };
    at_end(cx);
    // Narrower, and with other text.
    v.update(cx, |v, cx| {
        v.1 = px(120.);
        cx.notify();
    });
    at_end(cx);
    cx.update_window(w.into(), |_, window, cx| {
        e.update(cx, |e, cx| e.set_value("https://example.test/another/long/one", window, cx));
    })
    .unwrap();
    at_end(cx);
}

#[gpui_kit::test]
fn everything_settles_where_it_would_without_animations(cx: &mut TestAppContext) {
    let w = open("motion", cx);
    let frames = |cx: &mut TestAppContext, f: &dyn Fn(&mut Window, &mut App)| {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .unwrap();
        for _ in 0..30 {
            cx.run_until_parked();
            cx.update_window(w, |_, window, cx| window.render_frame(cx)).unwrap();
            cx.executor().advance_clock(Duration::from_millis(20));
        }
        cx.update_window(w, |_, window, _| {
            let of = |l: &str| window.find_all_by_label(l).iter().map(|e| e.bounds()).collect::<Vec<_>>();
            [of("Value"), of("Name"), of("Remove")].concat()
        })
        .unwrap()
    };
    let still = frames(cx, &|_, _| {});
    let on = |yes: bool| {
        move |_: &mut Window, cx: &mut App| {
            state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.animations = yes))
        }
    };
    let again = |cx: &mut TestAppContext| {
        frames(cx, &|w, cx| w.press("ctrl-e", cx));
        frames(cx, &|w, cx| w.press("ctrl-e", cx))
    };
    assert_eq!(frames(cx, &on(true)), still);
    // Away and back: the pane slides in and ends in the same place, at the same width.
    assert_eq!(again(cx), still);
}

#[gpui_kit::test]
fn a_pane_comes_back_at_the_width_it_had(cx: &mut TestAppContext) {
    let w = open("widths", cx);
    let press = |cx: &mut TestAppContext, keys: &[&str]| {
        for key in keys {
            cx.update_window(w, |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx)
            })
            .unwrap();
            cx.run_until_parked();
        }
        for _ in 0..3 {
            cx.update_window(w, |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
        }
        cx.update_window(w, |_, window, _| window.try_find("vars-pane").map(|e| e.bounds())).unwrap()
    };
    let first = press(cx, &[]).unwrap();
    cx.update_window(w, |_, window, cx| {
        let edge = point(first.left() - px(shell::GUTTER), first.center().y);
        window.drag(edge, edge - point(px(90.), px(0.)), cx);
    })
    .unwrap();
    let wide = press(cx, &[]).unwrap();
    assert!((wide.size.width - first.size.width - px(90.)).abs() < px(6.), "{first:?} {wide:?}");
    assert_eq!(press(cx, &["ctrl-e"]), None);
    assert_eq!(press(cx, &["ctrl-e"]), Some(wide));
    // The other panes come and go without touching it, open or closed.
    assert_eq!(press(cx, &["ctrl-b"]), Some(wide));
    assert_eq!(press(cx, &["ctrl-e", "ctrl-b", "ctrl-e"]), Some(wide));
    let low = press(cx, &["ctrl-`"]).unwrap();
    assert_eq!((low.left(), low.size.width), (wide.left(), wide.size.width));
    assert_eq!(press(cx, &["ctrl-`"]), Some(wide));
}

#[gpui_kit::test]
fn sizes_are_there_after_a_restart(cx: &mut TestAppContext) {
    let first = open("restart", cx);
    let tab = || TabState { request: Some(Default::default()), dirty: true, ..Default::default() };
    let pane = |column| PaneState { tabs: vec![tab()], column, ..Default::default() };
    let panes = Session { panes: vec![pane(0), pane(1), pane(1)], ..Default::default() };
    let store = cx.update(|cx| state(cx).read(cx).store.clone());
    // Closing saves what was open, so this comes after it.
    cx.update_window(first, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    store.save("session", &panes).unwrap();
    let start = |cx: &mut TestAppContext| {
        // Only what is on disk counts.
        let saved = store.load::<Settings>("settings");
        cx.update(|cx| state(cx).update(cx, |s, _| s.settings = saved));
        let w = cx.open_window(size(px(1360.), px(860.)), |window, cx| {
            let shell = cx.new(|cx| shell::Shell::new(window, cx));
            Root::new(shell, window, cx)
        });
        AnyWindowHandle::from(w)
    };
    let look = |cx: &mut TestAppContext, w: AnyWindowHandle| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(w, |_, window, cx| window.render_frame(cx)).unwrap();
        }
        cx.update_window(w, |_, window, _| {
            let vars = window.find("vars-pane").bounds();
            let undo = window.find_all_by_label("Bulk edit").iter().map(|e| e.bounds()).collect::<Vec<_>>();
            // Panes and tabs count together: each pane comes before its tab.
            let panes = [1usize, 3, 5].map(|id| window.find(("pane", id)).bounds());
            (vars, undo, panes)
        })
        .unwrap()
    };
    let w = start(cx);
    let (vars, tables, [a, b, c]) = look(cx, w);
    assert!((a.size.width - b.size.width).abs() < px(1.) && (b.size.height - c.size.height).abs() < px(1.));
    let drags = [
        (point(vars.left() - px(shell::GUTTER), vars.center().y), point(px(70.), px(0.))),
        (point(a.left() - px(shell::GUTTER), a.center().y), point(px(-40.), px(0.))),
        (point(b.center().x, c.top() - px(shell::GUTTER)), point(px(0.), px(120.))),
    ];
    for (from, by) in drags {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.drag(from, from + by, cx)
        })
        .unwrap();
        look(cx, w);
    }
    // The first two and the split between the variables and the globals.
    let (_, _, [a, b, _]) = look(cx, w);
    cx.update_window(w, |_, window, cx| {
        let from = point(b.left() - px(shell::GUTTER), a.center().y);
        window.drag(from, from + point(px(35.), px(0.)), cx);
        let globals = tables[1].top() - px(24.);
        let from = (0..60).step_by(3).map(|i| point(vars.center().x, globals - px(i as f32)));
        let before = state(cx).read(cx).settings.panes.splits.clone();
        for from in from {
            window.render_frame(cx);
            window.drag(from, from - point(px(0.), px(80.)), cx);
            if state(cx).read(cx).settings.panes.splits != before {
                break;
            }
        }
    })
    .unwrap();
    let before = look(cx, w);
    assert_ne!(before.1, tables);
    assert_ne!(before.0.size.width, vars.size.width);
    assert!(before.2[0].size.width > before.2[1].size.width + px(30.), "{before:?}");
    assert!(before.2[1].size.height > before.2[2].size.height + px(100.));
    // The open tabs are saved shortly after the last change.
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let sizes = store.load::<Settings>("settings").panes;
    assert!(sizes.sidebar.is_some() && sizes.vars.is_some() && sizes.console.is_none(), "{sizes:?}");
    cx.update_window(w, |_, window, _| window.remove_window()).unwrap();

    let w = start(cx);
    let after = look(cx, w);
    let flat = |(vars, tables, panes): &(Bounds<Pixels>, Vec<Bounds<Pixels>>, [Bounds<Pixels>; 3])| {
        let all = [vars].into_iter().chain(tables).chain(panes);
        all.flat_map(|b| [b.left(), b.top(), b.size.width, b.size.height]).collect::<Vec<_>>()
    };
    for (x, y) in flat(&before).into_iter().zip(flat(&after)) {
        assert!((x - y).abs() < px(1.5), "{before:?} {after:?}");
    }
}

#[gpui_kit::test]
fn closing_the_window_loses_nothing(cx: &mut TestAppContext) {
    use state::Go;
    let start = |cx: &mut TestAppContext| -> AnyWindowHandle {
        let w = cx.open_window(size(px(1360.), px(860.)), |window, cx| {
            let shell = cx.new(|cx| shell::Shell::new(window, cx));
            Root::new(shell, window, cx)
        });
        w.into()
    };
    let w = open("reopen", cx);
    let store = cx.update(|cx| state(cx).read(cx).store.clone());
    let mut kept = api_er_core::Collection::new("Shop");
    let (folder, mut saved) = (kept.root.id.clone(), api_er_core::Request::default());
    saved.url = "http://saved".into();
    kept.root.items.push(api_er_core::Item::Request(Box::new(saved.clone())));
    let env = cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            store.save_collection(&kept).unwrap();
            s.collections = store.collections();
            let set = api_er_core::store::LogSet { id: "set".into(), name: "Till".into(), logs: vec![] };
            s.save_log_set(set, cx);
            cx.notify();
            s.environments[0].id.clone()
        })
    });
    let draft = api_er_core::Request { url: "http://draft".into(), ..Default::default() };
    let pages = [
        Go::Request(Box::new(saved.clone())),
        Go::Folder(folder.clone()),
        Go::Environment(env.clone()),
        Go::Globals,
        Go::Runner(Some(folder.clone())),
        Go::Logs,
        Go::LogSet("set".into()),
        Go::Settings,
        Go::Request(Box::new(draft.clone())),
    ];
    for g in pages {
        cx.update(|cx| state(cx).update(cx, |s, cx| s.go(g, cx)));
        cx.run_until_parked();
    }
    // Back to the saved one in the first tab, and type in it.
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-tab", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.update(|cx| state(cx).update(cx, |s, cx| s.go(Go::Request(Box::new(saved.clone())), cx)));
    cx.run_until_parked();
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        let url = window.find("url").bounds();
        click(url.center(), window, cx);
        window.press("end", cx);
        window.input("/edited", cx);
    })
    .unwrap();
    cx.run_until_parked();
    // No time passes: closed right after the last key.
    let close = |cx: &mut TestAppContext, w: AnyWindowHandle| {
        cx.update_window(w, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        store.load::<Session>("session")
    };
    let first = close(cx, w);
    let tabs = &first.panes[0].tabs;
    let kinds: Vec<_> = tabs.iter().map(|t| t.page.clone()).collect();
    let all = [
        Page::Request,
        Page::Folder(folder.clone()),
        Page::Environment(Some(env)),
        Page::Environment(None),
        Page::Runner(folder),
        Page::Logs,
        Page::LogSet("set".into()),
        Page::Settings,
        Page::Request,
    ];
    assert_eq!(kinds, all);
    let url = |t: &TabState| (t.request.as_ref().unwrap().url.clone(), t.dirty);
    assert_eq!(url(&tabs[0]), ("http://saved/edited".into(), true));
    assert_eq!(url(&tabs[8]), ("http://draft".into(), true));
    assert_eq!(first.panes[0].active, 0);
    // The saved request itself is untouched until someone saves.
    assert_eq!(store.collections()[0].requests(None)[0].url, "http://saved");

    // What comes back is the same, so closing again writes the same.
    let w = start(cx);
    cx.run_until_parked();
    let again = close(cx, w);
    assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&first).unwrap());

    // Tabs of things that are gone are left out, and the one in front stays in front.
    cx.update(|cx| state(cx).update(cx, |s, _| s.collections.clear()));
    let mut gone = first.clone();
    gone.panes[0].active = 8;
    store.save("session", &gone).unwrap();
    let w = start(cx);
    let last = close(cx, w);
    assert_eq!((last.panes[0].tabs.len(), last.panes[0].active), (7, 6));
}

/// A window with a collection of two folders, and requests `a`, `b` and `c` in tabs 2, 3 and 4.
fn with_tabs(name: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, [api_er_core::Id; 2]) {
    let w = open(name, cx);
    let mut c = api_er_core::Collection::new("Shop");
    let folders = ["One", "Two"].map(|n| {
        let mut f = api_er_core::Folder::new(n);
        f.items.push(api_er_core::Item::Request(Box::default()));
        let id = f.id.clone();
        c.root.items.push(api_er_core::Item::Folder(f));
        id
    });
    cx.update(|cx| state(cx).update(cx, |s, cx| s.add_collection(c, cx)));
    for n in ["a", "b", "c"] {
        let r = api_er_core::Request { name: n.into(), url: "http://x".into(), ..Default::default() };
        go(state::Go::Request(Box::new(r)), cx);
    }
    // What is unsaved would ask before it closes.
    (w, folders)
}

fn go(g: state::Go, cx: &mut TestAppContext) {
    cx.update(|cx| state(cx).update(cx, |s, cx| s.go(g, cx)));
    cx.run_until_parked();
}

/// Draw, do `f`, and return the session a moment later.
fn after(w: AnyWindowHandle, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) -> Session {
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        f(window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(w, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| state(cx).read(cx).store.load("session"))
}

/// The tabs of the first pane as `name` or `name:group`.
fn names(s: &Session) -> String {
    let p = &s.panes[0];
    let name = |t: &TabState| {
        let group = t.group.map(|g| format!(":{}", p.groups[g].name)).unwrap_or_default();
        format!("{}{group}", t.request.as_ref().map_or("-", |r| r.name.as_str()))
    };
    p.tabs.iter().map(name).collect::<Vec<_>>().join(" ")
}

#[gpui_kit::test]
fn tabs_stack_into_groups(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("groups", cx);
    let tab = |w: &Window, id: usize| w.find(("tab", id)).bounds();
    // Onto the middle of another: one group, which asks for its name.
    let s = after(w, cx, |w, cx| {
        let (a, c) = (tab(w, 2).center(), tab(w, 4).center());
        w.drag(c, a, cx)
    });
    assert_eq!(names(&s), "a:Group c:Group b");
    after(w, cx, |w, cx| w.input("Pay", cx));
    let s = after(w, cx, |w, cx| w.press("enter", cx));
    assert_eq!(names(&s), "a:Pay c:Pay b");
    // The left end of a tab is a place beside it, and the group's name takes tabs in.
    let left = |b: Bounds<Pixels>| point(b.left() + px(4.), b.center().y);
    let s = after(w, cx, |w, cx| w.drag(tab(w, 3).center(), left(tab(w, 4)), cx));
    assert_eq!(names(&s), "a:Pay b:Pay c:Pay");
    let chip = |w: &Window| w.find(("group", 5usize)).bounds();
    let s = after(w, cx, |w, cx| w.drag(tab(w, 4).center(), left(chip(w)), cx));
    assert_eq!(names(&s), "c a:Pay b:Pay");
    let s = after(w, cx, |w, cx| w.drag(tab(w, 4).center(), chip(w).center(), cx));
    assert_eq!(names(&s), "a:Pay b:Pay c:Pay");
    // Folded, only the tab in front stays.
    let s = after(w, cx, |w, cx| click(chip(w).center(), w, cx));
    assert!(s.panes[0].groups[0].folded);
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, w, _| [2usize, 3, 4].map(|id| w.try_find(("tab", id)).is_some())).unwrap()
    };
    assert_eq!(shown(cx), [false, false, true]);
    let s = after(w, cx, |w, cx| click(chip(w).center(), w, cx));
    assert!(!s.panes[0].groups[0].folded);
    assert_eq!(shown(cx), [true; 3]);
}

#[gpui_kit::test]
fn a_double_click_closes_one_tab(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("double", cx);
    go(state::Go::Globals, cx);
    go(state::Go::Settings, cx);
    after(w, cx, |w, cx| w.click(("tab", 5usize), cx));
    let s = after(w, cx, |w, cx| w.double_click(("tab", 5usize), cx));
    let pages: Vec<_> = s.panes[0].tabs.iter().map(|t| t.page.clone()).collect();
    assert_eq!(pages, [Page::Request, Page::Request, Page::Request, Page::Settings]);
}

#[gpui_kit::test]
fn an_unused_runner_tab_takes_the_next_folder(cx: &mut TestAppContext) {
    let (w, [one, two]) = with_tabs("runners", cx);
    for id in [&one, &two, &one, &two] {
        go(state::Go::Runner(Some(id.clone())), cx);
    }
    let s = after(w, cx, |_, _| {});
    let runners: Vec<_> = s.panes[0].tabs.iter().filter(|t| matches!(t.page, Page::Runner(_))).collect();
    assert_eq!((runners.len(), &runners[0].page), (1, &Page::Runner(two)));
}

#[gpui_kit::test]
fn runs_are_kept_in_the_history(cx: &mut TestAppContext) {
    use api_er_core::store::{RunEntry, RunLine};
    let (w, [one, _]) = with_tabs("runs", cx);
    let run = RunEntry {
        id: "run".into(),
        at: chrono::Local::now(),
        folder: one,
        name: "One".into(),
        load: false,
        sent: 2,
        failed: 1,
        average_ms: Some(12.),
        requests: vec![api_er_core::Request {
            name: "Pay".into(),
            url: "http://pay".into(),
            ..Default::default()
        }],
        lines: [true, false].map(|ok| RunLine { item: 0, status: 200, ok, ms: 12. }).to_vec(),
    };
    cx.update(|cx| state(cx).update(cx, |s, cx| s.record_run(run.clone(), cx)));
    let kept: Vec<RunEntry> = cx.update(|cx| state(cx).read(cx).store.load("runs"));
    assert_eq!(kept, [run]);
    after(w, cx, |w, cx| w.click("History", cx));
    let rows = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, w, _| (0..9usize).filter(|i| w.try_find(("past", *i)).is_some()).count())
            .unwrap()
    };
    // The group and the run in it, which opens to its answers.
    assert_eq!(rows(cx), 2);
    after(w, cx, |w, cx| w.click(("past", 1usize), cx));
    assert_eq!(rows(cx), 4);
    let s = after(w, cx, |w, cx| w.click(("past", 3usize), cx));
    assert!(names(&s).ends_with("Pay"));
    after(w, cx, |w, cx| w.click(("past", 0usize), cx));
    assert_eq!(rows(cx), 1);
}

#[gpui_kit::test]
fn a_colour_of_ones_own(cx: &mut TestAppContext) {
    let w = open("accent", cx);
    go(state::Go::Settings, cx);
    after(w, cx, |w, cx| click(w.find("own-accent").bounds().center(), w, cx));
    // Its palette is open: any swatch will do.
    after(w, cx, |w, cx| {
        let at = w.find("own-accent").bounds();
        click(point(at.left() + px(40.), at.bottom() + px(150.)), w, cx)
    });
    let accent = cx.update(|cx| state(cx).read(cx).settings.accent.clone());
    assert!(accent.starts_with('#') && accent.len() == 7, "{accent}");
}

#[gpui_kit::test]
fn pinned_tabs_alone_take_one_row(cx: &mut TestAppContext) {
    let w = open("pins", cx);
    let tab = |pinned| TabState { request: Some(Default::default()), pinned, ..Default::default() };
    let store = cx.update(|cx| state(cx).read(cx).store.clone());
    cx.update_window(w, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    let mut look = |tabs: Vec<TabState>| {
        let panes = vec![PaneState { tabs, ..Default::default() }];
        store.save("session", &Session { panes, ..Default::default() }).unwrap();
        let w = cx.open_window(size(px(1360.), px(860.)), |window, cx| {
            let shell = cx.new(|cx| shell::Shell::new(window, cx));
            Root::new(shell, window, cx)
        });
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            let (tab, plus) = (window.find(("tab", 2usize)).bounds(), window.find_all("new"));
            // The sidebar has one as well, further left.
            let plus =
                plus.iter().map(|e| e.bounds()).max_by(|a, b| a.left().partial_cmp(&b.left()).unwrap());
            let plus = plus.unwrap();
            window.remove_window();
            plus.center().y - tab.center().y
        })
        .unwrap()
    };
    assert!(look(vec![tab(true)]).abs() < px(3.));
    assert!(look(vec![tab(true), tab(false)]) > px(20.));
}

#[gpui_kit::test]
fn the_next_request_opens_on_the_section_picked_last(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("section", cx);
    let last = |s: &Session| s.panes[0].tabs[s.panes[0].active].section.clone();
    let s = after(w, cx, |w, cx| click(w.find_all("Headers")[0].bounds().center(), w, cx));
    assert_eq!(last(&s), "Headers");
    go(
        state::Go::Request(Box::new(api_er_core::Request { url: "http://d".into(), ..Default::default() })),
        cx,
    );
    assert_eq!(last(&after(w, cx, |_, _| {})), "Headers");
}

#[gpui_kit::test]
fn a_name_opens_its_tab(cx: &mut TestAppContext) {
    let w = open("names", cx);
    for (ix, hint) in [(0, "Write {{name}}"), (1, "Available everywhere")] {
        let tabs = |w: &Window| w.find_all_by_label("Bulk edit").len();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            click(window.find_all("open")[ix].bounds().center(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            // One table for each half of the pane, one more in the tab.
            assert_eq!(tabs(window), 3, "{hint}");
        })
        .unwrap();
    }
}

/// The value of the first header row, with the keyboard in it.
fn in_header(w: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(w, |_, window, _| window.activate_window()).unwrap();
    cx.update(|cx| state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.vars_open = false)));
    let mut r = api_er_core::Request { name: "h".into(), url: "http://x".into(), ..Default::default() };
    r.headers = vec![api_er_core::Param::new("X-Shop", "north")];
    go(state::Go::Request(Box::new(r)), cx);
    after(w, cx, |w, cx| click(w.find_all("Headers")[0].bounds().center(), w, cx));
    after(w, cx, |w, cx| click(w.find_all_by_label("Value")[0].bounds().center(), w, cx));
}

fn header(s: &Session) -> String {
    let p = &s.panes[0];
    p.tabs[p.active].request.as_ref().unwrap().headers[0].value.clone()
}

#[gpui_kit::test]
fn past_values_are_offered_and_forgotten(cx: &mut TestAppContext) {
    let w = open("past", cx);
    let sent = |v: &str| api_er_core::Request {
        headers: vec![api_er_core::Param::new("x-shop", v)],
        ..Default::default()
    };
    cx.update(|cx| {
        state(cx)
            .update(cx, |s, cx| s.note_past("", [&sent("south"), &sent("north"), &sent("north east")], cx))
    });
    // The variables in use were kept as well.
    assert_eq!(cx.update(|cx| state(cx).read(cx).past.count()), 6);
    in_header(w, cx);
    let offered = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, w, _| (0..9usize).filter(|i| w.try_find(("offer", *i)).is_some()).count())
            .unwrap()
    };
    assert_eq!(offered(cx), 0, "only when asked");
    after(w, cx, |w, cx| w.press("down", cx));
    assert_eq!(offered(cx), 2);
    after(w, cx, |w, cx| w.press("down", cx));
    let s = after(w, cx, |w, cx| w.press("enter", cx));
    assert_eq!((header(&s).as_str(), offered(cx)), ("north east", 0));
    // Typing narrows it, and with none picked Enter only closes it.
    after(w, cx, |w, cx| {
        w.press("ctrl-a", cx);
        w.input("so", cx)
    });
    assert_eq!(offered(cx), 1);
    let s = after(w, cx, |w, cx| w.press("enter", cx));
    assert_eq!((header(&s).as_str(), offered(cx)), ("so", 0));
    after(w, cx, |w, cx| w.press("down", cx));
    let s = after(w, cx, |w, cx| click(w.find(("offer", 2usize)).bounds().center(), w, cx));
    assert_eq!(header(&s), "south");
    after(w, cx, |w, cx| w.press("down", cx));
    after(w, cx, |w, cx| {
        let b = w.find(("offer", 0usize)).bounds();
        click(point(b.right() - px(14.), b.center().y), w, cx)
    });
    assert_eq!(offered(cx), 1, "one is forgotten");
    cx.update(|cx| state(cx).update(cx, |s, cx| s.forget_past(None, cx)));
    let kept: api_er_core::past::Past = cx.update(|cx| state(cx).read(cx).store.load("past"));
    assert_eq!(kept.count(), 0);
}

#[gpui_kit::test]
fn a_right_click_edits_the_text(cx: &mut TestAppContext) {
    let w = open("edit-menu", cx);
    in_header(w, cx);
    let menu = |cx: &mut TestAppContext| {
        after(w, cx, |w, cx| {
            // On the text: beside it a click drops the selection.
            let b = w.find_all_by_label("Value")[0].bounds();
            let at = point(b.left() + px(16.), b.center().y);
            w.pointer_move(at, None, cx);
            w.pointer_down(at, MouseButton::Right, cx);
            w.pointer_up(at, MouseButton::Right, cx);
        });
        assert!(cx.update_window(w, |_, w, _| w.try_find("popup-menu").is_some()).unwrap());
    };
    after(w, cx, |w, cx| w.press("ctrl-a", cx));
    menu(cx);
    // Cut, by the keyboard. The field gets it back.
    after(w, cx, |w, cx| w.press("down", cx));
    let s = after(w, cx, |w, cx| w.press("enter", cx));
    assert_eq!(header(&s), "");
    let text = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(text.as_deref(), Some("north"));
    let s = after(w, cx, |w, cx| w.input("a", cx));
    assert_eq!(header(&s), "a");
    // Nothing is selected, so the first that can be picked is Paste.
    menu(cx);
    after(w, cx, |w, cx| w.press("down", cx));
    let s = after(w, cx, |w, cx| w.press("enter", cx));
    assert!(["northa", "anorth"].contains(&header(&s).as_str()), "{}", header(&s));
    assert!(cx.update_window(w, |_, w, _| w.try_find("popup-menu").is_none()).unwrap());
}

#[gpui_kit::test]
fn an_environment_is_found_by_a_part_of_its_name(cx: &mut TestAppContext) {
    let w = open("environments", cx);
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            for n in ["Shop north", "Shop south", "Bank"] {
                s.save_environment(Environment::new(n), cx)
            }
        })
    });
    let used = |cx: &mut TestAppContext| {
        cx.update(|cx| state(cx).read(cx).active_env().map(|e| e.name.clone())).unwrap_or_default()
    };
    let rows = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, w, _| (0..9usize).filter(|i| w.try_find(("env-row", *i)).is_some()).count())
            .unwrap()
    };
    after(w, cx, |w, cx| w.click("env", cx));
    // None, four, and the one that edits.
    assert_eq!(rows(cx), 6);
    after(w, cx, |w, cx| w.input("sou", cx));
    assert_eq!(rows(cx), 1);
    after(w, cx, |w, cx| w.press("enter", cx));
    assert_eq!((used(cx).as_str(), rows(cx)), ("Shop south", 0));
    after(w, cx, |w, cx| w.click("env", cx));
    after(w, cx, |w, cx| w.click(("env-row", 1usize), cx));
    assert_eq!((used(cx).as_str(), rows(cx)), ("Bank", 0));
    // The button closes what it opened.
    for open in [6, 0, 6] {
        after(w, cx, |w, cx| w.click("env", cx));
        assert_eq!(rows(cx), open);
    }
    after(w, cx, |w, cx| w.press("escape", cx));
    assert_eq!(rows(cx), 0);
}

#[gpui_kit::test]
fn menus_and_lists_fade_before_they_go(cx: &mut TestAppContext) {
    let w = open("fade", cx);
    cx.update(|cx| state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.animations = true)));
    let there = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, w, cx| {
            w.render_frame(cx);
            w.try_find("env-menu").is_some()
        })
        .unwrap()
    };
    after(w, cx, |w, cx| w.click("env", cx));
    cx.update_window(w, |_, w, cx| w.press("escape", cx)).unwrap();
    cx.run_until_parked();
    assert!(there(cx), "on its way out");
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(!there(cx));
}

#[gpui_kit::test]
fn the_status_bar_counts_and_measures(cx: &mut TestAppContext) {
    let w = open("status", cx);
    let there = |id: &'static str, cx: &mut TestAppContext| {
        after(w, cx, |_, _| {});
        cx.update_window(w, |_, w, _| w.try_find(id).is_some()).unwrap()
    };
    assert!(!there("sent", cx) && !there("usage", cx));
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            s.edit_settings(cx, |s| {
                s.usage = true;
                s.tools.console = true;
            });
            let x = api_er_core::Exchange {
                id: "x".into(),
                request_id: "r".into(),
                name: "x".into(),
                protocol: Default::default(),
                at: chrono::Local::now(),
                sent: Default::default(),
                response: None,
                timing: Default::default(),
                error: None,
                tests: vec![],
                console: vec![],
                steps: vec![],
            };
            s.record(std::rc::Rc::new(x), None, cx);
        })
    });
    assert!(there("sent", cx) && there("usage", cx));
}

#[gpui_kit::test]
fn the_greys_take_another_base(cx: &mut TestAppContext) {
    let w = open("base", cx);
    go(state::Go::Settings, cx);
    let before = cx.update(|cx| crate::theme::skin(cx));
    after(w, cx, |w, cx| w.click(("base", 6usize), cx));
    let (base, now) = cx.update(|cx| (state(cx).read(cx).settings.base.clone(), crate::theme::skin(cx)));
    assert_eq!(base, "Cocoa");
    assert!(now.surface != before.surface && now.accent == before.accent);
}

#[gpui_kit::test]
fn requests_run_in_the_order_they_are_dragged_to(cx: &mut TestAppContext) {
    let w = open("order", cx);
    let mut c = api_er_core::Collection::new("Shop");
    for n in ["a", "b", "c"] {
        let r = api_er_core::Request { id: n.into(), name: n.into(), ..Default::default() };
        c.root.items.push(api_er_core::Item::Request(Box::new(r)));
    }
    let id = c.root.id.clone();
    cx.update(|cx| state(cx).update(cx, |s, cx| s.add_collection(c, cx)));
    go(state::Go::Runner(Some(id)), cx);
    let order = |s: &Session| s.panes[0].tabs[0].order.join("");
    let at = |w: &Window, i: usize| w.find(("item", i)).bounds().center();
    assert_eq!(order(&after(w, cx, |_, _| {})), "");
    // To the very top, and then to the very end.
    let s = after(w, cx, |w, cx| w.drag(at(w, 2), at(w, 0) - point(px(0.), px(8.)), cx));
    assert_eq!(order(&s), "cab");
    let s = after(w, cx, |w, cx| w.drag(at(w, 0), at(w, 2) + point(px(0.), px(8.)), cx));
    assert_eq!(order(&s), "abc");
    let s = after(w, cx, |w, cx| w.drag(at(w, 0), at(w, 1) + point(px(0.), px(8.)), cx));
    assert_eq!(order(&s), "bac");
    // Beside the list nothing happens.
    let s = after(w, cx, |w, cx| w.drag(at(w, 0), at(w, 1) + point(px(500.), px(8.)), cx));
    assert_eq!(order(&s), "bac");
}

#[gpui_kit::test]
fn the_wheel_goes_as_far_as_the_setting_says(cx: &mut TestAppContext) {
    let w = open("wheel", cx);
    let mut c = api_er_core::Collection::new("Shop");
    for n in 0..200 {
        let r = api_er_core::Request { name: format!("r{n}"), ..Default::default() };
        c.root.items.push(api_er_core::Item::Request(Box::new(r)));
    }
    let id = c.root.id.clone();
    cx.update(|cx| state(cx).update(cx, |s, cx| s.add_collection(c, cx)));
    go(state::Go::Runner(Some(id)), cx);
    let mut turn = |speed: f32| {
        cx.update(|cx| state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.wheel = speed)));
        let top = |w: &Window| {
            let (i, at) = (0..200usize).find_map(|i| Some((i, w.try_find(("item", i))?.bounds()))).unwrap();
            f32::from(at.top() - at.size.height * i as f32)
        };
        let (mut before, mut now) = (0., 0.);
        after(w, cx, |w, cx| {
            before = top(w);
            let position = w.find("list").bounds().center();
            w.pointer_move(position, None, cx);
            let delta = gpui_kit::ScrollDelta::Lines(point(0., -3.));
            let e = gpui_kit::ScrollEvent { position, delta, ..Default::default() };
            w.dispatch_event(gpui_kit::InputEvent::to_platform_input(e), cx);
        });
        after(w, cx, |w, _| now = top(w));
        before - now
    };
    let (once, twice) = (turn(1.), turn(2.));
    assert!(once > 40. && (twice - once * 2.).abs() < 1., "{once} {twice}");
}

#[gpui_kit::test]
fn a_double_click_beside_the_tabs_opens_a_request(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("room", cx);
    let twice = |w: &mut Window, cx: &mut App| {
        let b = w.find("room").bounds();
        assert!(b.size.width > px(50.) && b.size.height > px(20.), "{b:?}");
        w.double_click("room", cx)
    };
    let s = after(w, cx, |w, cx| w.click("room", cx));
    assert_eq!(s.panes[0].tabs.len(), 3);
    let s = after(w, cx, twice);
    assert_eq!((s.panes[0].tabs.len(), s.panes[0].active), (4, 3));
}

#[gpui_kit::test]
fn text_under_the_pointer_is_zoomed_and_else_the_window(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("zoom", cx);
    let sizes = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let s = &state(cx).read(cx).settings;
            (s.code_size, (s.scale * 100.).round())
        })
    };
    after(w, cx, |w, cx| w.press("ctrl-=", cx));
    assert_eq!(sizes(cx), (13., 105.));
    after(w, cx, |w, cx| w.press("ctrl-0", cx));
    cx.update(|cx| crate::settings_view::set_mode(api_er_core::store::Mode::Power, cx));
    after(w, cx, |w, cx| click(w.find_all("Scripts")[0].bounds().center(), w, cx));
    let text = |w: &Window| w.find_all("Scripts")[0].bounds().center() + point(px(0.), px(110.));
    let over = |w: &mut Window, cx: &mut App| {
        let at = text(w);
        w.pointer_move(at, None, cx)
    };
    after(w, cx, over);
    after(w, cx, |w, cx| w.press("ctrl-=", cx));
    after(w, cx, |w, cx| w.press("ctrl-=", cx));
    assert_eq!(sizes(cx), (15., 100.));
    after(w, cx, |w, cx| w.press("ctrl--", cx));
    assert_eq!(sizes(cx), (14., 100.));
    let wheel = |y: f32, control: bool, w: &mut Window, cx: &mut App| {
        let e = gpui_kit::ScrollEvent {
            position: text(w),
            delta: gpui_kit::ScrollDelta::Lines(point(0., y)),
            modifiers: gpui_kit::Modifiers { control, ..Default::default() },
            ..Default::default()
        };
        w.dispatch_event(gpui_kit::InputEvent::to_platform_input(e), cx);
    };
    after(w, cx, |w, cx| wheel(3., true, w, cx));
    after(w, cx, |w, cx| wheel(3., false, w, cx));
    assert_eq!(sizes(cx), (15., 100.));
    after(w, cx, |w, cx| w.press("ctrl-0", cx));
    assert_eq!(sizes(cx), (13., 100.));
    // Over the tabs it is the window again.
    after(w, cx, |w, cx| w.pointer_move(w.find("room").bounds().center(), None, cx));
    after(w, cx, |w, cx| w.press("ctrl--", cx));
    assert_eq!(sizes(cx), (13., 95.));
}

#[gpui_kit::test]
fn the_warm_up_is_switched_on_where_one_sends_many(cx: &mut TestAppContext) {
    let (w, _) = with_tabs("warm-many", cx);
    let on = |cx: &mut TestAppContext| cx.update(|cx| state(cx).read(cx).settings.warm_up);
    after(w, cx, |w, cx| w.click("many", cx));
    after(w, cx, |w, cx| w.press("up", cx));
    after(w, cx, |w, cx| w.press("enter", cx));
    assert!(on(cx), "the last one in the menu");
}

#[gpui_kit::test]
fn cookies_have_a_tab(cx: &mut TestAppContext) {
    use api_er_core::cookies::Cookie;
    let w = open("cookies", cx);
    cx.update_window(w, |_, _, cx| {
        state(cx).update(cx, |s, cx| {
            let cookie = |name: &str, domain: &str| Cookie {
                name: name.into(),
                value: "abc".into(),
                domain: domain.into(),
                ..Default::default()
            };
            for (n, d) in [("cup", "coffee.example"), ("lid", "coffee.example"), ("cup", "tea.example")] {
                s.put_cookie(None, cookie(n, d), cx);
            }
            s.go(crate::state::Go::Cookies, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    // Two sites and three cookies are five rows.
    let rows = |cx: &mut TestAppContext| {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            (0..9usize).filter(|i| window.try_find(*i).is_some()).count()
        })
        .unwrap()
    };
    assert_eq!(rows(cx), 3);
    cx.update(|cx| state(cx).update(cx, |s, cx| s.clear_cookies(Some("coffee.example"), cx)));
    cx.run_until_parked();
    assert_eq!(rows(cx), 1);
    // The dialog for a new one says what is missing, and then adds it.
    cx.update_window(w, |_, window, cx| crate::cookies_view::open(None, window, cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(w, |_, window, cx| {
        window.activate_window();
        window.render_frame(cx);
        let mut fill = |hint: &str, text: &str| {
            let at = window.find_all_by_label(hint).last().unwrap().bounds().center();
            click(at, window, cx);
            window.input(text, cx);
            window.render_frame(cx);
        };
        fill("api.example.com", "https://milk.example/oat");
        fill("session", "carton");
        let save = window.find_all_by_label("Save").last().unwrap().bounds().center();
        click(save, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let sites: Vec<_> =
        cx.update(|cx| state(cx).read(cx).jar.list().into_iter().map(|c| c.domain).collect::<Vec<_>>());
    assert_eq!(sites, ["milk.example", "tea.example"]);
    // Saved a moment later, and there after a new start.
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let saved: Vec<Cookie> = cx.update(|cx| state(cx).read(cx).store.load("cookies"));
    assert_eq!(saved.len(), 2);
}

#[gpui_kit::test]
fn a_new_version_is_told_once(cx: &mut TestAppContext) {
    let w = open("update", cx);
    let there = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("update").is_some()
        })
        .unwrap()
    };
    let tell = |cx: &mut TestAppContext, v: &str| {
        cx.update(|cx| {
            state(cx).update(cx, |s, cx| {
                s.updates.latest = v.into();
                cx.notify();
            })
        });
    };
    assert!(!there(cx));
    tell(cx, api_er_core::update::HERE);
    assert!(!there(cx));
    tell(cx, "999.0.0");
    assert!(there(cx));
    cx.update_window(w, |_, window, cx| window.click("skip-update", cx)).unwrap();
    assert!(!there(cx));
    tell(cx, "999.0.1");
    assert!(there(cx));
    cx.update(|cx| crate::settings_view::edit(cx, |s| s.updates = false));
    assert!(!there(cx));
}

#[gpui_kit::test]
fn signing_in_has_a_form(cx: &mut TestAppContext) {
    use crate::auth::AuthEditor;
    use api_er_core::{Auth, Grant, OAuth2};
    open("oauth", cx);
    let o = OAuth2 {
        grant: Grant::Client,
        token_url: "{{host}}/token".into(),
        client_id: "barista".into(),
        client_secret: "{{secret}}".into(),
        scope: "orders".into(),
        ..Default::default()
    };
    let auth = Auth::OAuth2(Box::new(o));
    let mut form = None;
    let w = cx.open_window(size(px(900.), px(700.)), |window, cx| {
        let f = cx.new(|cx| AuthEditor::new(&auth, true, "none", window, cx));
        form = Some(f.clone());
        Root::new(f, window, cx)
    });
    let form = form.unwrap();
    let look = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            ["Get new token", "Sign in", "Username"].map(|l| window.try_find_by_label(l).is_some())
        })
        .unwrap()
    };
    // What was there comes back unchanged.
    cx.update(|cx| assert_eq!(form.read(cx).value(cx), auth));
    assert_eq!(look(cx)[..2], [true, false]);
    cx.update_window(w.into(), |_, window, cx| window.click(("grant", 0usize), cx)).unwrap();
    assert_eq!(look(cx)[..2], [false, true]);
    cx.update(|cx| {
        let Auth::OAuth2(o) = form.read(cx).value(cx) else { panic!("still OAuth 2") };
        assert_eq!((o.grant, o.client_id.as_str()), (Grant::Browser, "barista"));
    });
}

#[gpui_kit::test]
fn certificates_are_set_by_host(cx: &mut TestAppContext) {
    let w = open("certs", cx);
    cx.update(|cx| state(cx).update(cx, |s, cx| s.go(crate::state::Go::Settings, cx)));
    cx.run_until_parked();
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut Window, &mut App)| {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    act(cx, &|w, cx| w.click(("group", 4usize), cx));
    act(cx, &|w, cx| w.click("add-cert", cx));
    act(cx, &|w, cx| {
        let at = w.find_all_by_label("api.example.com or *.example.com")[0].bounds().center();
        click(at, w, cx);
        w.input("till.example", cx);
    });
    act(cx, &|w, _| assert!(w.try_find(("cert", 0usize)).is_some()));
    cx.update(|cx| {
        let s = state(cx).read(cx);
        assert_eq!(s.settings.certs[0].host, "till.example");
        assert_eq!(s.http().certs.len(), 1);
    });
    act(cx, &|w, cx| w.click(("cert-off", 0usize), cx));
    cx.update(|cx| assert!(state(cx).read(cx).settings.certs.is_empty()));
}

#[gpui_kit::test]
fn logs_have_a_panel(cx: &mut TestAppContext) {
    use api_er_core::logs::{Chip, Look, Term, Use};
    use api_er_core::{Collection, Item, LogKind, LogSource, Request};
    let w = open("log-panel", cx);
    // The logs are followed on a thread of their own, which reports when it likes.
    cx.executor().allow_parking();
    let log = |name: &str| LogSource {
        id: name.into(),
        name: name.into(),
        kind: LogKind::Local { path: format!("no such {name}"), pattern: String::new() },
    };
    let mut order = Request { name: "Order".into(), url: "http://a".into(), ..Default::default() };
    order.logs = vec![log("bar")];
    let id = order.id.clone();
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            let mut c = Collection::new("Shop");
            c.root.items = vec![
                Item::Request(Box::new(order)),
                Item::Request(Box::new(Request { name: "Quiet".into(), ..Default::default() })),
            ];
            s.add_collection(c, cx);
            s.edit_settings(cx, |s| s.tools.logs = true);
            s.save_logs(vec![log("till")], cx);
            let chips = Term::typed("health", Use::Hide).iter().map(Chip::from).collect();
            s.save_log_look(&id, Look { chips, ..Default::default() }, cx);
        })
    });
    cx.run_until_parked();
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut Window, &mut App)| {
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let session = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        cx.update(|cx| state(cx).read(cx).store.load::<Session>("session"))
    };
    let front = |cx: &mut TestAppContext| {
        let s = session(cx);
        s.panes[0].tabs[s.panes[0].active].clone()
    };
    // The rail opens the panel and the Logs tab.
    act(cx, &|w, cx| w.click("Logs", cx));
    assert_eq!(front(cx).page, Page::Logs);
    // Logs, a group and the one request that has some, and how to save.
    act(cx, &|w, _| assert!((0..3usize).all(|i| w.try_find(("log-row", i)).is_some())));
    act(cx, &|w, _| assert!(w.try_find(("log-row", 3usize)).is_none()));
    act(cx, &|w, cx| w.click(("log-row", 2usize), cx));
    let tab = front(cx);
    assert_eq!((tab.request.unwrap().id, tab.section.as_str()), (id.clone(), "Logs"));
    // Saved from there with its filter, it is a tab and a row of its own.
    act(cx, &|w, cx| w.click("save-logs", cx));
    act(cx, &|w, cx| {
        w.activate_window();
        w.render_frame(cx);
        w.input("Bar without health", cx);
        w.render_frame(cx);
        w.press("enter", cx);
    });
    let set = cx.update(|cx| {
        let s = state(cx).read(cx);
        assert_eq!((s.log_sets.len(), s.log_sets[0].name.as_str()), (1, "Bar without health"));
        assert_eq!(s.log_look(&s.log_sets[0].id), s.log_look(&id));
        s.log_sets[0].id.clone()
    });
    assert_eq!(front(cx).page, Page::LogSet(set.clone()));
    act(cx, &|w, cx| w.click(("log-row", 0usize), cx));
    assert_eq!(front(cx).page, Page::Logs);
    act(cx, &|w, cx| w.click(("log-row", 2usize), cx));
    assert_eq!(front(cx).page, Page::LogSet(set.clone()));
    // A copy of its tab is saved too, filter and all.
    let menu = |cx: &mut TestAppContext, at: Point<Pixels>, item: usize| {
        act(cx, &|w, cx| {
            w.pointer_move(at, None, cx);
            w.pointer_down(at, MouseButton::Right, cx);
            w.pointer_up(at, MouseButton::Right, cx);
        });
        (0..item).for_each(|_| act(cx, &|w, cx| w.press("down", cx)));
        act(cx, &|w, cx| w.press("enter", cx));
    };
    let middle = |cx: &mut TestAppContext, find: &dyn Fn(&Window) -> Point<Pixels>| {
        cx.update_window(w, |_, w, cx| {
            w.render_frame(cx);
            find(w)
        })
        .unwrap()
    };
    let tab = middle(cx, &|w| {
        let last = (0..50usize).rev().find_map(|i| w.try_find(("tab", i)));
        last.unwrap().bounds().center()
    });
    menu(cx, tab, 2);
    let copy = cx.update(|cx| {
        let s = state(cx).read(cx);
        let copy = s.log_sets.iter().find(|s| s.name == "Bar without health copy").unwrap();
        assert_eq!(s.log_look(&copy.id), s.log_look(&set));
        copy.id.clone()
    });
    assert_eq!(front(cx).page, Page::LogSet(copy.clone()));
    // A right click on a chip has its menu: the fourth switches it off.
    let chip = middle(cx, &|w| w.find(("chip", 0usize)).bounds().center());
    menu(cx, chip, 4);
    cx.update(|cx| {
        let s = state(cx).read(cx);
        assert!(!s.log_look(&copy).chips[0].on && s.log_look(&set).chips[0].on);
    });
    // They travel, and coming back to where they are adds nothing.
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            let all = s.kept_logs();
            assert_eq!(
                all.iter().map(|l| &*l.set.name).collect::<Vec<_>>(),
                ["Bar without health", "Bar without health copy", "Logs"]
            );
            let zip = api_er_core::postman::export_zip(&[], &[], &[], &all, false).unwrap();
            for left in [3, 3] {
                s.absorb(api_er_core::postman::import("x.zip", &zip).unwrap(), cx);
                assert_eq!(s.log_sets.len(), left);
            }
            assert!(s.kept_logs()[2].set.name == "Logs" && s.kept_logs()[2].set.logs == s.logs);
        })
    });
    // Deleted, its tab goes too.
    cx.update(|cx| state(cx).update(cx, |s, cx| s.remove_log_set(&set, cx)));
    cx.run_until_parked();
    assert!(session(cx).panes[0].tabs.iter().all(|t| t.page != Page::LogSet(set.clone())));
}

#[gpui_kit::test]
fn about_tells_the_version(cx: &mut TestAppContext) {
    let w = open("about", cx);
    let see = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            let new = window.try_find_by_label("Get 999.0.0").is_some();
            (window.try_find("version").is_some(), new)
        })
        .unwrap()
    };
    cx.update(|cx| state(cx).update(cx, |s, cx| s.go(crate::state::Go::About, cx)));
    assert_eq!(see(cx), (true, false));
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            // Closing the notice does not hide it here.
            s.updates.latest = "999.0.0".into();
            s.updates.closed = "999.0.0".into();
            cx.notify();
        })
    });
    assert_eq!(see(cx), (true, true));
}

#[gpui_kit::test]
fn a_request_is_shared_as_a_file(cx: &mut TestAppContext) {
    use crate::transfer;
    use api_er_core::{Collection, Folder, Item, Request};
    let w = open("share", cx);
    let mut pay = Request { name: "Pay: now".into(), url: "http://a".into(), ..Default::default() };
    pay.headers = vec![api_er_core::Param::new("Authorization", "Bearer abc")];
    let id = pay.id.clone();
    let mut till = Folder::new("Till");
    till.items = vec![Item::Request(Box::new(pay))];
    let folder = till.id.clone();
    let mut shop = Collection::new("Shop");
    shop.root.items = vec![Item::Folder(till)];
    let root = shop.root.id.clone();
    cx.update(|cx| {
        state(cx).update(cx, |s, cx| {
            s.expanded.extend([root.clone(), folder.clone()]);
            s.add_collection(shop, cx);
            assert_eq!(s.folder_at(&id).as_ref(), Some(&folder));
            assert_eq!(s.folder_at(&folder).as_ref(), Some(&folder));
            assert_eq!(s.folder_at(&root).as_ref(), Some(&root));
        });
        let name = |id: &str| transfer::parcel(id, cx).unwrap().0;
        assert_eq!(name(&folder), "Till.postman_collection.json");
        assert_eq!(name(&root), "Shop.postman_collection.json");
    });
    cx.run_until_parked();
    // Pulled out of the window, the row becomes a file.
    let file = std::env::temp_dir().join("api-er-shared").join("Pay- now.request.json");
    let _ = std::fs::remove_file(&file);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        let from = window.find(("row", 2usize)).bounds().center();
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(from + point(px(20.), px(0.)), Some(MouseButton::Left), cx);
        window.render_frame(cx);
        window.pointer_move(point(px(-30.), px(300.)), Some(MouseButton::Left), cx);
    })
    .unwrap();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("abc"));
    // It comes back into the folder it is dropped on, else as a tab to be saved.
    for (at, inside) in [(Some(folder.clone()), 2), (None, 2)] {
        let file = file.clone();
        cx.update_window(w, |_, window, cx| transfer::import_into(vec![file], at, window, cx)).unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(state(cx).read(cx).collections[0].requests(None).len(), inside));
    }
    let s = after(w, cx, |_, _| ());
    let open = |t: &&api_er_core::store::TabState| t.request.as_ref().is_some_and(|r| r.name == "Pay: now");
    assert_eq!(s.panes[0].tabs.iter().filter(open).count(), 2);
}
