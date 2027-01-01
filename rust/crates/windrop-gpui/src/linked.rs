// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use live::Action;
use nearby::field;
use windrop_core::linked_devices::{Book, Entry, Group, available, discoverable};
use serde_json::{Value, json};

#[derive(Clone, Default)]
pub(super) struct Panel {
    page: PageMode,
    pending: Vec<String>,
    selected: Vec<Value>,
}
#[derive(Clone, Default)]
enum PageMode {
    #[default]
    Closed,
    Home,
    Edit {
        draft: Group,
        merged: Vec<String>,
        name: Entity<input::Edit>,
        revision: u64,
    },
    Send(String, Option<Vec<String>>),
    Remove(String),
}
impl Panel {
    pub(super) fn home(&mut self) {
        self.page = PageMode::Home;
    }
    pub(super) fn open(&self) -> bool {
        !matches!(self.page, PageMode::Closed)
    }
    pub(super) fn close(&mut self) {
        self.pending.clear();
        self.selected.clear();
        self.page = PageMode::Closed;
    }
    fn draft(&mut self) -> &mut Group {
        let PageMode::Edit { draft, .. } = &mut self.page else {
            unreachable!()
        };
        draft
    }
}
fn raw_source<'a>(card: &Value, peers: &'a [Value]) -> Option<&'a Value> {
    peers.iter().find(|p| {
        discoverable(p) && p["id"] == card["id"] && p["protocol"] == card["protocol"]
            && p["generation"] == card["generation"]
    })
}

pub(super) fn is_group_drop(book: &Book, peers: &[Value], ids: &[String]) -> bool {
    ids.iter().any(|id| id.starts_with("group:") ||
        peers.iter().any(|p| p["id"] == *id && book.owner(p).is_some()))
}

fn linked_action(mut commands: Vec<Value>, paths: &[String]) -> Option<Action> {
    if commands.is_empty() || paths.is_empty() {
        return None;
    }
    for args in &mut commands {
        args["files"] = json!(paths);
    }
    Some(if commands.len() == 1 {
        Action::Transfer("send_to_devices", commands.pop()?)
    } else {
        Action::LinkedBatch(commands)
    })
}

pub(super) fn check_batch(book: &Book, peers: &[Value], commands: &[Value]) -> bool {
    let mut groups = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    !commands.is_empty()
        && commands.iter().all(|cmd| {
            let guard = &cmd["linkGuard"];
            let Some(p) = peers
                .iter()
                .find(|p| p["id"] == cmd["deviceIds"][0] && available(p))
            else {
                return false;
            };
            guard["revision"] == book.revision
                && guard["generation"] == p["generation"]
                && guard["protocol"] == p["protocol"]
                && ids.insert(field(p, "id"))
                && book.owner(p).is_none_or(|g| groups.insert(&g.id))
        })
}
fn route_status(e: &Entry, p: Option<&Value>, peers: &[Value]) -> (&'static str, bool) {
    // A similar peer can prompt confirmation, but never resolves a session entry.
    if p.is_none() && e.protocol == "airdrop" && e.stable.is_empty()
        && !peers.iter().any(|peer| e.suggests(peer))
    {
        return ("link.offline", true);
    }
    let key = match p {
        None if e.stable.is_empty() => "link.confirm",
        None => "link.offline",
        Some(v) if v["presence"] == "offline" => "link.offline",
        Some(v) if v["unsupported"] == true => "link.blocked",
        Some(v) if !available(v) => "link.busy",
        Some(v) if v["presence"] == "unknown" => "link.unknown",
        _ => "link.online",
    };
    (key, false)
}

