//! Left panel: collections, environments, history and what can be run.

#[path = "log_list.rs"]
mod log_list;

use crate::state::{Go, settings, state};
use crate::ui::*;
use api_er_core::store::{HistoryEntry, RunEntry, RunLine};
use api_er_core::{Collection, Environment, Folder, Id, Item, Request, new_id};
use gpui_kit::component::menu::PopupMenu;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Collections,
    Environments,
    History,
    Runner,
    Logs,
}

pub struct Sidebar {
    pub side: Side,
    filter: Entity<InputState>,
    /// The request open in the focused tab.
    pub current: Option<Id>,
    /// What was open when last drawn, to notice a folder being opened.
    open: Option<std::collections::HashSet<Id>>,
    /// The rows that brought, and when.
    fresh: Option<(std::ops::Range<usize>, std::time::Instant)>,
    /// Groups of the history that someone opened or closed.
    turned: std::collections::HashSet<String>,
    _subs: [Subscription; 2],
}

/// A row being dragged. Dropped on the tree it moves, on a pane it opens.
#[derive(Clone)]
pub struct DragItem {
    pub id: Id,
    pub name: SharedString,
}

impl Render for DragItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        div()
            .px_3()
            .py_1()
            .rounded(px(8.))
            .bg(k.accent)
            .text_color(k.on_accent)
            .text_sm()
            .child(self.name.clone())
    }
}

#[derive(Clone)]
enum Kind {
    Collection { count: usize },
    Folder,
    Request { method: SharedString, examples: usize },
    Example { status: u16, request: Id },
}

#[derive(Clone)]
struct Row {
    id: Id,
    name: SharedString,
    depth: usize,
    open: bool,
    kind: Kind,
}

fn walk(
    f: &Folder,
    depth: usize,
    open: &std::collections::HashSet<Id>,
    find: &str,
    examples: bool,
    out: &mut Vec<Row>,
) {
    for i in &f.items {
        match i {
            Item::Folder(f) => {
                let at = out.len();
                let expanded = !find.is_empty() || open.contains(&f.id);
                out.push(Row {
                    id: f.id.clone(),
                    name: f.name.clone().into(),
                    depth,
                    open: expanded,
                    kind: Kind::Folder,
                });
                if expanded {
                    walk(f, depth + 1, open, find, examples, out);
                }
                // While searching, drop folders that lead nowhere.
                if !find.is_empty() && out.len() == at + 1 && !f.name.to_lowercase().contains(find) {
                    out.pop();
                }
            }
            Item::Request(r) => {
                let hit = |s: &str| s.to_lowercase().contains(find);
                if !find.is_empty() && !hit(&r.name) && !hit(&r.url) {
                    continue;
                }
                let n = if examples { r.examples.len() } else { 0 };
                let expanded = n > 0 && open.contains(&r.id);
                out.push(Row {
                    id: r.id.clone(),
                    name: r.name.clone().into(),
                    depth,
                    open: expanded,
                    kind: Kind::Request { method: r.badge().to_owned().into(), examples: n },
                });
                if expanded {
                    out.extend(r.examples.iter().map(|e| Row {
                        id: e.id.clone(),
                        name: e.name.clone().into(),
                        depth: depth + 1,
                        open: false,
                        kind: Kind::Example { status: e.status, request: r.id.clone() },
                    }));
                }
            }
        }
    }
}

/// A collection or folder that can be run.
struct Run {
    id: Id,
    name: SharedString,
    depth: usize,
    count: usize,
}

/// List `f` and the folders below it that hold requests. Returns how many requests it holds.
fn runs(f: &Folder, depth: usize, out: &mut Vec<Run>) -> usize {
    let at = out.len();
    out.push(Run { id: f.id.clone(), name: f.name.clone().into(), depth, count: 0 });
    let count = f
        .items
        .iter()
        .map(|i| match i {
            Item::Folder(f) => runs(f, depth + 1, out),
            Item::Request(_) => 1,
        })
        .sum();
    if count == 0 {
        out.truncate(at);
    } else {
        out[at].count = count;
    }
    count
}

fn go(g: Go, cx: &mut App) {
    state(cx).update(cx, |s, cx| s.go(g, cx));
}

