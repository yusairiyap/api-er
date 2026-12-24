//! The logs in the left panel: those of the Logs tab, saved ones, and those beside requests.

use super::Sidebar;
use crate::logs_view::LOGS_TAB;
use crate::state::{Go, state};
use crate::transfer;
use crate::ui::*;
use api_er_core::store::{KeptLogs, LogSet};
use api_er_core::{Id, LogSource, new_id};
use gpui_kit::component::menu::PopupMenu;

pub const SAVED: &str = "Saved";
pub const BESIDE: &str = "From requests";

enum Row {
    /// The Logs tab, with how many logs it has.
    Main(usize),
    Group(&'static str, usize, bool),
    Saved(LogSet),
    /// A request that has logs.
    Beside {
        id: Id,
        name: SharedString,
        folder: SharedString,
        badge: String,
        logs: Vec<LogSource>,
    },
    Hint,
}

fn go(g: Go, cx: &mut App) {
    state(cx).update(cx, |s, cx| s.go(g, cx));
}

/// Save a copy, filter included, of the logs that are kept under `from`.
fn keep(name: String, from: &str, logs: Vec<LogSource>, cx: &mut App) {
    let set = LogSet { id: new_id(), name, logs };
    let id = set.id.clone();
    state(cx).update(cx, |s, cx| {
        let look = s.log_look(from);
        s.save_log_set(set, cx);
        s.save_log_look(&id, look, cx);
        s.go(Go::LogSet(id), cx);
    });
}

/// Logs on their way out of the window, with their filter.
#[derive(Clone)]
struct DragLogs(LogSet);

impl Render for DragLogs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let d = div().px_3().py_1().rounded(px(8.)).bg(k.accent).text_color(k.on_accent).text_sm();
        d.child(self.0.name.clone())
    }
}

fn kept(set: &LogSet, cx: &App) -> KeptLogs {
    KeptLogs { set: set.clone(), look: state(cx).read(cx).log_look(&set.id) }
}

fn export(set: &LogSet) -> PopupMenuItem {
    let set = set.clone();
    PopupMenuItem::new("Export")
        .icon(icon(IconName::Upload))
        .on_click(move |_, w, cx| transfer::export_one(transfer::log_parcel(kept(&set, cx)), w, cx))
}

fn import() -> PopupMenuItem {
    PopupMenuItem::new("Import").icon(icon(IconName::Download)).on_click(|_, w, cx| transfer::import(w, cx))
}

fn drags<E: StatefulInteractiveElement>(row: E, set: LogSet) -> E {
    row.on_drag(DragLogs(set), |d, _, _, cx| cx.new(|_| d.clone())).external_drag_payload(
        |d: &DragLogs, _, cx| transfer::carry(Some(transfer::log_parcel(kept(&d.0, cx)))),
    )
}

fn set_menu(m: PopupMenu, set: &LogSet) -> PopupMenu {
    let (a, b, c) = (set.clone(), set.clone(), set.clone());
    m.item(PopupMenuItem::new("Rename").icon(icon(IconName::Pencil)).on_click(move |_, w, cx| {
        let id = a.id.clone();
        ask("Rename", &a.name, "Rename", w, cx, move |name, _, cx| {
            state(cx).update(cx, |s, cx| {
                if let Some(set) = s.log_set(&id).cloned() {
                    s.save_log_set(LogSet { name, ..set }, cx);
                    s.go(Go::Refresh, cx);
                }
            })
        })
    }))
    .item(
        PopupMenuItem::new("Duplicate")
            .icon(icon(IconName::Copy))
            .on_click(move |_, _, cx| keep(format!("{} copy", b.name), &b.id, b.logs.clone(), cx)),
    )
    .item(export(set))
    .item(import())
    .separator()
    .item(PopupMenuItem::new("Delete").icon(icon(IconName::Trash)).on_click(move |_, w, cx| {
        let id = c.id.clone();
        let detail = "Only this entry and its filter go. The logs themselves stay.";
        confirm(format!("Delete {}?", c.name), detail, "Delete", w, cx, move |_, cx| {
            state(cx).update(cx, |s, cx| s.remove_log_set(&id, cx))
        })
    }))
}

