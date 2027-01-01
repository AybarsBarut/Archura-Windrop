// SPDX-License-Identifier: GPL-2.0-only
//! Settings use a 552px content column. Rows reserve space for their
//! trailing control before wrapping; a section owns exactly one surface.
use super::*;

pub const WIDTH: f32 = 552.;
pub const END: f32 = 520.;
pub const GAP: f32 = 12.;

pub fn grid(n: f32) -> f32 {
    (n / 4.).ceil() * 4.
}
// GPUI treats each CJK punctuation mark as a possible line start. Move a
// short preceding phrase with it and measure the same text that we paint.
const CLOSING: &str = "，。、：；！？）》」』】〕”’»";
fn adjust_break(line: &str, boundary: usize) -> usize {
    let Some((before, after)) = line.split_at_checked(boundary) else { return boundary };
    // If only one or two characters of the next sentence fit, move the
    // entire sentence down rather than splitting its first word.
    if let Some((i, c)) = before.char_indices().rev().take(3).find(|(_, c)| "。！？".contains(*c)) {
        let next = i + c.len_utf8();
        if !line[next..].starts_with(|c| CLOSING.contains(c)) {
            return next;
        }
    }
    if !after.starts_with(|c| CLOSING.contains(c)) { return boundary; }
    for (i, c) in before.char_indices().rev() {
        if !CLOSING.contains(c) && !c.is_whitespace() {
            if let Some((j, sep)) = before[..i].char_indices().rev().take(10)
                .find(|(_, c)| "。；，、 ".contains(*c))
            {
                let next = j + sep.len_utf8();
                if !line[next..].starts_with(|c| CLOSING.contains(c)) {
                    return next;
                }
            }
            return if i == 0 { boundary } else { i };
        }
    }
    boundary
}

pub fn wrap_hint(cx: &App, text: String, width: f32) -> String {
    if thai::needs_wrap(&text) { return thai::wrap(cx, text, width, 12.); }
    if !text.contains(|c| CLOSING.contains(c)) { return text; }
    let mut wrapper = cx.text_system().line_wrapper(font(ui_face()), px(12.));
    let mut out = String::with_capacity(text.len());
    for (i, mut line) in text.split('\n').enumerate() {
        if i > 0 { out.push('\n'); }
        loop {
            let boundary = wrapper.wrap_line(&[LineFragment::Text { text: line }], px(width - 4.), IndentAdjustment::NoIndent)
                .next().map(|b| b.ix);
            let Some(at) = boundary else { break };
            let split = adjust_break(line, at);
            if split == 0 || split >= line.len() || !line.is_char_boundary(split) { break; }
            out.push_str(&line[..split]);
            out.push('\n');
            line = &line[split..];
        }
        out.push_str(line);
    }
    out
}

#[::core::prelude::v1::test]
fn cjk_closing_marks_travel_with_the_preceding_phrase() {
    for (text, tail) in [("离线时，保存在本机。", "。"), ("连接中，稍后重试", "，稍后重试"),
                         ("如遇断流请关闭）。", "）。"), ("如遇断流请关闭）。", "。")] {
        let at = adjust_break(text, text.len() - tail.len());
        assert!(at > 0 && !text[at..].starts_with(|c| CLOSING.contains(c)));
    }
    assert_eq!(adjust_break("普通换行", 6), 6);
    assert_eq!(adjust_break("完成。适用于", "完成。适".len()), "完成。".len());
}