/// Create a request in `parent` and open it.
fn new_request(parent: &str, telnet: bool, cx: &mut App) {
    let mut r = if telnet { Request::telnet() } else { Request::default() };
    if r.name.is_empty() {
        r.name = "New request".into();
    }
    state(cx).update(cx, |s, cx| {
        s.add_item(parent, Item::Request(Box::new(r.clone())), cx);
        s.go(Go::Request(Box::new(r)), cx);
    });
}

/// What a menu item does with the row's id.
type Act = Rc<dyn Fn(&str, &mut Window, &mut App)>;

fn row_menu(m: PopupMenu, row: &Row, cx: &App) -> PopupMenu {
    let id = row.id.clone();
    let tools = settings(cx).tools;
    let item = |label: &'static str, i: IconName, f: Act| {
        let id = id.clone();
        PopupMenuItem::new(label).icon(icon(i)).on_click(move |_, w, cx| f(&id, w, cx))
    };
    let name = row.name.to_string();
    let rename = {
        let name = name.clone();
        item(
            "Rename",
            IconName::Pencil,
            Rc::new(move |id, w, cx| {
                let id = id.to_owned();
                ask("Rename", &name, "Rename", w, cx, move |v, _, cx| {
                    state(cx).update(cx, |s, cx| s.rename(&id, v, cx))
                })
            }),
        )
    };
    let duplicate = item(
        "Duplicate",
        IconName::Copy,
        Rc::new(|id, _, cx| state(cx).update(cx, |s, cx| s.duplicate(id, cx))),
    );
    let delete = item(
        "Delete",
        IconName::Trash,
        Rc::new(move |id, w, cx| {
            let id = id.to_owned();
            confirm(
                format!("Delete {name}?"),
                "Everything inside goes with it.",
                "Delete",
                w,
                cx,
                move |_, cx| state(cx).update(cx, |s, cx| s.remove(&id, cx)),
            )
        }),
    );
    let export = item(
        "Export",
        IconName::Upload,
        Rc::new(|id, w, cx| {
            if let Some(p) = crate::transfer::parcel(id, cx) {
                crate::transfer::export_one(p, w, cx);
            }
        }),
    );
    match &row.kind {
        Kind::Collection { .. } | Kind::Folder => {
            let root = matches!(row.kind, Kind::Collection { .. });
            let m =
                m.item(item("Add request", IconName::Plus, Rc::new(|id, _, cx| new_request(id, false, cx))));
            let m = if tools.telnet {
                m.item(item(
                    "Add telnet request",
                    IconName::Plug,
                    Rc::new(|id, _, cx| new_request(id, true, cx)),
                ))
            } else {
                m
            };
            let m = m.item(item(
                "Add folder",
                IconName::FolderPlus,
                Rc::new(|id, w, cx| {
                    let id = id.to_owned();
                    ask("New folder", "", "Create", w, cx, move |v, _, cx| {
                        state(cx).update(cx, |s, cx| s.add_item(&id, Item::Folder(Folder::new(v)), cx))
                    })
                }),
            ));
            let m = if tools.runner {
                m.item(item(
                    "Run all",
                    IconName::Play,
                    Rc::new(|id, _, cx| go(Go::Runner(Some(id.into())), cx)),
                ))
            } else {
                m
            };
            let m = m
                .separator()
                .item(item(
                    "Settings",
                    IconName::Settings2,
                    Rc::new(|id, _, cx| go(Go::Folder(id.into()), cx)),
                ))
                .item(rename);
            let m = if root { m } else { m.item(duplicate) };
            m.item(item(
                "Import here",
                IconName::Download,
                Rc::new(|id, w, cx| crate::transfer::import_here(id.into(), w, cx)),
            ))
            .item(export)
            .separator()
            .item(delete)
        }
        Kind::Request { .. } => m.item(rename).item(duplicate).item(export).separator().item(delete),
        Kind::Example { request, .. } => {
            let request = request.clone();
            m.item(item(
                "Delete",
                IconName::Trash,
                Rc::new(move |id, _, cx| {
                    state(cx).update(cx, |s, cx| {
                        s.edit_collection(&request, cx, |c| {
                            if let Some(r) = c.find_mut(&request) {
                                r.examples.retain(|e| e.id != id);
                            }
                        });
                        s.go(Go::Refresh, cx);
                    })
                }),
            ))
        }
    }
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = input("", "Find", window, cx);
        let _subs = [
            cx.observe(&state(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            side: Side::Collections,
            filter,
            current: None,
            open: None,
            fresh: None,
            turned: Default::default(),
            _subs,
        }
    }

    fn find(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }

    fn tree(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let st = state(cx);
        let s = st.read(cx);
        if s.collections.is_empty() {
            return empty(IconName::Library, "No collections yet", cx)
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            Button::new("import")
                                .primary()
                                .small()
                                .label("Import")
                                .on_click(|_, _, cx| go(Go::Import, cx)),
                        )
                        .child(
                            Button::new("new")
                                .small()
                                .label("New collection")
                                .on_click(|_, w, cx| new_collection(w, cx)),
                        ),
                )
                .into_any_element();
        }
        let find = self.find(cx);
        let examples = s.settings.tools.examples;
        let mut rows = vec![];
        for c in &s.collections {
            let at = rows.len();
            let open = !find.is_empty() || s.expanded.contains(&c.root.id);
            rows.push(Row {
                id: c.root.id.clone(),
                name: c.root.name.clone().into(),
                depth: 0,
                open,
                kind: Kind::Collection { count: c.requests(None).len() },
            });
            if open {
                walk(&c.root, 1, &s.expanded, &find, examples, &mut rows);
            }
            if !find.is_empty() && rows.len() == at + 1 {
                rows.pop();
            }
        }
        if rows.is_empty() {
            return empty(IconName::Search, "Nothing found", cx).into_any_element();
        }
        // What a folder that was just opened holds slides in, once.
        let expanded = &state(cx).read(cx).expanded;
        if self.open.as_ref() != Some(expanded) {
            let old = self.open.replace(expanded.clone());
            let new = old.and_then(|old| rows.iter().position(|r| r.open && !old.contains(&r.id)));
            self.fresh = new.map(|at| {
                let inside = rows[at + 1..].iter().take_while(|r| r.depth > rows[at].depth).count();
                (at + 1..at + 1 + inside, std::time::Instant::now())
            });
        }
        let rows = Rc::new(rows);
        uniform_list(
            "tree",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| rows.get(i).map(|r| this.row(i, r, cx))).collect()
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let current = self.current.as_ref() == Some(&row.id);
        let folds = match row.kind {
            Kind::Collection { .. } | Kind::Folder => true,
            Kind::Request { examples, .. } => examples > 0,
            Kind::Example { .. } => false,
        };
        let toggle = {
            let id = row.id.clone();
            move |cx: &mut App| {
                state(cx).update(cx, |s, cx| {
                    if !s.expanded.remove(&id) {
                        s.expanded.insert(id.clone());
                    }
                    cx.notify();
                })
            }
        };
        let arrow = div().id(("arrow", ix)).flex_none().w(rems(1.)).when(folds, |d| {
            let t = toggle.clone();
            d.child(
                icon(if row.open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .xsmall()
                    .text_color(k.muted),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                t(cx)
            })
        });
        let lead = match &row.kind {
            Kind::Collection { .. } => {
                icon(IconName::Library).small().text_color(k.accent).into_any_element()
            }
            Kind::Folder => icon(if row.open { IconName::FolderOpen } else { IconName::Folder })
                .small()
                .text_color(k.muted)
                .into_any_element(),
            Kind::Request { method, .. } => badge(method, cx).into_any_element(),
            Kind::Example { status, .. } => div()
                .flex_none()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(k.status(*status))
                .child(status.to_string())
                .into_any_element(),
        };
        let (kind, id) = (row.kind.clone(), row.id.clone());
        let (menu_row, more_row, target) = (row.clone(), row.clone(), row.id.clone());
        let drag = DragItem { id: row.id.clone(), name: row.name.clone() };
        let group = SharedString::from(format!("row-{ix}"));
        let body = h_flex()
            .id(("row", ix))
            .test_support()
            .group(group.clone())
            .w_full()
            .h(rems(1.95))
            .gap_1p5()
            .pr_1()
            .pl(rems(0.25 + row.depth as f32 * 0.85))
            .rounded(px(7.))
            .text_sm()
            .cursor_pointer()
            .map(|d| if current { d.bg(k.accent.opacity(0.16)) } else { d.hover(|d| d.bg(k.raised)) })
            .child(arrow)
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(matches!(row.kind, Kind::Collection { .. }), |d| {
                        d.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(row.name.clone()),
            )
            .when_some(
                match row.kind {
                    Kind::Collection { count } => Some(count),
                    _ => None,
                },
                |d, n| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(k.muted)
                            .group_hover(group.clone(), |d| d.invisible())
                            .child(n.to_string()),
                    )
                },
            )
            .child(
                div().invisible().group_hover(group, |d| d.visible()).child(
                    Button::new(("more", ix))
                        .ghost()
                        .xsmall()
                        .icon(icon(IconName::Ellipsis))
                        .dropdown_menu(move |m, _, cx| row_menu(m, &more_row, cx)),
                ),
            )
            .on_click(move |_, _, cx| match &kind {
                Kind::Collection { .. } | Kind::Folder => toggle(cx),
                Kind::Request { .. } => {
                    let r = state(cx).read(cx).saved(&id).cloned();
                    if let Some(r) = r {
                        go(Go::Request(Box::new(r)), cx);
                    }
                }
                Kind::Example { request, .. } => go(Go::Example(request.clone(), id.clone()), cx),
            });
        let body = if matches!(row.kind, Kind::Example { .. }) {
            body
        } else {
            let folder = target.clone();
            body.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                // Out of the window it becomes a file, for a folder, a mail or a chat.
                .external_drag_payload(|d: &DragItem, _, cx| {
                    crate::transfer::carry(crate::transfer::parcel(&d.id, cx))
                })
                .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(k.accent.opacity(0.3)))
                .on_drop(move |f: &ExternalPaths, w, cx| {
                    let folder = state(cx).read(cx).folder_at(&folder);
                    crate::transfer::import_into(f.paths().to_vec(), folder, w, cx)
                })
                .drag_over::<DragItem>(move |d, _, _, _| d.bg(k.accent.opacity(0.3)))
                .on_drop(move |d: &DragItem, _, cx| {
                    let id = d.id.clone();
                    state(cx).update(cx, |s, cx| s.move_item(&id, &target, cx))
                })
        };
        let body = body.context_menu(move |m, _, cx| row_menu(m, &menu_row, cx));
        match &self.fresh {
            Some((new, at)) if new.contains(&ix) && at.elapsed() < Duration::from_millis(320) => {
                let i = ix - new.start;
                animate(("opened", ix), 260, div().relative().w_full().child(body), cx, move |d, t| {
                    let t = stagger(t, i);
                    d.opacity(t).left(px(-10. * (1. - t)))
                })
            }
            _ => body.into_any_element(),
        }
    }

    fn environments(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let st = state(cx);
        let s = st.read(cx);
        let find = self.find(cx);
        let active = s.settings.active_env.clone();
        let line = |id: usize, i: IconName, color: Hsla, name: String| {
            h_flex()
                .id(("env", id))
                .w_full()
                .h(rems(2.1))
                .gap_2()
                .px_2()
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(k.raised))
                .child(icon(i).small().text_color(color))
                .child(div().flex_1().min_w_0().truncate().child(name))
        };
        v_flex()
            .id("envs")
            .size_full()
            .overflow_y_scroll()
            .child(
                line(0, IconName::Globe, k.muted, "Globals".into())
                    .child(div().text_xs().text_color(k.muted).child(s.globals.len().to_string()))
                    .on_click(|_, _, cx| go(Go::Globals, cx)),
            )
            .children(
                s.environments.iter().filter(|e| e.name.to_lowercase().contains(&find)).enumerate().map(
                    |(i, e)| {
                        let on = active.as_ref() == Some(&e.id);
                        let (open, pick, menu) = (e.id.clone(), e.id.clone(), e.clone());
                        line(i + 1, IconName::Layers, if on { k.accent } else { k.muted }, e.name.clone())
                            .child(
                                Button::new(("use", i))
                                    .ghost()
                                    .xsmall()
                                    .icon(
                                        icon(if on { IconName::CircleCheck } else { IconName::Circle })
                                            .text_color(if on { k.good } else { k.muted }),
                                    )
                                    .accessibility_label(if on { "In use" } else { "Use this" })
                                    .tip(if on { "In use" } else { "Use this" })
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let id = (!on).then(|| pick.clone());
                                        state(cx)
                                            .update(cx, |s, cx| s.edit_settings(cx, |s| s.active_env = id))
                                    }),
                            )
                            .on_click(move |_, _, cx| go(Go::Environment(open.clone()), cx))
                            .context_menu(move |m, _, _| env_menu(m, &menu))
                    },
                ),
            )
            .into_any_element()
    }

    fn runner(&self, cx: &mut Context<Self>) -> AnyElement {
        let find = self.find(cx);
        let mut rows = vec![];
        for c in &state(cx).read(cx).collections {
            runs(&c.root, 0, &mut rows);
        }
        if rows.is_empty() {
            return empty(IconName::ListChecks, "Save a request in a collection to run it", cx)
                .into_any_element();
        }
        rows.retain(|r| r.name.to_lowercase().contains(&find));
        if rows.is_empty() {
            return empty(IconName::Search, "Nothing found", cx).into_any_element();
        }
        let (rows, current) = (Rc::new(rows), self.current.clone());
        uniform_list("runs", rows.len(), move |range, _, cx| {
            let k = skin(cx);
            range
                .filter_map(|i| {
                    let r = rows.get(i)?;
                    let (id, root) = (r.id.clone(), r.depth == 0);
                    let on = current.as_ref() == Some(&r.id);
                    Some(
                        h_flex()
                            .id(i)
                            .w_full()
                            .h(rems(1.95))
                            .gap_2()
                            .pr_2()
                            .pl(rems(0.5 + r.depth as f32 * 0.85))
                            .rounded(px(7.))
                            .text_sm()
                            .cursor_pointer()
                            .map(
                                |d| {
                                    if on {
                                        d.bg(k.accent.opacity(0.16))
                                    } else {
                                        d.hover(|d| d.bg(k.raised))
                                    }
                                },
                            )
                            .child(
                                icon(if root { IconName::Library } else { IconName::Folder })
                                    .small()
                                    .text_color(if root { k.accent } else { k.muted }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(root, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(r.name.clone()),
                            )
                            .child(div().text_xs().text_color(k.muted).child(r.count.to_string()))
                            .on_click(move |_, _, cx| go(Go::Runner(Some(id.clone())), cx)),
                    )
                })
                .collect()
        })
        .size_full()
        .into_any_element()
    }

    /// Whether a group of the history is open: its two halves are at first, a run is not.
    fn is_open(&self, id: &str) -> bool {
        [REQUESTS, RUNS, log_list::SAVED, log_list::BESIDE].contains(&id) != self.turned.contains(id)
    }

    fn history(&self, cx: &mut Context<Self>) -> AnyElement {
        let find = self.find(cx);
        let hit = |s: &str| find.is_empty() || s.to_lowercase().contains(&find);
        let s = state(cx).read(cx);
        let sent: Vec<_> = s
            .history
            .iter()
            .filter(|h| hit(&h.request.url))
            .map(|h| Past::Sent(Box::new(h.clone())))
            .collect();
        let mut rows = vec![];
        if !sent.is_empty() {
            let open = self.is_open(REQUESTS);
            rows.push(Past::Group { id: REQUESTS, count: sent.len(), open });
            if open {
                rows.extend(sent);
            }
        }
        // A run is found by its name, or by the requests in it, which then show.
        let mut runs = vec![];
        for r in &s.runs {
            let named = hit(&r.name);
            let found = |l: &RunLine| r.requests.get(l.item).is_some_and(|q| hit(&q.name) || hit(&q.url));
            let lines: Vec<usize> = (0..r.lines.len()).filter(|i| named || found(&r.lines[*i])).collect();
            if named || !lines.is_empty() {
                runs.push((r.clone(), lines, self.is_open(&r.id) || !named));
            }
        }
        if !runs.is_empty() {
            let open = self.is_open(RUNS);
            rows.push(Past::Group { id: RUNS, count: runs.len(), open });
            for (r, lines, unfolded) in runs.into_iter().filter(|_| open) {
                rows.push(Past::Run(r.clone(), unfolded));
                if unfolded {
                    rows.extend(lines.into_iter().map(|i| Past::Line(r.clone(), i)));
                }
            }
        }
        if rows.is_empty() {
            let (i, words) = if find.is_empty() {
                (IconName::Clock, "Requests you send and runs appear here")
            } else {
                (IconName::Search, "Nothing found")
            };
            return empty(i, words, cx).into_any_element();
        }
        uniform_list(
            "history",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| Some(this.past(i, rows.get(i)?, cx))).collect()
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn past(&self, ix: usize, row: &Past, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let line = |indent: f32| {
            h_flex()
                .id(("past", ix))
                .test_support()
                .w_full()
                .h(rems(2.))
                .gap_2()
                .pr_2()
                .pl(rems(indent))
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(k.raised))
        };
        let arrow = |open: bool| {
            icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                .xsmall()
                .text_color(k.muted)
        };
        let dot =
            |ok: bool| div().flex_none().size(rems(0.45)).rounded_full().bg(if ok { k.good } else { k.bad });
        let small = |t: String| div().flex_none().text_xs().text_color(k.muted).child(t);
        let when = |at: &chrono::DateTime<chrono::Local>| {
            let today = at.date_naive() == chrono::Local::now().date_naive();
            at.format(if today { "%H:%M" } else { "%d %b" }).to_string()
        };
        let turn = |id: String| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.turned.remove(&id) {
                    this.turned.insert(id.clone());
                }
                cx.notify();
            })
        };
        // A copy: opening the past must not touch the saved request.
        let again = |r: &Request| {
            let r = r.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                go(Go::Request(Box::new(Request { id: new_id(), ..r.clone() })), cx)
            }
        };
        match row {
            Past::Group { id, count, open } => line(0.4)
                .child(arrow(*open))
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(*id))
                .child(small(count.to_string()))
                .on_click(turn(id.to_string()))
                .into_any_element(),
            Past::Sent(h) => {
                let url = h.request.url.split("://").last().unwrap_or_default().to_owned();
                line(1.)
                    .child(dot(h.ok))
                    .child(badge(h.request.badge(), cx))
                    .child(div().flex_1().min_w_0().truncate().child(url))
                    .child(small(when(&h.at)))
                    .on_click(again(&h.request))
                    .into_any_element()
            }
            Past::Run(r, open) => {
                let mut words = format!("{} sent, {} failed", r.sent, r.failed);
                if let Some(a) = r.average_ms {
                    words += &format!(", {} on average", ms(a));
                }
                let (folder, words) = (r.folder.clone(), SharedString::from(words));
                line(1.)
                    .child(arrow(*open))
                    .child(dot(r.failed == 0))
                    .child(
                        icon(if r.load { IconName::Gauge } else { IconName::ListChecks })
                            .small()
                            .text_color(k.muted),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(r.name.clone()))
                    .child(small(format!("{}/{}", r.sent - r.failed.min(r.sent), r.sent)))
                    .child(small(when(&r.at)))
                    .on_hover(move |on, w, cx| crate::float::hover(*on, &words, w, cx))
                    .on_click(turn(r.id.clone()))
                    .context_menu(move |m, _, cx| {
                        let folder = folder.clone();
                        let there = state(cx).read(cx).collection_of(&folder).is_some();
                        m.item(
                            PopupMenuItem::new("Open in runner")
                                .icon(icon(IconName::ListChecks))
                                .disabled(!there)
                                .on_click(move |_, _, cx| go(Go::Runner(Some(folder.clone())), cx)),
                        )
                    })
                    .into_any_element()
            }
            Past::Line(r, at) => {
                let l = &r.lines[*at];
                let Some(q) = r.requests.get(l.item) else { return div().into_any_element() };
                line(2.5)
                    .child(dot(l.ok))
                    .child(badge(q.badge(), cx))
                    .child(div().flex_1().min_w_0().truncate().child(q.name.clone()))
                    .child(small(ms(l.ms)))
                    .on_click(again(q))
                    .into_any_element()
            }
        }
    }
}

