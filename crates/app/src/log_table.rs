//! The lines of the logs view as a table: its header, its cells and the choosing of columns.

use super::LogsView;
use crate::log_text::LINE;
use crate::ui::*;
use api_er_core::columns::{LogColumn, Rule, between, fields};
use api_er_core::logs::LogLine;
use api_er_core::telnet::Shown;
use gpui_kit::component::checkbox::Checkbox;

/// How many lines say how wide a column starts.
const SAMPLE: usize = 50;
/// A column starts no wider than this many letters.
const LETTERS: usize = 60;

/// Choosing columns from what one line has.
pub struct Chooser {
    sample: Rc<LogLine>,
    /// The field for the name of each column.
    names: Vec<(Entity<InputState>, Subscription)>,
}

/// The edge of a column being dragged.
#[derive(Clone)]
struct Widen {
    of: EntityId,
    column: usize,
}

/// A column being dragged to another place in the chooser.
#[derive(Clone)]
struct Carry {
    of: EntityId,
    column: usize,
    name: SharedString,
}

impl Render for Widen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Render for Carry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        div().px_3().py_1().rounded(px(8.)).bg(k.raised).text_color(k.text).text_sm().child(self.name.clone())
    }
}

/// What a cell shows of a value: its first line.
fn cell(value: &str) -> String {
    let line = value.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    Shown::of(&line[..line.floor_char_boundary(LINE)]).text
}

impl LogsView {
    /// The value of every column in a line.
    pub(super) fn values(&self, text: &str) -> Vec<Option<String>> {
        let named = |c: &LogColumn| c.rules.iter().any(|r| matches!(r, Rule::Field(_)));
        let found = if self.columns.iter().any(named) { fields(text) } else { vec![] };
        self.columns.iter().map(|c| c.value(text, &found)).collect()
    }

    /// How wide each column is.
    pub(super) fn widths(&self, window: &Window) -> Vec<Pixels> {
        let rem = window.rem_size();
        let set = |i: usize| self.columns[i].width.map(|w| rem * (w as f32 / 16.));
        (0..self.columns.len())
            .map(|i| {
                set(i).unwrap_or_else(|| self.ch * self.letters.get(i).map_or(8, |n| *n) as f32 + rem * 0.5)
            })
            .collect()
    }

    /// Columns grow with what comes into them, and never shrink, so they hold still.
    pub(super) fn measure(&mut self) {
        let mut letters: Vec<usize> = self.columns.iter().map(|c| c.name.chars().count().max(4)).collect();
        for (n, was) in letters.iter_mut().zip(&self.letters) {
            *n = (*n).max(*was);
        }
        let shown = self.shown.iter().flat_map(|c| c.rows.iter().take(SAMPLE));
        for i in shown {
            for (n, v) in letters.iter_mut().zip(self.values(&self.lines[*i].text)) {
                *n = (*n).max(v.map_or(0, |v| cell(&v).chars().count()));
            }
        }
        letters.iter_mut().for_each(|n| *n = (*n).min(LETTERS));
        self.letters = letters;
    }

    /// Room for the time, in front of the columns.
    pub(super) fn time_wide(&self) -> Pixels {
        self.ch * 8.
    }

    /// The columns of one line, or the line as it is when it has none of them.
    pub(super) fn cells(&self, l: &LogLine, window_widths: &[Pixels], cx: &App) -> AnyElement {
        let k = skin(cx);
        let values = self.values(&l.text);
        if values.iter().all(Option::is_none) {
            let head = &l.text[..l.text.floor_char_boundary(LINE)];
            let text = Shown::of(head).text.replace(['\n', '\r'], " ");
            return div().flex_none().text_color(k.muted).child(text).into_any_element();
        }
        let one = |(value, wide): (Option<String>, &Pixels)| {
            let text = value.map(|v| cell(&v)).unwrap_or_default();
            let marks = self.filter.hits(&text).into_iter().map(|(r, term)| {
                let color = self.hue(term, cx).opacity(0.38);
                (r, HighlightStyle { background_color: Some(color), ..Default::default() })
            });
            let marks: Vec<_> = marks.collect();
            div().flex_none().w(*wide).truncate().child(StyledText::new(text).with_highlights(marks))
        };
        h_flex()
            .flex_none()
            .gap_2()
            .children(values.into_iter().zip(window_widths).map(one))
            .into_any_element()
    }

