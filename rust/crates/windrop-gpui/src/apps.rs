// SPDX-License-Identifier: GPL-2.0-only
//! NPP v3 native apps: the worker owns the view and its state, the host owns all widgets.
use super::*;
use serde_json::{Value as V, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
pub const FIRST: usize = 12;
#[derive(Clone, Default)]
pub struct Registry {
    slots: BTreeMap<usize, Arc<Page>>,
    epoch: u64,
}
pub struct Page {
    pub owner: String,
    pub doc: V,
    pub rev: u64,
    pub name: String,
    pub measured: bool,
}
pub fn text<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn list<'a>(v: &'a V, k: &str) -> &'a [V] {
    v[k].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}
fn check(ok: bool) -> Result<(), String> {
    ok.then_some(())
        .ok_or_else(|| "invalid native page".to_string())
}
fn validate(doc: &V, measured: bool) -> Result<(), String> {
    check(
        doc["schema"] == "windroppage/1" && doc.to_string().len() <= 65536 && key(text(doc, "route")),
    )?;
    let sections = list(doc, "sections");
    check((1..=24).contains(&sections.len()))?;
    let mut controls = HashSet::new();
    let mut fields = HashSet::new();
    let mut num = 0;
    let accessible = |v:&V| v.get("ariaLabel").is_none_or(|x|x.as_str().is_some_and(|s| {
        !s.trim().is_empty() && s.chars().count()<=120 && !s.chars().any(char::is_control)
    }));
    let mut check_id = |a: &V| -> Result<(), String> {
        check(accessible(a))?;
        let id = text(a, "id");
        check(
            key(id) && controls.insert(id.to_string()) && (measured || a.get("native").is_none()),
        )?;
        check(text(a, "label").chars().count() <= 42 && text(a, "title").chars().count() <= 120)
    };
    for section in sections {
        check(text(section, "title").len() <= 160 && section["rows"].is_array())?;
        for r in list(section, "rows") {
            num += 1;
            check(accessible(r))?;
            check(
                num <= 120
                    && text(r, "hint").len() <= 1024
                    && text(r, "title").chars().count() <= 120,
            )?;
            check(measured || r.get("bind").is_none())?;
            let max = match text(r, "kind") {
                "input" => {
                    let id = text(r, "id");
                    check(
                        key(id)
                            && fields.insert(id)
                            && fields.len() <= 16
                            && text(r, "value").chars().count() <= 200,
                    )?;
                    0
                }
                "checkbox" | "switch" => {
                    check_id(r)?;
                    0
                }
                "progress" => {
                    check(r["percent"].as_u64().is_some_and(|n| n <= 100))?;
                    0
                }
                "grid" | "tabs" => 12,
                "" | "row" | "metric" => 2,
                _ => return Err("unsupported widget".into()),
            };
            let buttons = list(r, "buttons");
            check(buttons.len() <= max)?;
            for b in buttons {
                check_id(b)?;
                check(!text(b, "label").is_empty())?
            }
        }
    }
    if let Some(b) = doc.get("footer") {
        check_id(b)?;
        check(!text(b, "label").is_empty())?
    }
    check(text(doc, "message").len() <= 512)
}
impl Registry {
    pub fn page(&self, slot: usize) -> Option<&Page> {
        self.slots.get(&slot).map(Arc::as_ref)
    }
    pub fn items(&self) -> impl Iterator<Item = (usize, &Page)> {
        self.slots.iter().map(|(k, v)| (*k, v.as_ref()))
    }
    pub fn find(&self, id: &str) -> Option<usize> {
        self.items().find(|(_, p)| p.owner == id).map(|(k, _)| k)
    }
    pub fn remove(&mut self, id: &str) {
        self.slots.retain(|_, p| p.owner != id);
    }
    pub fn retain(&mut self, installed: &[V]) {
        self.slots.retain(|_, p| {
            installed.iter().any(|v| {
                v["enabled"] == true
                    && v["id"] == p.owner.trim_start_matches("plugin:")
                    && list(v, "grantedPermissions").iter().any(|a| a == "ui-bar")
            })
        });
    }
    pub fn mount(
        &mut self,
        owner: &str,
        name: &str,
        doc: &V,
        measured: bool,
    ) -> Result<(), String> {
        if doc.is_null() {
            self.remove(owner);
            return Ok(());
        }
        validate(doc, measured)?;
        let slot = self
            .find(owner)
            .or_else(|| (FIRST..FIRST + 32).find(|i| !self.slots.contains_key(i)))
            .ok_or("too many apps")?;
        self.epoch += 1;
        self.slots.insert(
            slot,
            Arc::new(Page {
                owner: owner.into(),
                name: name.chars().take(42).collect(),
                doc: doc.clone(),
                rev: self.epoch,
                measured,
            }),
        );
        Ok(())
    }
    pub fn dispatch(
        &self,
        slot: usize,
        rev: u64,
        id: &str,
        inputs: &V,
    ) -> Result<(&str, V), String> {
        let p = self
            .page(slot)
            .filter(|p| p.rev == rev)
            .ok_or("page changed")?;
        let rows = list(&p.doc, "sections")
            .iter()
            .flat_map(|s| list(s, "rows"));
        let mut values = json!({});
        let mut action = None;
        for row in rows {
            if row["kind"] == "input" {
                let field = text(row, "id");
                values[field] = json!(text(inputs, field).chars().take(200).collect::<String>());
            }
            if row["disabled"] == true {
                continue;
            }
            if matches!(text(row, "kind"), "checkbox" | "switch") && row["id"] == id {
                action = Some(row)
            }
            if let Some(b) = list(row, "buttons").iter().find(|b| b["id"] == id) {
                action = Some(b)
            }
        }
        if p.doc["footer"]["id"] == id {
            action = Some(&p.doc["footer"])
        }
        let a = action
            .filter(|a| a["disabled"] != true && a.get("native").is_none())
            .ok_or("action unavailable")?;
        let mut msg = json!({"do":"ui_action","source":"page","id":id,"route":p.doc["route"],"values":values});
        if matches!(text(a, "kind"), "checkbox" | "switch") {
            msg["checked"] = json!(a["checked"] != true)
        }
        Ok((&p.owner, msg))
    }
}
impl Page {
    pub fn glyph(&self) -> &'static str {
        match text(&self.doc, "icon") {
            "speed" => "\u{e7c1}",
            "folder" => "\u{e8b7}",
            "note" => "\u{e70b}",
            "chart" => "\u{e9d2}",
            "cloud" => "\u{e753}",
            "phone" => "\u{e8ea}",
            "tools" => "\u{e90f}",
            _ => "\u{e74c}",
        }
    }
}

