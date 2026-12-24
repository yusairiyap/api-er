//! Import and export: Postman files, zips, cURL text and api-er's own backups.

use crate::kv::{PickWhat, pick};
use crate::response_view::save_file;
use crate::state::{Go, state};
use crate::ui::*;
use api_er_core::postman;
use api_er_core::store::KeptLogs;
use api_er_core::{Collection, Environment, Id, Item, Request};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogAction, DialogFooter};
use gpui_kit::component::switch::Switch;
use std::path::PathBuf;

pub fn import(window: &mut Window, cx: &mut App) {
    pick(PickWhat::Files, window, cx, import_files);
}

/// Pick files and put the single requests in them into this folder.
pub fn import_here(folder: Id, window: &mut Window, cx: &mut App) {
    pick(PickWhat::Files, window, cx, move |paths, w, cx| import_into(paths, Some(folder), w, cx));
}

pub fn import_files(paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    import_into(paths, None, window, cx)
}

/// Single requests go to `folder`, or open in a tab to be saved where someone wants them.
pub fn import_into(paths: Vec<PathBuf>, folder: Option<Id>, window: &mut Window, cx: &mut App) {
    // Big exports take a moment to parse, so keep the window moving.
    let task = cx.background_executor().spawn(async move {
        paths
            .into_iter()
            .map(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let r =
                    std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| postman::import(&name, &b));
                (name, r)
            })
            .collect::<Vec<_>>()
    });
    window
        .spawn(cx, async move |cx| {
            let done = task.await;
            let _ = cx.update(|w, cx| {
                for (name, r) in done {
                    match r {
                        Ok(i) if i.is_empty() => toast_err(format!("{name}: nothing to import found"), w, cx),
                        Ok(mut i) => {
                            let loose = !i.requests.is_empty() && folder.is_none();
                            let note = if loose { ". Save it where you want it" } else { "" };
                            toast_ok(format!("{}{note}", i.summary()), w, cx);
                            state(cx).update(cx, |s, cx| {
                                for r in std::mem::take(&mut i.requests) {
                                    if let Some(f) = &folder {
                                        s.add_item(f, Item::Request(Box::new(r.clone())), cx);
                                    }
                                    s.go(Go::Request(Box::new(r)), cx);
                                }
                                s.absorb(i, cx)
                            });
                        }
                        Err(e) => toast_err(format!("{name}: {e:#}"), w, cx),
                    }
                }
            });
        })
        .detach();
}

/// A name every file system accepts.
fn file_name(name: &str) -> String {
    let s: String =
        name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    s.trim_matches([' ', '.']).to_owned()
}

/// Something to share: the name of its file and what is in it. Never with secrets.
type Parcel = (String, String);

/// A collection, a folder of one, or a request.
pub fn parcel(id: &str, cx: &App) -> Option<Parcel> {
    let s = state(cx).read(cx);
    if let Some(r) = s.saved(id) {
        return Some((format!("{}.request.json", file_name(&r.name)), postman::export_request(r, false)));
    }
    let c = s.collection_of(id)?;
    let part;
    let c = if c.root.id == id {
        c
    } else {
        // A folder is a collection of its own where it goes.
        let root = c.clone().folder_mut(id)?.clone();
        part = Collection { root, vars: vec![] };
        &part
    };
    let name = format!("{}.postman_collection.json", file_name(&c.root.name));
    Some((name, postman::export_collection(c, false)))
}

/// Logs with their filter.
pub fn log_parcel(logs: KeptLogs) -> Parcel {
    (format!("{}.logs.json", file_name(&logs.set.name)), postman::export_logs(&[logs]))
}

pub fn export_one((name, text): Parcel, window: &mut Window, cx: &mut App) {
    save_file(&name, text.into_bytes(), window, cx);
}