    /// The names over the columns. Their edges can be dragged.
    pub(super) fn head_row(&self, ix: usize, offset: Pixels, window: &Window, cx: &mut Context<Self>) -> Div {
        let k = skin(cx);
        let me = cx.entity_id();
        let widths = self.widths(window);
        let (rem, time) = (window.rem_size(), self.time_wide());
        // Where the first column begins: the margin, the colour mark, the time and two gaps.
        let first = rem * 0.5 + px(3.) + rem * 0.5 + time + rem * 0.5;
        let ends = widths.clone();
        let titles = self.columns.iter().zip(widths).enumerate().map(|(i, (c, wide))| {
            let drag = Widen { of: me, column: i };
            div().relative().flex_none().w(wide).truncate().child(c.name.clone()).child(
                div()
                    .id(("widen", ix * 1000 + i))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(6.))
                    .border_r_2()
                    .border_color(k.border)
                    .cursor_col_resize()
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                    .test_support(),
            )
        });
        let row = h_flex()
            .id(("head", ix))
            .ml(offset)
            .gap_2()
            .px_2()
            .py_1()
            .whitespace_nowrap()
            .font_family(CODE_FONT)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(k.muted)
            .child(div().flex_none().w(px(3.)))
            .child(div().flex_none().w(time).child("time"))
            .children(titles)
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Widen>, window, cx| {
                let drag = e.drag(cx).clone();
                if drag.of != me {
                    return;
                }
                let before = ends[..drag.column].iter().fold(first, |at, w| at + *w + rem * 0.5);
                let wide = (e.event.position.x - e.bounds.left() - before).max(rem * 2.);
                let units = (f32::from(wide) * 16. / f32::from(window.rem_size())) as u32;
                if let Some(c) = this.columns.get_mut(drag.column) {
                    c.width = Some(units);
                    this.shown.iter_mut().for_each(|c| c.wide = px(0.));
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, _: &Widen, _, cx| this.remember(cx)))
            .test_support();
        div().w_full().flex_none().overflow_hidden().border_b_1().border_color(k.border).child(row)
    }

    /// What "Copy shown lines" gives in the table: the columns, with tabs between them.
    pub(super) fn table_text(&self) -> String {
        let names: Vec<&str> = self.columns.iter().map(|c| c.name.as_str()).collect();
        let mut out = format!("time\t{}\n", names.join("\t"));
        for c in &self.shown {
            for i in c.rows.iter() {
                let l = &self.lines[*i];
                let values = self.values(&l.text);
                let row = if values.iter().all(Option::is_none) {
                    l.text.replace(['\n', '\r', '\t'], " ")
                } else {
                    let tidy = |v: Option<String>| v.map(|v| cell(&v).replace('\t', " ")).unwrap_or_default();
                    values.into_iter().map(tidy).collect::<Vec<_>>().join("\t")
                };
                out.push_str(&format!("{}\t{row}\n", l.at.format("%H:%M:%S%.3f")));
            }
        }
        out
    }

    // ---- choosing ------------------------------------------------------------------

    pub(super) fn set_table(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.table = on;
        self.touch.selection = None;
        if !on {
            self.chooser = None;
        } else if self.columns.is_empty() {
            self.choose(None, window, cx);
        }
        self.refilter(cx);
    }

    /// Offer what a line has. Without one, the newest of those with the most.
    pub(super) fn choose(
        &mut self,
        sample: Option<Rc<LogLine>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let richest = || {
            let shown = self.shown.iter().flat_map(|c| c.rows.iter().take(SAMPLE));
            // The last of equals wins, so from the oldest to the newest.
            let lines: Vec<_> = shown.map(|i| &self.lines[*i]).collect();
            lines.into_iter().rev().max_by_key(|l| fields(&l.text).len()).cloned()
        };
        let Some(sample) = sample.or_else(richest) else {
            return toast_info("No lines to choose from yet", window, cx);
        };
        self.chooser = Some(Chooser { sample, names: vec![] });
        self.name_fields(window, cx);
    }

    /// The columns are others now: fields for their names, and widths measured afresh.
    fn name_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.letters.clear();
        if self.chooser.is_some() {
            let names =
                (0..self.columns.len())
                    .map(|i| {
                        let field = input(&self.columns[i].name, "Name", window, cx);
                        let heard =
                            cx.subscribe_in(&field, window, move |this, e, event: &InputEvent, w, cx| {
                                match event {
                                    InputEvent::Change => {
                                        if let Some(c) = this.columns.get_mut(i) {
                                            c.name = e.read(cx).value().to_string();
                                            this.refilter(cx);
                                        }
                                    }
                                    InputEvent::PressEnter { .. } => this.join_namesakes(w, cx),
                                    _ => {}
                                }
                            });
                        (field, heard)
                    })
                    .collect();
            if let Some(c) = &mut self.chooser {
                c.names = names;
            }
        }
        self.refilter(cx);
    }

    pub(super) fn done_choosing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.join_namesakes(window, cx);
        self.chooser = None;
        cx.notify();
    }

    /// Columns of one name are one column, with every way of finding its value.
    fn join_namesakes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut joined: Vec<LogColumn> = vec![];
        for c in std::mem::take(&mut self.columns) {
            match joined.iter_mut().find(|j| j.name == c.name) {
                Some(j) => {
                    j.rules.extend(c.rules.into_iter().filter(|r| !j.rules.contains(r)).collect::<Vec<_>>())
                }
                None => joined.push(c),
            }
        }
        self.columns = joined;
        self.name_fields(window, cx);
    }

    /// One more way of finding the value of the column of this name, which may be a new one.
    pub(super) fn add_column(&mut self, name: &str, rule: Rule, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        match self.columns.iter_mut().find(|c| c.name == name) {
            Some(c) if c.rules.contains(&rule) => {}
            Some(c) => c.rules.push(rule),
            None => self.columns.push(LogColumn { name: name.into(), rules: vec![rule], width: None }),
        }
        self.table = true;
        self.name_fields(window, cx);
    }

    fn drop_column(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i < self.columns.len() {
            self.columns.remove(i);
            self.name_fields(window, cx);
        }
    }

    fn carry(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if from != to && from < self.columns.len() && to < self.columns.len() {
            let c = self.columns.remove(from);
            self.columns.insert(to, c);
            self.name_fields(window, cx);
        }
    }

    /// Asks what to call the selected part of a line, and makes a column of it.
    pub(super) fn selection_column(
        &mut self,
        line: &LogLine,
        part: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((rule, name)) = between(&line.text, part) else {
            return toast_info("Select a part of one line", window, cx);
        };
        let me = cx.entity();
        ask_for("Add as column", &name, "Name", "Add", window, cx, move |name, window, cx| {
            me.update(cx, |v, cx| v.add_column(&name, rule.clone(), window, cx))
        });
    }

    /// The columns, and under them what else the sample line has.
    pub(super) fn chooser_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chooser = self.chooser.as_ref()?;
        let k = skin(cx);
        let me = cx.entity_id();
        let found = fields(&chooser.sample.text);
        let used = |name: &str| {
            let rule = Rule::Field(name.to_owned());
            self.columns.iter().any(|c| c.rules.contains(&rule))
        };
        let value = |v: String| div().flex_1().min_w_0().truncate().text_color(k.muted).child(cell(&v));

        let kept = self.columns.iter().zip(&chooser.names).enumerate().map(|(i, (c, (name, _)))| {
            let drag = Carry { of: me, column: i, name: c.name.clone().into() };
            let now = c.value(&chooser.sample.text, &found).unwrap_or_else(|| "not in this line".into());
            h_flex()
                .id(("col", i))
                .gap_2()
                .child(
                    div()
                        .id(("col-grip", i))
                        .flex_none()
                        .cursor_grab()
                        .child(icon(IconName::GripVertical).xsmall().text_color(k.muted))
                        .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                        .test_support(),
                )
                .child(div().flex_none().w(rems(12.)).child(entry(name).small()))
                .child(value(now))
                .child(
                    tool(("col-drop", i), IconName::X, "Remove the column")
                        .xsmall()
                        .on_click(cx.listener(move |this, _, w, cx| this.drop_column(i, w, cx))),
                )
                .on_drop(cx.listener(move |this, d: &Carry, w, cx| {
                    if d.of == me {
                        this.carry(d.column, i, w, cx);
                    }
                }))
                .test_support()
        });
        let kept: Vec<_> = kept.collect();

        let more = found.iter().filter(|f| !used(&f.0)).enumerate().map(|(j, (name, v))| {
            let tick = {
                let name = name.clone();
                move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    this.add_column(&name, Rule::Field(name.clone()), w, cx)
                }
            };
            h_flex()
                .id(("field", j))
                .gap_2()
                .py_0p5()
                .cursor_pointer()
                .hover(|d| d.bg(k.raised))
                .child(Checkbox::new(("tick", j)).checked(false).small())
                .child(div().flex_none().w(rems(12.)).truncate().child(name.clone()))
                .child(value(v.clone()))
                .on_click(cx.listener(move |this, _, w, cx| tick(this, w, cx)))
                .test_support()
        });
        let more: Vec<_> = more.collect();
        let empty = kept.is_empty() && more.is_empty();

        let top =
            h_flex()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child("Columns"))
                .child(
                    div().flex_1().min_w_0().truncate().text_xs().text_color(k.muted).child(
                        "Tick what to show. For anything else, open a line, select it and right click.",
                    ),
                )
                .child(
                    Button::new("columns-done")
                        .small()
                        .primary()
                        .label("Done")
                        .on_click(cx.listener(|this, _, w, cx| this.done_choosing(w, cx))),
                );
        let list = v_flex()
            .id("column-list")
            .max_h(rems(14.))
            .gap_1()
            .text_sm()
            .overflow_y_scroll()
            .children(kept)
            .children(more)
            .when(empty, |d| d.child(div().text_color(k.muted).child("No fields found in this line")));
        Some(
            v_flex()
                .id("chooser")
                .flex_none()
                .gap_2()
                .p_2()
                .rounded(px(10.))
                .bg(k.surface)
                .border_1()
                .border_color(k.border)
                .child(top)
                .child(list)
                .test_support()
                .into_any_element(),
        )
    }
}