impl Sidebar {
    fn log_rows(&self, cx: &App) -> Vec<Row> {
        let find = self.find(cx);
        let s = state(cx).read(cx);
        let hit = |s: &str| s.to_lowercase().contains(&find);
        let any = |logs: &[LogSource]| logs.iter().any(|l| hit(&l.name));
        let mut rows = vec![];
        if hit("logs") || any(&s.logs) {
            rows.push(Row::Main(s.logs.len()));
        }
        let mut group = |name: &'static str, list: Vec<Row>| {
            if !list.is_empty() {
                let open = self.is_open(name);
                rows.push(Row::Group(name, list.len(), open));
                rows.extend(list.into_iter().filter(|_| open));
            }
        };
        let saved = s.log_sets.iter().filter(|s| hit(&s.name) || any(&s.logs));
        group(SAVED, saved.map(|s| Row::Saved(s.clone())).collect());
        let mut beside = vec![];
        for c in &s.collections {
            for r in c.requests(None).into_iter().filter(|r| !r.logs.is_empty()) {
                let path = c.path_to(&r.id).unwrap_or_default();
                let folder = path.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(" / ");
                if hit(&r.name) || hit(&folder) || any(&r.logs) {
                    beside.push(Row::Beside {
                        id: r.id.clone(),
                        name: r.name.clone().into(),
                        folder: folder.into(),
                        badge: r.badge().to_owned(),
                        logs: r.logs.clone(),
                    });
                }
            }
        }
        group(BESIDE, beside);
        if s.log_sets.is_empty() && find.is_empty() {
            rows.push(Row::Hint);
        }
        rows
    }

    pub fn logs(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.log_rows(cx);
        if rows.is_empty() {
            return empty(IconName::Search, "Nothing found", cx).into_any_element();
        }
        uniform_list(
            "log-list",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| Some(this.log_row(i, rows.get(i)?, cx))).collect()
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn log_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let current = self.current.as_deref();
        let line = |indent: f32, on: bool| {
            h_flex()
                .id(("log-row", ix))
                .test_support()
                .w_full()
                .h(rems(2.))
                .gap_2()
                .pr_2()
                .pl(rems(indent))
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .map(|d| if on { d.bg(k.accent.opacity(0.16)) } else { d.hover(|d| d.bg(k.raised)) })
        };
        let small = |t: String| div().flex_none().text_xs().text_color(k.muted).child(t);
        let title = |t: SharedString| div().flex_1().min_w_0().truncate().child(t);
        let sign =
            |on: bool| icon(IconName::ScrollText).small().text_color(if on { k.accent } else { k.muted });
        let names = |logs: &[LogSource]| logs.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ");
        match row {
            Row::Main(n) => {
                let on = current == Some(LOGS_TAB);
                let logs = state(cx).read(cx).logs.clone();
                let set = LogSet { id: LOGS_TAB.into(), name: "Logs".into(), logs };
                let row = line(0.5, on)
                    .child(sign(on))
                    .child(title("Logs".into()))
                    .child(small(n.to_string()))
                    .on_click(|_, _, cx| go(Go::Logs, cx));
                let row = if set.logs.is_empty() { row } else { drags(row, set.clone()) };
                row.context_menu(move |m, _, _| {
                    let m = if set.logs.is_empty() { m } else { m.item(export(&set)) };
                    m.item(import())
                })
                .into_any_element()
            }
            Row::Group(name, n, open) => {
                let name = *name;
                let arrow = if *open { IconName::ChevronDown } else { IconName::ChevronRight };
                line(0.4, false)
                    .child(icon(arrow).xsmall().text_color(k.muted))
                    .child(title(name.into()).font_weight(FontWeight::SEMIBOLD))
                    .child(small(n.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.turned.remove(name) {
                            this.turned.insert(name.into());
                        }
                        cx.notify();
                    }))
                    .context_menu(|m, _, _| m.item(import()))
                    .into_any_element()
            }
            Row::Saved(set) => {
                let on = current == Some(&*set.id);
                let (id, menu, tip) = (set.id.clone(), set.clone(), SharedString::from(names(&set.logs)));
                drags(line(1., on), set.clone())
                    .child(sign(on))
                    .child(title(set.name.clone().into()))
                    .child(small(set.logs.len().to_string()))
                    .on_hover(move |on, w, cx| crate::float::hover(*on, &tip, w, cx))
                    .on_click(move |_, _, cx| go(Go::LogSet(id.clone()), cx))
                    .context_menu(move |m, _, _| set_menu(m, &menu))
                    .into_any_element()
            }
            Row::Beside { id, name, folder, badge: method, logs } => {
                let on = current == Some(&**id);
                let tip = SharedString::from(format!("{folder}: {}", names(logs)));
                let (open, from, name2, logs2) = (id.clone(), id.clone(), name.clone(), logs.clone());
                let set = LogSet { id: id.clone(), name: name.to_string(), logs: logs.clone() };
                drags(line(1., on), set.clone())
                    .child(badge(method, cx))
                    .child(title(name.clone()))
                    .child(small(logs.len().to_string()))
                    .on_hover(move |on, w, cx| crate::float::hover(*on, &tip, w, cx))
                    .on_click(move |_, _, cx| go(Go::RequestLogs(open.clone()), cx))
                    .context_menu(move |m, _, _| {
                        let (from, name, logs) = (from.clone(), name2.clone(), logs2.clone());
                        m.item(
                            PopupMenuItem::new("Save a copy under Saved")
                                .icon(icon(IconName::Save))
                                .on_click(move |_, _, cx| keep(name.to_string(), &from, logs.clone(), cx)),
                        )
                        .item(export(&set))
                        .item(import())
                    })
                    .into_any_element()
            }
            Row::Hint => h_flex()
                .h(rems(2.))
                .px_2()
                .gap_1p5()
                .text_xs()
                .text_color(k.muted)
                .child(icon(IconName::Save).xsmall())
                .child("above the lines saves logs here")
                .into_any_element(),
        }
    }
}