/// A file for a drag that leaves the window. It has to exist, so it is written to a temporary folder,
/// from where the ones of an earlier day go.
pub fn carry(parcel: Option<Parcel>) -> Option<ExternalDragPayload> {
    let (name, text) = parcel?;
    let dir = std::env::temp_dir().join("api-er-shared");
    std::fs::create_dir_all(&dir).ok()?;
    for f in std::fs::read_dir(&dir).ok()?.flatten() {
        let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > Duration::from_secs(24 * 3600)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
    let path = dir.join(name);
    std::fs::write(&path, text).ok()?;
    Some(ExternalDragPayload::Files(FileDragPaths::new([(path, false)])))
}

pub fn export_env(e: &Environment, window: &mut Window, cx: &mut App) {
    let out = postman::export_environment(e, false).into_bytes();
    save_file(&format!("{}.postman_environment.json", file_name(&e.name)), out, window, cx);
}

struct ExportForm {
    off: Vec<Id>,
    globals: bool,
    logs: bool,
    secrets: bool,
}

pub fn export(window: &mut Window, cx: &mut App) {
    let form = cx.new(|_| ExportForm { off: vec![], globals: true, logs: true, secrets: false });
    window.open_dialog(cx, move |d, _, _| {
        let f = form.clone();
        d.title("Export")
            .w(px(460.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogAction::new().child(Button::new("ok").primary().label("Save zip"))),
            )
            .on_ok(move |_, w, cx| {
                let f = f.read(cx);
                let st = state(cx);
                let s = st.read(cx);
                let c: Vec<_> =
                    s.collections.iter().filter(|c| !f.off.contains(&c.root.id)).cloned().collect();
                let e: Vec<_> = s.environments.iter().filter(|e| !f.off.contains(&e.id)).cloned().collect();
                let g = if f.globals { s.globals.clone() } else { vec![] };
                let l = if f.logs { s.kept_logs() } else { vec![] };
                match postman::export_zip(&c, &e, &g, &l, f.secrets) {
                    Ok(zip) => save_file("api-er-export.zip", zip, w, cx),
                    Err(e) => toast_err(format!("{e:#}"), w, cx),
                }
                true
            })
    });
}

impl Render for ExportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let st = state(cx);
        let s = st.read(cx);
        let rows = s
            .collections
            .iter()
            .map(|c| (c.root.id.clone(), c.root.name.clone(), IconName::Library))
            .chain(s.environments.iter().map(|e| (e.id.clone(), e.name.clone(), IconName::Layers)))
            .collect::<Vec<_>>();
        let row = |i: IconName, name: String, check: Checkbox| {
            h_flex()
                .gap_2()
                .py_1()
                .text_sm()
                .child(check)
                .child(icon(i).small().text_color(k.muted))
                .child(div().truncate().child(name))
        };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .id("what")
                    .max_h(rems(18.))
                    .overflow_y_scroll()
                    .children(rows.into_iter().enumerate().map(|(ix, (id, name, i))| {
                        let on = !self.off.contains(&id);
                        row(
                            i,
                            name,
                            Checkbox::new(ix).checked(on).on_click(cx.listener(
                                move |this, v: &bool, _, cx| {
                                    this.off.retain(|x| *x != id);
                                    if !v {
                                        this.off.push(id.clone());
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                    }))
                    .child(row(
                        IconName::Globe,
                        "Globals".into(),
                        Checkbox::new("globals").checked(self.globals).on_click(cx.listener(
                            |this, v: &bool, _, cx| {
                                this.globals = *v;
                                cx.notify();
                            },
                        )),
                    ))
                    .when(!s.kept_logs().is_empty(), |d| {
                        d.child(row(
                            IconName::ScrollText,
                            "Saved logs and their filters".into(),
                            Checkbox::new("logs").checked(self.logs).on_click(cx.listener(
                                |this, v: &bool, _, cx| {
                                    this.logs = *v;
                                    cx.notify();
                                },
                            )),
                        ))
                    }),
            )
            .child(
                Switch::new("secrets")
                    .checked(self.secrets)
                    .label("Include hidden values such as passwords and tokens")
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.secrets = *v;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(k.muted)
                    .child("Collections, environments and globals also open in Postman."),
            )
    }
}

const SAMPLES: &str = include_str!("../assets/samples.json");

/// Something harmless to press Send on. Gives the first sample, and never adds them twice.
pub fn add_samples(cx: &mut App) -> Option<Request> {
    let i = postman::import("samples.json", SAMPLES.as_bytes()).ok()?;
    let name = i.collections.first()?.root.name.clone();
    state(cx).update(cx, |s, cx| {
        if !s.collections.iter().any(|c| c.root.name == name) {
            s.absorb(i, cx);
        }
        let c = s.collections.iter().find(|c| c.root.name == name)?;
        c.requests(None).first().map(|r| (*r).clone())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn samples_can_be_read() {
        let i = api_er_core::postman::import("samples.json", super::SAMPLES.as_bytes()).unwrap();
        assert!(!i.collections[0].requests(None).is_empty());
    }
}
