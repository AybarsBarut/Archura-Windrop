// SPDX-License-Identifier: GPL-2.0-only
use super::*;

fn claim(dir: &std::path::Path) -> bool {
    std::fs::create_dir_all(dir).is_ok() &&
        std::fs::File::create_new(dir.join("github-star.seen")).is_ok()
}

#[derive(Clone)]
pub(super) enum Prompt {
    Waiting,
    Preview,
    Showing(Instant),
    Finished,
}

impl Prompt {
    pub(super) fn new(preview: bool) -> Self {
        if preview { Self::Preview } else { Self::Waiting }
    }
}

fn slide_x(width: f32, progress: f32) -> f32 {
    -width + (width + 16.) * progress
}

impl Ui {
    pub(super) fn star_prompt(&mut self, root: Div, width: f32, height: f32, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.page != Main || self.nav.tab.is_some() || !self.state.error.is_empty()
            || !self.state.link_notice.is_empty() || self.quick_popup.is_some() {
            return root;
        }
        let t = match self.star {
            Prompt::Waiting if !self.demo && self.state.transfer_succeeded => {
                // Claim once per Windows user, even if multiple panels see this event.
                self.star = Prompt::Finished;
                if !AppPaths::data_dir().is_ok_and(|dir| claim(&dir)) { return root; }
                self.star = Prompt::Showing(Instant::now());
                0.
            }
            Prompt::Showing(start) => motion::ease(start.elapsed().as_secs_f32() / 0.32),
            Prompt::Preview => 1.,
            _ => return root,
        };
        let t = if self.still { 1. } else { t };
        if t < 1. { w.request_animation_frame(); }
        let card_w = (width - 32.).min(444.);
        let top = height - if skin::layout().header == skin::HeaderPosition::Bottom { 150. } else { 110. };
        let title = L::t("star.title");
        let action = L::t("star.action");
        // The animation always enters from the physical left; mirror only its contents.
        let mut card = panel(0., top, card_w, 92., 13., CARD)
            .restyle(Part::Popup).shadow(motion::popup_shadow(t)).occlude();
        card = from_start(card, if rtl() { width - card_w - slide_x(card_w, t) } else { slide_x(card_w, t) });
        let medal = at(16., 22., 46., 46.).rounded_full().bg(gpui::rgba(0xf6b83d24))
            .child(icon(23., 23., "\u{e735}", 23., 0xe69a12));
        let close = click(at(card_w - 39., 6., 30., 30.).shape(Part::Chip, 7.)
            .hover(|v| v.bg(rgb(TINT))).child(icon(15., 15., "\u{e711}", 10., SUB)),
            96522, cx, |s, _, _| s.star = Prompt::Finished).aria_label(L::t("send.close"));
        let open = click(at(72., 44., card_w - 82., 32.).shape(Part::Button, 7.)
            .hover(|v| v.bg(rgb(TINT)))
            .child(strong(txt(6., 16., card_w - 116., action.clone(), 12., TEAL)))
            .child(icon(card_w - 96., 16., "\u{e8a7}", 12., TEAL)),
            96521, cx, |s, _, cx| {
                s.star = Prompt::Finished;
                cx.open_url(about::REPO);
            }).aria_label(action);
        root.child(card.child(medal)
            .child(strong(txt(78., 28., card_w - 118., title, 14., INK)))
            .child(open).child(close))
    }
}

#[cfg(test)]
mod tests {
    use super::{claim, slide_x};
    use windrop_core::history::TransferRecord;

    #[test]
    fn star_slides_in_from_left_and_only_one_window_can_claim() {
        assert_eq!(slide_x(392., 0.), -392.);
        assert_eq!(slide_x(392., 1.), 16.);
        let dir = std::env::temp_dir().join(format!("windrop-star-{}", TransferRecord::default().id));
        assert!(claim(&dir));
        assert!(!claim(&dir));
        std::fs::remove_file(dir.join("github-star.seen")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