fn rediscovery_hint() -> Div {
    div()
        .flex_none()
        .w_full()
        .px(px(8.))
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(rgb(INK))
        .child(L::t("link.rediscover"))
}
pub(super) fn cards(book: &Book, peers: &[Value], ignored: &[String]) -> Vec<Value> {
    let mut cards = vec![];
    let mut seen = std::collections::HashSet::new();
    for p in peers {
        // Never collapse an incoming request, including one attached to a real peer.
        if p["forAsk"] == true || !p["ask"].is_null() || p["busy"] == true && p["stale"] == true {
            cards.push(p.clone());
            continue;
        }
        // Keep stale rows for cancellation and receive controls only.
        if p["stale"] == true
            && book.groups.iter().flat_map(|g| &g.entries).any(|e| {
                e.protocol == field(p, "protocol")
                    && ((!e.session.is_empty() && e.session == field(p, "generation"))
                        || (!e.stable.is_empty() && e.stable == field(p, "stableKey")))
            })
        {
            continue;
        }
        let Some(group) = book.owner(p) else {
            let mut raw = (*p).clone();
            let hits = book.suggestions(p, peers);
            if !hits.is_empty() && !ignored.iter().any(|x| p["generation"] == *x) {
                raw["protocolLabel"] = json!(format!(
                    "{} · {}",
                    L::t("link.restore"),
                    field(p, "protocolLabel")
                ));
                raw["suggested"] = json!(true);
            }
            cards.push(raw);
            continue;
        };
        if !seen.insert(&group.id) {
            continue;
        }
        let members: Vec<_> = group
            .entries
            .iter()
            .filter_map(|e| e.resolve(peers))
            .filter(|v| v["ask"].is_null() && v["presence"] != "offline")
            .collect();
        if members.is_empty() {
            continue;
        }
        let main = members
            .iter()
            .copied()
            .find(|v| v["busy"] == true || !field(v, "status").is_empty())
            .unwrap_or(members[0]);
        let mut card = (*main).clone();
        card["rawId"] = main["id"].clone();
        card["id"] = json!(format!("group:{}", group.id));
        card["group"] = json!(group.id);
        card["name"] = json!(group.name);
        card["unsupported"] = json!(false);
        card["isDefault"] = json!(false);
        let count = members
            .iter()
            .filter(|v| v["presence"] != "unknown")
            .count();
        card["routeLabels"] = json!(members.iter().map(|p|field(p,"protocolLabel")).collect::<Vec<_>>());
        card["onlineCount"] = json!(format!("{}/{}",count,group.entries.len()));
        card["protocolLabel"] = json!(format!(
            "{}/{} · {}",
            count,
            group.entries.len(),
            members
                .iter()
                .map(|v| field(v, "protocolLabel"))
                .collect::<Vec<_>>()
                .join(" · ")
        ));
        if !field(main, "status").is_empty() {
            card["status"] = json!(format!(
                "{} · {}",
                field(main, "protocolLabel"),
                field(main, "status")
            ))
        }
        cards.push(card);
    }
    cards
}
fn row(text: String, accent: bool) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(34.))
        .flex()
        .items_center()
        .px(px(8.))
        .shape(Part::Chip, 6.)
        .when(accent, |d| d.bg(rgb(TINT)))
        .hover(|d| d.bg(rgb(TINT)))
        .child(
            label(text, 12., INK)
                .when(accent, |d| d.font_weight(FontWeight::SEMIBOLD))
                .min_w_0()
                .truncate(),
        )
}
fn description(p: &Value) -> String {
    let id = field(p, "id");
    let suffix = id
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!(
        "{} · {} · {} · …{}",
        field(p, "protocolLabel"),
        field(p, "name"),
        field(p, "model"),
        suffix
    )
}
impl Ui {
    /// A floating-window drop can contain several cards. Resolve every group
    /// before dispatch, so closing the picker cannot partially send the batch.
    pub(super) fn float_links(&mut self, ids: &[String], items: Vec<String>) {
        self.links_ui.close();
        for id in ids {
            if let Some(group) = id.strip_prefix("group:") {
                if !self.state.links.groups.iter().any(|g| g.id == group
                    && g.entries.iter().any(|e| e.resolve(&self.state.raw_peers).is_some_and(available))) {
                    self.stage_failed_drop(items);
                    return;
                }
                if !self.links_ui.pending.iter().any(|s| s == group) {
                    self.links_ui.pending.push(group.into());
                }
            } else if let Some(p) = self
                .state
                .raw_peers
                .iter()
                .find(|p| p["id"] == *id && available(p) && self.state.links.owner(p).is_none())
            {
                self.links_ui.selected.push(p.clone())
            } else {
                self.stage_failed_drop(items);
                return;
            }
        }
        if let Some(group) = self.links_ui.pending.pop() {
            self.link_send(group, (!items.is_empty()).then_some(items));
        }
    }
    fn stage_failed_drop(&mut self, items: Vec<String>) {
        self.links_ui.close();
        if !items.is_empty() {
            self.stage_files(items);
        }
        self.links_ui.home();
    }
    pub(super) fn link_send(&mut self, id: String, files: Option<Vec<String>>) {
        self.links_ui.page = PageMode::Send(id, files)
    }
    pub(super) fn link_from(&mut self, p: &Value, cx: &mut Context<Self>) {
        let Some(p) = raw_source(p, &self.state.raw_peers) else { return };
        if let Some(g) = self.state.links.owner(p) {
            let id = g.id.clone();
            self.edit_group(&id, cx);
            return;
        }
        let mut g = Group::new(field(p, "name").into());
        if discoverable(p) {
            g.entries.push(Entry::capture(p))
        }
        self.start_edit(g, cx)
    }
    fn start_edit(&mut self, g: Group, cx: &mut Context<Self>) {
        let name = input::Edit::named(cx, g.name.clone(), false, L::t("link.groupName"));
        self.links_ui.page = PageMode::Edit {
            draft: g,
            name,
            merged: vec![],
            revision: self.state.links.revision,
        }
    }
    pub(super) fn edit_group(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(g) = self.state.links.groups.iter().find(|g| g.id == id).cloned() {
            self.start_edit(g, cx)
        }
    }
    fn save_links(&mut self, b: Book) {
        if b.valid() {
            self.dispatch(Action::Links(b));
            self.links_ui.close()
        }
    }
    fn linked_transfer(&mut self, p: &Value, files: Option<Vec<String>>) {
        self.links_ui.selected.push(p.clone());
        if let Some(next) = self.links_ui.pending.pop() {
            self.link_send(next, files);
            return;
        }
        let commands: Vec<_> = self.links_ui.selected.iter().map(|peer|
            json!({"deviceIds":[peer["id"]],"linkGuard":{"protocol":peer["protocol"],"generation":peer["generation"],"revision":self.state.links.revision}})
        ).collect();
        self.links_ui.close();
        let paths = files.as_deref().unwrap_or(&self.state.files);
        if paths.is_empty() {
            let Some(l) = self.live.clone() else { return };
            std::thread::spawn(move || {
                if let Some(paths) = rfd::FileDialog::new().pick_files() {
                    let paths: Vec<_> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    if let Some(action) = linked_action(commands, &paths) {
                        l.send(action);
                    }
                }
            });
        } else if let Some(action) = linked_action(commands, paths) {
            self.dispatch(action);
        }
    }
    pub(super) fn links_overlay(&self, root: Div, w: f32, h: f32, cx: &mut Context<Self>) -> Div {
        if !self.links_ui.open() {
            return root;
        }
        let width = (w - 20.).min(410.).max(180.);
        let height = (h - 20.).min(480.).max(130.);
        let peers = &self.state.raw_peers;
        let book = &self.state.links;
        let mut title = L::t("link.manage");
        let mut body = div()
            .id("link-list")
            .flex()
            .flex_col()
            .gap(px(4.))
            .size_full()
            .overflow_y_scroll();
        let mut n = 120000usize;
        macro_rules! add {
            ($el:expr,$cb:expr) => {{
                n += 1;
                body = body.child(click($el, n, cx, $cb));
            }};
        }
        match &self.links_ui.page {
            PageMode::Closed => return root,
            PageMode::Home => {
                add!(
                    row(
                        format!(
                            "{}  {}",
                            if book.mute_suggestions { "○" } else { "✓" },
                            L::t("link.suggest")
                        ),
                        true
                    ),
                    |s, _, _| {
                        let mut b = s.state.links.clone();
                        b.mute_suggestions = !b.mute_suggestions;
                        s.save_links(b)
                    }
                );
                for g in &book.groups {
                    let id = g.id.clone();
                    add!(
                        row(format!("{}   ·   {}   ›", g.name, g.entries.len()), false),
                        move |s, _, cx| s.edit_group(&id, cx)
                    );
                }
                body = body.child(row(L::t("link.add"), true));
                for p in peers
                    .iter()
                    .filter(|p| discoverable(p) && book.owner(p).is_none())
                {
                    let peer = p.clone();
                    add!(row(description(p), false), move |s, _, cx| s
                        .link_from(&peer, cx));
                }
            }
            PageMode::Remove(id) => {
                let id = id.clone();
                add!(row(L::t("link.removeAll"), true), move |s, _, _| {
                    let mut b = s.state.links.clone();
                    b.groups.retain(|g| g.id != id);
                    s.save_links(b)
                });
            }
            PageMode::Send(id, files) => {
                if let Some(g) = book.groups.iter().find(|g| g.id == *id) {
                    title = g.name.clone();
                    let best = g.recommended(peers);
                    body = body.child(row(
                        L::t(if best == Some(0) {
                            "link.choose"
                        } else {
                            "link.unavailable"
                        }),
                        false,
                    ));
                    for (i, e) in g.entries.iter().enumerate() {
                        let p = e.resolve(peers);
                        let (status, explain) = route_status(e, p, peers);
                        let text = format!(
                            "{}. {} · {} {}",
                            i + 1,
                            e.label,
                            L::t(status),
                            if best == Some(i) {
                                L::t("link.best")
                            } else {
                                String::new()
                            }
                        );
                        if let Some(p) = p.filter(|p| available(p)) {
                            let peer = p.clone();
                            let files = files.clone();
                            add!(
                                row(
                                    format!("{}  ›  {}", text, L::t("link.send")),
                                    best == Some(i)
                                ),
                                move |s, _, _| s.linked_transfer(&peer, files.clone())
                            );
                        } else {
                            body = body.child(row(text, false).opacity(0.55))
                        }
                        if explain {
                            body = body.child(rediscovery_hint());
                        }
                    }
                    let group = id.clone();
                    add!(row(L::t("link.manage"), false), move |s, _, cx| s
                        .edit_group(&group, cx));
                }
            }
            PageMode::Edit {
                draft: g,
                name,
                merged,
                revision,
            } => {
                let existing = book.groups.iter().any(|x| x.id == g.id);
                if !existing && let Some(p) = g.entries.first().and_then(|e| e.resolve(peers)) {
                    let hits = book.suggestions(p, peers);
                    if !hits.is_empty() && !self.state.ignored_links.iter().any(|x| p["generation"] == *x) {
                        body = body.child(row(description(p), false));
                        for (i, j) in hits {
                            let entry = Entry::capture(p);
                            let mut b = book.clone();
                            b.groups[i].entries[j] = entry;
                            add!(
                                row(
                                    format!(
                                        "{} → {} · #{}",
                                        L::t("link.restore"),
                                        b.groups[i].name,
                                        j + 1
                                    ),
                                    true
                                ),
                                move |s, _, _| s.save_links(b.clone())
                            );
                        }
                        let generation = field(p, "generation").to_owned();
                        add!(row(L::t("link.ignore"), false), move |s, _, _| {
                            s.state.ignore_link(&generation);
                            s.state.devices = cards(&s.state.links, &s.state.raw_peers, &s.state.ignored_links);
                            s.dispatch(Action::IgnoreLink(generation.clone()));
                            s.links_ui.close()
                        });
                    }
                }
                body = body.child(div().w_full().h(px(34.)).flex_none().child(name.clone()));
                body = body.child(row(L::t("link.priority"), false));
                for (i, e) in g.entries.iter().enumerate() {
                    let p = e.resolve(peers);
                    let (status, explain) = route_status(e, p, peers);
                    let text = format!("{}. {} · {} · {}", i + 1, e.label, L::t(status), e.name);
                    let mut line = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(34.))
                        .gap(px(3.));
                    n += 1;
                    let raw = p.cloned();
                    line = line.child(click(
                        row(text, i == 0).w(px(width - 114.)),
                        n,
                        cx,
                        move |s, _, _| {
                            if let Some(p) = &raw {
                                s.plugin_peer = Some((
                                    field(p, "protocol").into(),
                                    field(p, "id").into(),
                                    32.,
                                    70.,
                                ));
                                s.links_ui.close()
                            }
                        },
                    ));
                    n += 1;
                    line = line.child(click(
                        row("↑".into(), false).w(px(34.)),
                        n,
                        cx,
                        move |s, _, _| {
                            if i > 0 {
                                s.links_ui.draft().entries.swap(i, i - 1)
                            }
                        },
                    ));
                    n += 1;
                    line = line.child(click(
                        row("×".into(), false).w(px(34.)),
                        n,
                        cx,
                        move |s, _, _| {
                            s.links_ui.draft().entries.remove(i);
                        },
                    ));
                    body = body.child(line);
                    if explain {
                        body = body.child(rediscovery_hint());
                    }
                }
                let mut b = book.clone();
                let mut group = (*g).clone();
                group.name = name.read(cx).text.trim().to_owned();
                b.groups.retain(|x| x.id != g.id && !merged.contains(&x.id));
                if group.entries.len() >= 2 {
                    b.groups.push(group)
                }
                if (existing || g.entries.len() >= 2) && *revision == book.revision && b.valid() {
                    let name = name.clone();
                    let gid = g.id.clone();
                    add!(
                        row(
                            L::t(if g.entries.len() < 2 {
                                "link.removeAll"
                            } else {
                                "link.save"
                            }),
                            true
                        ),
                        move |s, _, cx| {
                            let mut b = b.clone();
                            if let Some(group) = b.groups.iter_mut().find(|x| x.id == gid) {
                                group.name = name.read(cx).text.trim().to_owned()
                            }
                            s.save_links(b)
                        }
                    );
                }
                body = body.child(row(L::t("link.add"), false));
                for p in peers.iter().filter(|p| {
                    discoverable(p)
                        && book.owner(p).is_none()
                        && !g.entries.iter().any(|e| e.matches(p))
                }) {
                    let entry = Entry::capture(p);
                    add!(
                        row(format!("＋ {}", description(p)), false),
                        move |s, _, _| s.links_ui.draft().entries.push(entry.clone())
                    );
                }
                for other in book
                    .groups
                    .iter()
                    .filter(|x| x.id != g.id && !merged.contains(&x.id))
                {
                    let other = other.clone();
                    add!(
                        row(format!("{}  {}", L::t("link.merge"), other.name), false),
                        move |s, _, _| {
                            if let PageMode::Edit { draft, merged, .. } = &mut s.links_ui.page {
                                merged.push(other.id.clone());
                                draft.entries.extend(other.entries.clone())
                            }
                        }
                    );
                }
                if existing {
                    let id = g.id.clone();
                    add!(row(L::t("link.unlink"), false), move |s, _, _| s
                        .links_ui
                        .page =
                        PageMode::Remove(id.clone()));
                }
            }
        }
        let popup = panel(
            (w - width) / 2.,
            (h - height) / 2.,
            width,
            height,
            12.,
            CARD,
        )
        .occlude()
        .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
        .child(strong(txt(16., 23., width - 66., title, 14., INK)))
        .child(click(
            at(width - 44., 6., 34., 34.).child(txt(10., 16., 23., "×", 18., SUB)),
            119999,
            cx,
            |s, _, _| s.links_ui.close(),
        ))
        .child(at(12., 46., width - 24., height - 58.).child(body));
        root.child(
            div()
                .absolute()
                .size_full()
                .occlude()
                .bg(rgba(0x00000038))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.links_ui.close();
                        cx.notify()
                    }),
                ),
        )
        .child(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::{Book, Entry, Group, cards, check_batch, json};
    #[test]
    fn linked_suggestions_use_raw_peer_and_share_ignore_by_generation() {
        let mut peer = json!({"protocol":"airdrop","protocolLabel":"AirDrop","id":"p","name":"Phone","generation":"old"});
        let mut group = Group::new("My phone".into());
        group.entries.push(Entry::capture(&peer));
        peer["generation"] = json!("new");
        let peers = vec![peer];
        let book = Book { groups: vec![group], ..Default::default() };
        let card = &cards(&book, &peers, &[])[0];
        assert_eq!(card["suggested"], true);
        let source = super::raw_source(card, &peers).unwrap();
        assert_eq!(Entry::capture(source).label, "AirDrop");
        let mut snapshot = super::live::Snapshot::default();
        snapshot.ignore_link("new");
        assert_eq!(cards(&book, &peers, &snapshot.ignored_links), peers);
        let mut fresh = peers.clone();
        fresh[0]["generation"] = json!("next");
        assert!(super::raw_source(card, &fresh).is_none());
        assert_eq!(cards(&book, &fresh, &snapshot.ignored_links)[0]["suggested"], true);
    }

    #[test]
    fn linked_float_busy_raw_id_stays_in_group_dispatch() {
        let peer = json!({"protocol":"airdrop","id":"p","generation":"now","busy":true});
        let mut group = Group::new("Phone".into());
        group.entries.push(Entry::capture(&peer));
        let book = Book { groups: vec![group], ..Default::default() };
        assert!(super::is_group_drop(&book, &[peer], &["p".into()]));
        assert!(super::is_group_drop(&book, &[], &["group:x".into(),"missing".into()]));
        assert!(!super::is_group_drop(&book, &[], &["other".into()]));
    }

    #[test]
    fn linked_airdrop_offline_until_confirmation_candidate_appears() {
        let mut peer = json!({"protocol":"airdrop","name":"Phone","generation":"a"});
        let entry = Entry::capture(&peer);
        assert_eq!(super::route_status(&entry, Some(&peer), &[]), ("link.online", false));
        peer["stale"] = json!(true);
        let peers = std::slice::from_ref(&peer);
        assert_eq!(super::route_status(&entry, entry.resolve(peers), peers), ("link.offline", true));
        peer["stale"] = json!(false);
        peer["generation"] = json!("b");
        let peers = std::slice::from_ref(&peer);
        assert!(entry.resolve(peers).is_none());
        assert_eq!(super::route_status(&entry, None, peers), ("link.confirm", false));
        let stable = Entry::capture(&json!({"protocol":"localsend","stableKey":"pin"}));
        assert_eq!(super::route_status(&stable, None, peers), ("link.offline", false));
    }
    #[test]
    fn linked_picker_never_dispatches_empty_batches() {
        let commands = vec![json!({"deviceIds":["a"]}), json!({"deviceIds":["b"]})];
        assert!(super::linked_action(commands.clone(), &[]).is_none());
        let Some(super::Action::LinkedBatch(batch)) =
            super::linked_action(commands, &["photo.jpg".into()]) else { panic!() };
        assert_eq!(batch.len(), 2);
        assert!(batch.iter().all(|x| x["files"] == json!(["photo.jpg"])));
        assert_eq!(batch[1]["deviceIds"][0], "b");
    }
    #[test]
    fn linked_batch_rejects_duplicates_and_stale_selection() {
        let mut peers:Vec<_>=(0..3).map(|i|json!({"generation":format!("g{i}"),"id":format!("p{i}"),"name":"Same","protocol":format!("proto{i}")})).collect();
        let mut group = Group::new("Tablet".into());
        group.entries = peers[..2].iter().map(Entry::capture).collect();
        let mut book = Book {
            groups: vec![group],
            ..Default::default()
        };
        let command = |i| json!({"deviceIds":[format!("p{i}")],"linkGuard":{"generation":format!("g{i}"),"protocol":format!("proto{i}"),"revision":0}});
        assert!(!check_batch(&book, &peers, &[command(0), command(1)]));
        assert!(!check_batch(&book, &peers, &[command(0), command(0)]));
        let cmds = [command(0), command(2)];
        assert!(check_batch(&book, &peers, &cmds));
        for (k, v) in [
            ("presence", json!("offline")),
            ("busy", json!(true)),
            ("unsupported", json!(true)),
            ("stale", json!(true)),
            ("generation", json!("other")),
        ] {
            let mut changed = peers.clone();
            changed[0][k] = v;
            assert!(!check_batch(&book, &changed, &cmds));
        }
        book.revision += 1;
        assert!(!check_batch(&book, &peers, &cmds));
    }
    #[test]
    fn linked_cards_keep_requests_and_active_transfer_separate() {
        let mut peers:Vec<_>=(0..4).map(|i|json!({"generation":format!("g{i}"),"id":format!("p{i}"),"name":"Same","protocol":format!("proto{i}")})).collect();
        let mut group = Group::new("Tablet".into());
        group.entries = peers[..3].iter().map(Entry::capture).collect();
        let mut book = Book {
            groups: vec![group],
            ..Default::default()
        };
        peers[1]["busy"] = json!(true);
        peers[2]["ask"] = json!({"id":"request"});
        for _ in 0..2 {
            let out = cards(&book, &peers, &[]);
            assert_eq!(out.len(), 3);
            assert_eq!(out[0]["rawId"], "p1");
            assert_eq!(out[1], peers[2]);
            assert_eq!(out[2], peers[3]);
            book.groups[0].entries.swap(0, 2);
        }
    }
}