#[derive(Clone, Default)]
pub struct Drafts(std::cell::RefCell<BTreeMap<(usize, u64, String), Entity<input::Edit>>>);
impl Drafts {
    fn values(&self, slot: usize, rev: u64, cx: &App) -> V {
        let mut out = json!({});
        for ((s, r, k), edit) in self.0.borrow().iter() {
            if *s == slot && *r == rev {
                out[k] = json!(edit.read(cx).text.chars().take(200).collect::<String>())
            }
        }
        out
    }
}
fn activate(s: &mut Ui, w: &mut Window, cx: &mut Context<Ui>, slot: usize, rev: u64, b: &V) {
    let Some(page) = s.state.apps.page(slot).filter(|p| p.rev == rev) else {
        return;
    };
    if page.measured && b["native"].is_string() {
        race::activate(s, w, cx, b);
        return;
    }
    s.dispatch(live::Action::App(
        slot,
        rev,
        text(b, "id").into(),
        s.app_fields.values(slot, rev, cx),
    ));
}
fn control(
    d: Div,
    id: usize,
    cx: &mut Context<Ui>,
    slot: usize,
    page: &Page,
    b: &V,
    disabled: bool,
) -> Div {
    let rev = page.rev;
    let a = b.clone();
    if disabled || a["disabled"] == true {
        return div().child(d.opacity(0.45));
    }
    let button = click(d, 120000 + id, cx, move |s, w, cx| {
        activate(s, w, cx, slot, rev, &a)
    });
    let title = ["ariaLabel", "label", "title", "id"].into_iter()
        .map(|key| text(b,key)).find(|s| !s.trim().is_empty()).unwrap_or(&page.name).to_owned();
    div().child(match text(b,"kind") {
        "switch" => accessibility::toggle(button, title, b["checked"]==true),
        "checkbox" => button.role(Role::CheckBox).aria_label(title)
            .aria_toggled(if b["checked"]==true {Toggled::True} else {Toggled::False}),
        _ => button.aria_label(title),
    })
}
impl Ui {
    pub(super) fn app_footer(&self, mut d: Div, y: f32, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.state.apps.page(self.tab) else {
            return d;
        };
        let footer = &p.doc["footer"];
        let message = if p.measured {
            race::message(&self.state.race)
        } else {
            text(&p.doc, "message")
        };
        let w = if footer.is_object() {
            d = d.child(control(
                button(
                    334.,
                    y + 12.,
                    104.,
                    32.,
                    text(footer, "label").to_owned(),
                    false,
                ),
                3000,
                cx,
                self.tab,
                p,
                footer,
                false,
            ));
            306.
        } else {
            410.
        };
        d.child(txt(16., y + 28., w, message.to_owned(), 12., SUB))
    }
    pub(super) fn app_page(&self, cx: &mut Context<Self>) -> Div {
        let slot = self.tab;
        let mut root = div().relative().w_full();
        let Some(page) = self.state.apps.page(slot) else {
            return root;
        };
        let mut drafts = self.app_fields.0.borrow_mut();
        drafts.retain(|(i, r, _), _| self.state.apps.page(*i).is_some_and(|app| app.rev == *r));
        let mut top = 16.;
        let mut n = 0;
        let mut groups = list(&page.doc, "sections").to_vec();
        if page.measured {
            race::bind(&self.state, &mut groups)
        }
        for section in groups {
            let mut g = forms::Group::new();
            if !text(&section, "title").is_empty() {
                g = g.title(text(&section, "title").to_owned());
            }
            for r in list(&section, "rows") {
                n += 16;
                let buttons = list(r, "buttons");
                let kind = text(r, "kind");
                let title = text(r, "title").to_owned();
                let hint = text(r, "hint").to_owned();
                let disabled = r["disabled"] == true;
                match kind {
                    "grid" | "tabs" => {
                        let cols = if kind == "tabs" {
                            buttons.len().clamp(1, 4)
                        } else {
                            r["columns"].as_u64().unwrap_or(3).clamp(1, 4) as usize
                        };
                        let width = (488. - (cols - 1) as f32 * 8.) / cols as f32;
                        for (line, chunk) in buttons.chunks(cols).enumerate() {
                            let mut bar = div();
                            for (i, b) in chunk.iter().enumerate() {
                                let item = button(
                                    32. + i as f32 * (width + 8.),
                                    4.,
                                    width,
                                    32.,
                                    text(b, "label").to_owned(),
                                    b["primary"] == true,
                                );
                                bar = bar.child(control(
                                    item,
                                    n + line * cols + i,
                                    cx,
                                    slot,
                                    page,
                                    b,
                                    disabled,
                                ));
                            }
                            g.append(40., bar);
                        }
                        g.append(8., div());
                    }
                    "checkbox" | "switch" => {
                        let on = r["checked"] == true;
                        let hint = thai::wrap(cx, hint.clone(), 438., 12.);
                        let h = forms::height(cx, &hint, 438.)
                            + if hint.is_empty() { 52. } else { 43. };
                        let mark = if kind == "switch" {
                            pages::toggle(451., h / 2. - 10., on, self.still)
                        } else {
                            let mut tick =
                                panel(10., h / 2. - 9., 18., 18., 4., if on { TEAL } else { CARD })
                                    .border_color(rgb(if on { TEAL } else { SUB }));
                            if on {
                                tick = tick.child(icon(8., 8., "\u{e73e}", 12., ON_ACCENT))
                            }
                            tick
                        };
                        let x = if kind == "switch" { 8. } else { 40. };
                        let item = at(24., 0., 504., h)
                            .shape(Part::Chip, 7.)
                            .when(on, |d| d.bg(rgb(TINT)))
                            .hover(|d| d.bg(rgb(TINT)))
                            .child(mark)
                            .child(
                                txt(
                                    x,
                                    if hint.is_empty() { h / 2. } else { 18. },
                                    418.,
                                    title,
                                    13.,
                                    INK,
                                )
                                .when(on, strong),
                            )
                            .child(
                                at(x, 30., 438., (h - 30.).max(1.))
                                    .text_size(px(12.))
                                    .line_height(px(17.))
                                    .text_color(rgb(SUB))
                                    .child(hint),
                            );
                        g.append(h + 5., control(item, n, cx, slot, page, r, disabled));
                    }
                    "input" => {
                        let id = text(r, "id").to_owned();
                        let edit = drafts.entry((slot, page.rev, id)).or_insert_with(|| {
                            input::Edit::named(cx, text(r, "value").to_owned(), false, r["ariaLabel"].as_str().unwrap_or(&title).to_owned())
                        });
                        let y = g.row(cx, title, hint, 235., false);
                        g.child(at(285., y - 16., 235., 32.).child(edit.clone()));
                    }
                    "progress" => {
                        let pct = r["percent"].as_u64().unwrap_or(0).min(100);
                        let y = g.row(cx, title.clone(), hint, 75., false);
                        g.child(txt(463., y, 56., format!("{pct}%"), 12., TEAL));
                        g.append(
                            15.,
                            at(32., 0., 488., 4.).shape(Part::Progress, parts::ROUND).bg(rgb(EDGE))
                                .id(("plugin-progress",n)).role(Role::ProgressIndicator)
                                .aria_label(r["ariaLabel"].as_str().unwrap_or(&title).to_owned())
                                .aria_min_numeric_value(0.).aria_max_numeric_value(100.).aria_numeric_value(pct as f64).child(
                                at(0., 0., 4.88 * pct as f32, 4.)
                                    .shape(Part::Progress, parts::ROUND)
                                    .bg(rgb(TEAL)),
                            ),
                        );
                    }
                    "metric" => {
                        g.append(
                            62.,
                            div()
                                .child(strong(numeric(txt(32., 20., 480., title, 21., TEAL))))
                                .child(txt(32., 44., 482., hint, 12., SUB)),
                        );
                    }
                    _ => {
                        let width = if buttons.len() == 2 { 94. } else { 134. };
                        let y = g.row(cx, title, hint, (width + 8.) * buttons.len() as f32, false);
                        for (i, b) in buttons.iter().enumerate() {
                            let x = 528. - (buttons.len() - i) as f32 * (width + 8.);
                            let item = button(
                                x,
                                y - 15.,
                                width,
                                30.,
                                text(b, "label").to_owned(),
                                b["primary"] == true,
                            );
                            g.child(control(item, n + i, cx, slot, page, b, disabled));
                        }
                    }
                }
            }
            root = g.place(root, &mut top);
        }
        root.h(px(top + 4.))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn doc() -> V {
        json!({"schema":"windroppage/1","route":"inbox","sections":[{"rows":[
 {"kind":"input","id":"note"},{"kind":"checkbox","id":"check","checked":false},
 {"buttons":[{"id":"save","label":"Save"},{"id":"stop","disabled":true,"label":"Stop"}]}]}]})
    }
    #[::core::prelude::v1::test]
    fn isolate_and_revoke() {
        let mut r = Registry::default();
        for owner in ["plugin:one", "plugin:two"] {
            r.mount(owner, "Sample", &doc(), false).unwrap();
        }
        let v = json!({"note":"a".repeat(400),"foreign":"hidden"});
        let (owner, event) = r.dispatch(FIRST, 1, "check", &v).unwrap();
        assert_eq!(owner, "plugin:one");
        assert_eq!(event["checked"], true);
        assert_eq!(text(&event["values"], "note").len(), 200);
        assert!(event["values"]["foreign"].is_null());
        for id in ["stop", "unlisted"] {
            assert!(r.dispatch(FIRST, 1, id, &v).is_err())
        }
        r.remove("plugin:one");
        r.mount("plugin:three", "Sample", &doc(), false).unwrap();
        assert!(r.dispatch(FIRST, 1, "save", &v).is_err());
        assert_eq!(r.find("plugin:two"), Some(FIRST + 1));
        r.retain(&[]);
        assert!(r.items().next().is_none());
    }
    #[::core::prelude::v1::test]
    fn reject_privileged_duplicate_and_unbounded_widgets() {
        let mut d = doc();
        d["footer"] = json!({"id":"other","native":"submit","label":"Button"});
        assert!(validate(&d, false).is_err());
        d["footer"] = json!({"id":"save","label":"Button"});
        assert!(validate(&d, false).is_err());
        d["footer"] = json!({"id":"ok","label":"Button"});
        d["sections"][0]["rows"][1]["hint"] = json!("x".repeat(1025));
        assert!(validate(&d, false).is_err());
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn accessible_names_do_not_extend_page_capabilities() {
    let mut doc=json!({"schema":"windroppage/1","route":"main","sections":[{"rows":[
        {"kind":"switch","id":"enable","ariaLabel":"Enable notifications","title":"Alerts"}
    ]}]});
    assert!(validate(&doc,false).is_ok());
    doc["sections"][0]["rows"][0]["ariaLabel"]=json!("a".repeat(121));
    assert!(validate(&doc,false).is_err());
}
