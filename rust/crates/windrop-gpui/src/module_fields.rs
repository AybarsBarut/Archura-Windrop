// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use input::Edit;
use windrop_core::l10n::L;
use serde_json::{Value, json};
use std::{collections::BTreeMap, rc::Rc};

// Plugin hints often contain long URLs or non-Latin text. Allocate the
// measured number of lines before positioning the next absolute control.
pub(super) fn wrapped_height(cx: &App, text: &str, width: f32, size: f32) -> f32 {
    if text.is_empty() {
        return 0.;
    }
    let mut wrapper = cx
        .text_system()
        .line_wrapper(font(ui_face()), px(size * fonts::arabic_scale(text)));
    let lines = text
        .split('\n')
        .map(|line| {
            1 + wrapper
                .wrap_line(&[LineFragment::Text { text: line }], px(width - 4.), IndentAdjustment::NoIndent)
                .count()
        })
        .sum::<usize>();
    lines as f32 * (size + 5.)
}

fn paragraph(y: f32, width: f32, height: f32, value: String, size: f32, color: u32) -> Div {
    at(14., y, width, height)
        .when(rtl(), |d| d.text_right())
        .text_size(px(size * fonts::arabic_scale(&value)))
        .line_height(px(size + 5.))
        .text_color(rgb(color))
        .child(display_line(value.into()))
}