pub fn height(cx: &App, text: &str, width: f32) -> f32 {
    grid(module_fields::wrapped_height(cx, text, width, 12.))
}
pub fn note(x: f32, y: f32, width: f32, h: f32, text: String) -> Div {
    at(x, y, width, h)
        .text_size(px(12. * fonts::arabic_scale(&text)))
        .line_height(px(17.))
        .text_color(rgb(SUB))
        .when(rtl(), |d| d.text_right())
        .child(display_line(text.into()))
}
pub fn rule(x: f32, y: f32) -> Div {
    at(x, y, END - x, 1.).bg(rgb(EDGE)).opacity(0.72)
}
pub fn surface(y: f32, h: f32) -> Div {
    panel(16., y, 520., h, 8., CARD)
}
pub struct Group {
    body: Div,
    pub height: f32,
}
impl Group {
    pub fn new() -> Self {
        Self {
            body: div(),
            height: 0.,
        }
    }
    pub fn title(mut self, title: String) -> Self {
        self.body = self
            .body
            .child(strong(txt(32., 24., 488., title, 14., INK)));
        self.height = 40.;
        self
    }
    pub fn append(&mut self, h: f32, content: impl IntoElement) {
        let body = std::mem::replace(&mut self.body, div());
        self.body = body.child(at(0., self.height, WIDTH, h).child(content));
        self.height += h;
    }
    // The parent and its dependent controls always share their background.
    pub fn row(
        &mut self,
        cx: &App,
        title: String,
        hint: String,
        control: f32,
        nested: bool,
    ) -> f32 {
        let x = if nested { 56. } else { 32. };
        let w = END - x - control - 16.;
        let hint = wrap_hint(cx, hint, w);
        let detail = height(cx, &hint, w);
        let h = if hint.is_empty() { 52. } else { 48. + detail };
        let mut row = div().when(self.height > 40., |d| d.child(rule(x, 0.)));
        let name = txt(
            x,
            if hint.is_empty() { h / 2. } else { 22. },
            w,
            title,
            13.,
            if nested { SUB } else { INK },
        );
        row = row.child(name);
        if !hint.is_empty() {
            row = row.child(note(x, 34., w, detail, hint));
        }
        let middle = self.height + h / 2.;
        self.append(h, row);
        middle
    }
    pub fn child(&mut self, el: impl IntoElement) {
        let d = std::mem::replace(&mut self.body, div());
        self.body = d.child(el);
    }
    pub fn choice(
        &mut self,
        title: String,
        hint: String,
        on: bool,
        disabled: bool,
        id: usize,
        ctx: &mut Context<Ui>,
        select: impl Fn(&mut Ui, &mut Window, &mut Context<Ui>) + 'static,
    ) {
        let detail = height(ctx, &hint, 444.);
        let h = 40. + detail;
        let body = at(24., 0., 504., h)
            .shape(Part::Chip, 6.)
            .when(on, |d| d.bg(rgb(TINT)))
            .when(!on && !disabled, |d| d.hover(|s| s.bg(rgb(BG))))
            .child(icon(
                20.,
                18.,
                if on { "\u{eccb}" } else { "\u{ecca}" },
                16.,
                if on { TEAL } else { SUB },
            ))
            .child(txt(40., 18., 448., title, 13., INK).when(on, strong))
            .child(note(40., 30., 444., detail, hint));
        if disabled {
            self.append(h + 4., body.opacity(0.62));
        } else {
            self.append(h + 4., press(body, id, ctx, select));
        }
    }
    /// A choice with a picture beside its text. `more` spans the full row and
    /// is meant for the selected choice only.
    pub fn picture_choice(
        &mut self,
        title: String,
        hint: String,
        more: String,
        on: bool,
        enabled: bool,
        mode: &str,
        id: usize,
        ctx: &mut Context<Ui>,
        select: impl Fn(&mut Ui, &mut Window, &mut Context<Ui>) + 'static,
    ) {
        const TEXT: f32 = 218.;
        const FULL: f32 = 448.;
        let hint = wrap_hint(ctx, hint, TEXT);
        let detail = height(ctx, &hint, TEXT);
        let picture = mode_picture::height(mode);
        let main = (36. + detail).max(picture + 12.);
        let more = wrap_hint(ctx, more, FULL);
        let extra = if more.is_empty() { 0. } else { height(ctx, &more, FULL) + 4. };
        let h = grid(main + extra + 4.);
        let body = at(24., 0., 504., h)
            .shape(Part::Chip, 6.)
            .when(on, |d| d.bg(rgb(TINT)))
            .when(!on && enabled, |d| d.hover(|s| s.bg(rgb(BG))))
            .child(icon(
                20.,
                18.,
                if on { "\u{eccb}" } else { "\u{ecca}" },
                16.,
                if on { TEAL } else { SUB },
            ))
            .child(txt(40., 18., TEXT, title, 13., if enabled { INK } else { SUB }).when(on, strong))
            .child(note(40., 30., TEXT, detail, hint))
            .child(mode_picture::picture(
                504. - 12. - mode_picture::WIDTH,
                (main - picture) / 2.,
                mode,
            ).when(!enabled, |d| d.opacity(0.45)))
            .when(extra > 0., |d| d.child(note(40., main, FULL, extra, more)));
        if enabled {
            self.append(h + 4., press(body, id, ctx, select));
        } else {
            self.append(h + 4., body);
        }
    }
    pub fn place(self, root: Div, top: &mut f32) -> Div {
        let y = *top;
        *top += self.height + GAP;
        root.child(surface(y, self.height))
            .child(at(0., y, WIDTH, self.height).child(self.body))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn row_extents_round_up_to_the_next_grid_line() {
        for n in [0., 17., 34., 51., 68., 139.] {
            assert!(grid(n) >= n && grid(n) < n + 4.);
            assert_eq!(grid(n) % 4., 0.);
        }
    }
}