/// The two halves of the history.
const REQUESTS: &str = "Requests";
const RUNS: &str = "Runner";

/// A row of the history.
enum Past {
    Group {
        id: &'static str,
        count: usize,
        open: bool,
    },
    Sent(Box<HistoryEntry>),
    Run(Rc<RunEntry>, bool),
    /// An answer of a run.
    Line(Rc<RunEntry>, usize),
}

pub fn new_collection(window: &mut Window, cx: &mut App) {
    ask("New collection", "", "Create", window, cx, |v, _, cx| {
        state(cx).update(cx, |s, cx| s.add_collection(Collection::new(v), cx))
    });
}

pub fn new_environment(window: &mut Window, cx: &mut App) {
    ask("New environment", "", "Create", window, cx, |v, _, cx| {
        state(cx).update(cx, |s, cx| {
            let e = Environment::new(v);
            let id = e.id.clone();
            s.save_environment(e, cx);
            if s.settings.active_env.is_none() {
                let id = Some(id.clone());
                s.edit_settings(cx, |s| s.active_env = id);
            }
            s.go(Go::Environment(id), cx);
        })
    });
}

fn env_menu(m: PopupMenu, e: &Environment) -> PopupMenu {
    let (a, b, c, d) = (e.clone(), e.clone(), e.clone(), e.clone());
    m.item(PopupMenuItem::new("Rename").icon(icon(IconName::Pencil)).on_click(move |_, w, cx| {
        let id = a.id.clone();
        ask("Rename", &a.name, "Rename", w, cx, move |v, _, cx| {
            state(cx).update(cx, |s, cx| {
                if let Some(e) = s.environments.iter().find(|e| e.id == id).cloned() {
                    s.save_environment(Environment { name: v, ..e }, cx);
                    s.go(Go::Refresh, cx);
                }
            })
        })
    }))
    .item(PopupMenuItem::new("Duplicate").icon(icon(IconName::Copy)).on_click(move |_, _, cx| {
        let copy = Environment { id: new_id(), name: format!("{} copy", b.name), ..b.clone() };
        state(cx).update(cx, |s, cx| s.save_environment(copy, cx))
    }))
    .item(
        PopupMenuItem::new("Export")
            .icon(icon(IconName::Upload))
            .on_click(move |_, w, cx| crate::transfer::export_env(&c, w, cx)),
    )
    .separator()
    .item(PopupMenuItem::new("Delete").icon(icon(IconName::Trash)).on_click(move |_, w, cx| {
        let id = d.id.clone();
        confirm(format!("Delete {}?", d.name), "Its variables go with it.", "Delete", w, cx, move |_, cx| {
            state(cx).update(cx, |s, cx| s.remove_environment(&id, cx))
        })
    }))
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let side = self.side;
        let body = match side {
            Side::Collections => self.tree(cx),
            Side::Environments => self.environments(cx),
            Side::History => self.history(cx),
            Side::Runner => self.runner(cx),
            Side::Logs => self.logs(cx),
        };
        v_flex()
            .size_full()
            .p_2()
            .gap_2()
            .rounded(px(12.))
            .bg(k.glass)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        entry(&self.filter)
                            .small()
                            .cleanable(true)
                            .prefix(icon(IconName::Search).xsmall().text_color(k.muted)),
                    )
                    .when(side == Side::Collections, |d| {
                        d.child(
                            tool("import", IconName::Download, "Import")
                                .on_click(|_, _, cx| go(Go::Import, cx)),
                        )
                    })
                    .when(matches!(side, Side::Collections | Side::Environments), |d| {
                        d.child(tool("add", IconName::Plus, "New").on_click(move |_, w, cx| {
                            if side == Side::Collections {
                                new_collection(w, cx)
                            } else {
                                new_environment(w, cx)
                            }
                        }))
                    })
                    .when(side == Side::History, |d| {
                        d.child(
                            tool("clear", IconName::Trash, "Clear history")
                                .on_click(|_, _, cx| state(cx).update(cx, |s, cx| s.clear_history(cx))),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().child(reveal(
                ("side", side as usize),
                div().size_full().child(body),
                cx,
            )))
    }
}
