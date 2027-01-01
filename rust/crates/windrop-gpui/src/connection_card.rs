// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::l10n::L;

impl Ui {
    pub(super) fn connection_card(&self, cx: &mut Context<Self>) -> forms::Group {
        let view = &self.state.app_links;
        let on = view.enabled;
        let mut card = forms::Group::new();
        let title = L::t("linkApps.title");
        let hint = if view.failed {
            "linkApps.failed"
        } else if !on {
            "linkApps.off"
        } else if view.apps.is_empty() {
            "linkApps.empty"
        } else {
            "linkApps.hint"
        };
        let mid = card.row(cx, title.clone(), L::t(hint), 48., false);
        card.child(accessibility::toggle(
            click(
                pages::toggle(482., mid - 10., on, self.still),
                98300,
                cx,
                move |s, _, cx| {
                    if s.demo {
                        s.state.app_links.enabled = !on;
                    } else {
                        s.dispatch(live::Action::AppLink(None, !on));
                    }
                    cx.notify();
                },
            ),
            title,
            on,
        ));
        if !on {
            return card;
        }
        for (i, (path, choice)) in view.apps.iter().enumerate() {
            let enabled = *choice == Some(true);
            let key = 98301 + 2 * i;
            let name = std::path::Path::new(path)
                .file_stem()
                .and_then(|p| p.to_str())
                .unwrap_or(path);
            let status = L::t(match choice {
                None => "linkApps.pending",
                Some(true) => "linkApps.on",
                Some(false) => "linkApps.paused",
            });
            let mark = if enabled { TEAL } else { SUB };
            let who = path.clone();
            let forget = path.clone();
            let caption = L::t("linkApps.forget");
            let full = path.clone();
            let glyph = at(32., 16., 32., 32.)
                .shape(Part::Chip, 8.)
                .bg(rgb(if enabled { TINT } else { BG }))
                .child(icon(16., 16., "\u{e71d}", 16., mark));
            let toggle = accessibility::toggle(
                click(
                    pages::toggle(436., 22., enabled, self.still),
                    key,
                    cx,
                    move |s, _, cx| {
                        if s.demo {
                            if let Some(app) =
                                s.state.app_links.apps.iter_mut().find(|(p, _)| p == &who)
                            {
                                app.1 = Some(!enabled);
                            }
                        } else {
                            s.dispatch(live::Action::AppLink(Some(who.clone()), !enabled));
                        }
                        cx.notify();
                    },
                ),
                format!("{name} · {status} · {path}"),
                enabled,
            );
            let remove = click(
                at(488., 16., 32., 32.).child(icon(16., 16., "\u{e711}", 12., SUB)),
                key + 1,
                cx,
                move |s, _, cx| {
                    if s.demo {
                        s.state.app_links.apps.retain(|(p, _)| p != &forget);
                    } else {
                        s.dispatch(live::Action::ForgetApp(forget.clone()));
                    }
                    cx.notify();
                },
            )
            .aria_label(format!("{caption} · {name}"))
            .tooltip(move |_, cx| cx.new(|_| plugin_views::BarTip(caption.clone())).into());
            card.append(
                64.,
                div()
                    .child(forms::rule(32., 0.))
                    .child(glyph)
                    .child(strong(txt(76., 22., 240., name.to_owned(), 13., INK)))
                    .child(
                        txt(76., 43., 348., path.clone(), 11., SUB)
                            .id(("app-path", i))
                            .tooltip(move |_, cx| {
                                cx.new(|_| plugin_views::BarTip(full.clone())).into()
                            }),
                    )
                    .child(center(374., 22., 96., status, 11., mark))
                    .child(toggle)
                    .child(remove),
            );
        }
        card
    }
}