type Key = (String, String);
#[derive(Clone)]
struct Field {
    saved: String,
    editor: Option<Entity<Edit>>,
    listener: Option<Rc<Subscription>>,
}
#[derive(Clone, Default)]
pub struct Fields {
    items: BTreeMap<Key, Field>,
    pub open: Option<Key>,
    /// Where each installed module came from, read once per refresh from the marker
    /// the store writes at install (`{reviewed, source}`), as the reference does.
    trust: BTreeMap<String, (bool, String)>,
}
/// `PluginInstaller.SourceFile` beside the manifest: `{"source":…,"reviewed":…}`.
/// A module installed by hand has none, which the reference reads as unverified
/// (`SettingsWindow.Store.cs` `InstalledSource`).
fn installed_source(directory: &std::path::Path) -> (bool, String) {
    std::fs::read_to_string(
        directory.join(windrop_core::plugin_installer::PluginInstaller::SOURCE_FILE),
    )
    .ok()
    .and_then(|body| serde_json::from_str::<Value>(&body).ok())
    .map_or((false, String::new()), |v| {
        (v["reviewed"] == true, text(&v, "source"))
    })
}
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
impl Ui {
    pub fn install_fields(&mut self, mut installed: Value, cx: &mut Context<Self>) {
        let mut fields = Fields::default();
        // The plugin root the runtime uses is `AppPaths::discover()` (that is what
        // `CoreRuntime::open_desktop` builds), so the marker can be read here
        // without going through the backend.
        let root = windrop_core::persistence::AppPaths::discover()
            .ok()
            .map(|paths| paths.plugins);
        for plugin in installed["plugins"].as_array_mut().into_iter().flatten() {
            let id = text(plugin, "id");
            if let Some(root) = &root {
                fields
                    .trust
                    .insert(id.clone(), installed_source(&root.join(&id)));
            }
            for row in plugin["settings"].as_array_mut().into_iter().flatten() {
                let key = (id.clone(), text(row, "key"));
                let saved = text(row, "value");
                row["value"] = Value::Null;
                let editor = if matches!(row["type"].as_str(), Some("secret" | "text" | "number")) {
                    let e = Edit::named(cx, saved.clone(), row["type"] == "secret", text(row,"label"));
                    e.update(cx, |v, _| {
                        v.limit = row["maxLength"].as_u64().map(|n| n as usize)
                    });
                    Some(e)
                } else {
                    None
                };
                fields.items.insert(
                    key,
                    Field {
                        saved,
                        editor,
                        listener: None,
                    },
                );
            }
        }
        self.prefs.shop.fields = fields;
        self.prefs.installed = installed;
    }
    pub fn bind_fields(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        for (key, field) in &mut self.prefs.shop.fields.items {
            if field.listener.is_some() {
                continue;
            }
            let Some(editor) = &field.editor else {
                continue;
            };
            let Some(focus) = editor.read(cx).focus.clone() else {
                continue;
            };
            let key = key.clone();
            field.listener = Some(Rc::new(
                cx.on_blur(&focus, w, move |s, _, cx| s.flush_field(&key, cx)),
            ));
        }
    }
    pub fn flush_fields(&mut self, cx: &mut Context<Self>) {
        let keys = self
            .prefs
            .shop
            .fields
            .items
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for k in keys {
            self.flush_field(&k, cx)
        }
    }
    /// The manifest row for a setting, as the backend listed it.
    fn setting(&self, key: &Key) -> Option<&Value> {
        rows(&self.prefs.installed["plugins"])
            .iter()
            .find(|p| p["id"] == key.0)
            .and_then(|p| rows(&p["settings"]).iter().find(|v| v["key"] == key.1))
    }
    fn flush_field(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(f) = self.prefs.shop.fields.items.get(key) else {
            return;
        };
        let Some(editor) = f.editor.clone() else { return };
        let saved = f.saved.clone();
        let mut value = editor.read(cx).text.clone();
        // The reference saves the trimmed text box (`var text = box.Text.Trim()`);
        // a secret box is taken exactly as typed (LostFocus in
        // `SettingsWindow.Store.cs`).
        if matches!(
            self.setting(key).and_then(|s| s["type"].as_str()),
            Some("text" | "number")
        ) {
            value = value.trim().to_owned();
        }
        if value != saved {
            self.put_option(key.clone(), value, cx)
        }
    }
    fn put_option(&mut self, key: Key, mut value: String, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        let Some(field) = self.prefs.shop.fields.items.get_mut(&key) else {
            return;
        };
        let Some(spec) = rows(&self.prefs.installed["plugins"])
            .iter()
            .find(|p| p["id"] == key.0)
            .and_then(|p| rows(&p["settings"]).iter().find(|v| v["key"] == key.1))
        else {
            return;
        };
        if spec["type"] == "number" {
            let n = value.trim().parse::<f64>().ok().filter(|n| {
                n.is_finite()
                    && spec["min"].as_f64().is_none_or(|min| *n >= min)
                    && spec["max"].as_f64().is_none_or(|max| *n <= max)
            });
            value = n.map_or_else(|| field.saved.clone(), |v| v.to_string());
            if let Some(editor) = &field.editor {
                editor.update(cx, |e, cx| {
                    e.reset(value.clone());
                    cx.notify()
                });
            }
        }
        if value == field.saved {
            return;
        }
        let before = std::mem::replace(&mut field.saved, value.clone());
        let (tx, rx) = tokio::sync::oneshot::channel();
        l.send(live::Action::Request(
            "save_plugin_setting",
            json!({"id":key.0,"key":key.1,"value":value}),
            tx,
        ));
        cx.spawn(async move |weak, cx| {
            let outcome = rx
                .await
                .unwrap_or_else(|_| Err(L::t("err.backgroundStopped")));
            if let Err(error) = outcome {
                let _ = weak.update(cx, |s, cx| {
                    if let Some(field) = s
                        .prefs
                        .shop
                        .fields
                        .items
                        .get_mut(&key)
                        .filter(|f| f.saved == value)
                    {
                        field.saved = before.clone();
                        if let Some(editor) = &field.editor {
                            editor.update(cx, |e, cx| {
                                if e.text == value {
                                    e.reset(before);
                                    cx.notify()
                                }
                            });
                        }
                    }
                    s.prefs.message = error;
                    cx.notify()
                });
            }
        })
        .detach();
        cx.notify()
    }
    pub fn option_card(
        &self,
        i: usize,
        plugin: &Value,
        top: f32,
        protocol: bool,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let id = text(plugin, "id");
        let name = text(plugin, "name");
        let fields = &self.prefs.shop.fields;
        let base = 300000 + i * 2048;
        // The reference tags every module with where it came from (`SourceBadges`):
        // 第三方, then 已审核 / 来源：… · 未审核 / 未审核, read from the marker the
        // store writes at install.
        let (reviewed, source) = if protocol {
            fields.trust.get(&id).cloned().unwrap_or_default()
        } else {
            (false, String::new())
        };
        let badges: Vec<String> = if protocol {
            let origin = if reviewed {
                L::t("store.reviewed")
            } else if !source.is_empty() && source != windrop_core::store::StoreCatalog::OFFICIAL {
                L::f("store.fromSource", &[&source])
            } else {
                L::t("store.notReviewed")
            };
            vec![L::t("store.thirdParty"), origin]
        } else {
            Vec::new()
        };
        let badges_w = badges
            .iter()
            .map(|b| plugin_views::text_width(b, 11.).ceil() + 22.)
            .sum::<f32>();
        let title = if protocol {
            name.clone()
        } else {
            L::f("store.settingsOf", &[&name])
        };
        let title_w = (415. - badges_w).max(96.);
        let mut d = div()
            .absolute()
            .left(px(16.))
            .top(px(top))
            .w(px(520.))
            .bg(material::surface(CARD))
            .border_1()
            .border_color(rgb(EDGE))
            .shape(Part::Card, skin::card_radius(11.))
            .child(strong(txt(14., 22., title_w, title, 13., INK)));
        let mut bx = 22. + title_w;
        for badge in &badges {
            let (tag, width) = plugin_views::chip(bx, 12., badge, 11., INK, TINT);
            d = d.child(tag);
            bx += width + 8.;
        }
        let mut y = 42.;
        if protocol {
            let plugin_id = id.clone();
            let enabled = plugin["enabled"] == true;
            d = d.child(accessibility::toggle(click(
                pages::toggle(466., 12., enabled,self.still),
                base,
                cx,
                move |s, _, cx| {
                    s.perform(
                        "plugin_enabled",
                        json!({"id":plugin_id,"enabled":!enabled}),
                        cx,
                    )
                },
            ), text(plugin,"name"), enabled));
            if !text(plugin, "description").is_empty() {
                let description = text(plugin, "description");
                let description = thai::wrap(cx, description, 436., 12.);
                let height = wrapped_height(cx, &description, 436., 12.);
                d = d.child(paragraph(34., 436., height, description, 12., SUB));
                y += height + 5.;
            }
            if !reviewed {
                // What the reference tells the user about a module windrop has not
                // checked, before its settings are trusted (`store.unverified`).
                let warning = L::t("store.unverified");
                let warning = thai::wrap(cx, warning, 436., 12.);
                let height = wrapped_height(cx, &warning, 436., 12.);
                d = d.child(paragraph(y - 6., 436., height, warning, 12., SUB));
                y += height + 5.;
            }
        }
        for (j, spec) in rows(&plugin["settings"]).iter().enumerate() {
            let key = (id.clone(), text(spec, "key"));
            let Some(f) = fields.items.get(&key) else {
                continue;
            };
            let token = base + 1 + j * 80;
            let hint = text(spec, "description");
            let label_width = match spec["type"].as_str() {
                Some("folder") => 228.,
                Some("switch") => 440.,
                Some("number") => 382.,
                Some("choice") => 298.,
                _ => 280.,
            };
            let label = thai::wrap(cx, text(spec, "label"), label_width, 13.);
            let hint = thai::wrap(cx, hint, label_width, 12.);
            let h = wrapped_height(cx, &label, label_width, 13.);
            let sub = wrapped_height(cx, &hint, label_width, 12.);
            let content = (h + sub).max(if hint.is_empty() { 32. } else { 38. });
            let start = y;
            let top = start + (content - h - sub) / 2.;
            d = d.child(paragraph(top, label_width, h, label, 13., INK));
            if !hint.is_empty() {
                d = d.child(paragraph(top + h, label_width, sub, hint, 12., SUB));
            }
            y = start + (content - 32.) / 2.;
            let mut extra = 0.;
            match spec["type"].as_str() {
                Some("switch") => {
                    let on = f.saved == "true";
                    d = d.child(accessibility::toggle(click(
                        pages::toggle(466., y + 6., on,self.still),
                        token,
                        cx,
                        move |s, _, cx| s.put_option(key.clone(), (!on).to_string(), cx),
                    ), text(spec,"label"), on));
                }
                Some("folder") => {
                    let max = spec["maxLength"].as_u64().map(|n| n as usize);
                    d = d
                        .child(panel(248., y, 184., 32., 6., BG).child(txt(
                            9.,
                            16.,
                            166.,
                            f.saved.clone(),
                            12.,
                            INK,
                        )))
                        .child(click(
                            button(440., y, 64., 32., L::t("store.pickFolder"), false),
                            token,
                            cx,
                            move |_, w, cx| {
                                let key = key.clone();
                                pick_path(w, cx, rfd::AsyncFileDialog::new(), true, move |s, folder, cx| {
                                    let picked = folder.to_string_lossy().into_owned();
                                    // A folder longer than the setting allows is
                                    // dropped, as the reference does
                                    // (`dialog.FolderName.Length <= s.MaxLength`).
                                    if max.is_none_or(|max| picked.chars().count() <= max) {
                                        s.put_option(key, picked, cx);
                                    }
                                });
                            },
                        ));
                }
                Some("choice") => {
                    let entries = rows(&spec["choices"]);
                    let label = entries
                        .iter()
                        .find(|e| e["value"] == f.saved)
                        .map_or_else(|| f.saved.clone(), |e| text(e, "label"));
                    let open = fields.open.as_ref() == Some(&key);
                    let k = key.clone();
                    d = d.child(click(
                        panel(324., y, 180., 32., 6., BG)
                            .child(txt(10., 16., 140., label, 12., INK))
                            .child(icon(164., 16., "\u{e70d}", 9., SUB)),
                        token,
                        cx,
                        move |s, _, _| {
                            s.prefs.shop.fields.open = (!open).then(|| k.clone());
                        },
                    ));
                    if open {
                        for (index, opt) in entries.iter().enumerate() {
                            let k = key.clone();
                            let val = text(opt, "value");
                            let bg = if val == f.saved { TINT } else { BG };
                            d = d.child(click(
                                panel(324., y + 35. + extra, 180., 29., 4., bg).child(txt(
                                    10.,
                                    14.,
                                    154.,
                                    text(opt, "label"),
                                    12.,
                                    INK,
                                )),
                                token + 1 + index,
                                cx,
                                move |s, _, cx| {
                                    s.prefs.shop.fields.open = None;
                                    s.put_option(k.clone(), val.clone(), cx);
                                },
                            ));
                            extra += 30.;
                        }
                    }
                }
                _ => {
                    if let Some(edit) = &f.editor {
                        let width = if spec["type"] == "number" { 96. } else { 202. };
                        let handle = edit.read(cx).focus.clone().unwrap();
                        d = d.child(
                            at(504. - width, y, width, 32.)
                                .child(edit.clone())
                                .on_mouse_down_out(move |_, w, cx| {
                                    if handle.is_focused(w) {
                                        w.blur(cx)
                                    }
                                })
                                .on_key_down(|e, w, cx| {
                                    if e.keystroke.key == "enter" {
                                        w.blur(cx)
                                    }
                                }),
                        );
                    }
                }
            }
            y = start + content + if sub == 0. { 11. } else { 12. };
            y += extra;
        }
        (d.h(px(y + 5.)), y + 5.)
    }
}
