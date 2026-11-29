//! Pieces shared by the whole Editor.
use super::super::{
    theme::{self, Theme, hex, hexa, px},
    widgets::{self, icon},
};
use super::{Editor, Slide};
use gpui::{prelude::*, *};
use std::rc::Rc;
use std::time::Duration;

/// The label that appears when the mouse rests on a control.
pub struct Hint {
    text: SharedString,
    th: Theme,
}

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(380.))
            .px(px(9.))
            .py(px(6.))
            .rounded(px(9.))
            .bg(self.th.menu)
            .border_1()
            .border_color(self.th.ghost_border)
            .text_color(self.th.text)
            .font_family(theme::sans())
            .text_size(px(12.))
            .child(self.text.clone())
    }
}

pub fn hint(
    th: &Theme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (text, th) = (text.into(), *th);
    move |_, cx| {
        let text = text.clone();
        cx.new(|_| Hint { text, th }).into()
    }
}

/// White over dark, black over light: the design's translucent greys.
pub fn veil(th: &Theme, alpha: f32) -> Hsla {
    hexa(if th.light { 0x000000 } else { 0xFFFFFF }, alpha)
}

/// The sunken background of groups and fields.
pub fn sunk(th: &Theme, alpha: f32) -> Hsla {
    if th.light {
        hexa(0x1C1C18, alpha * 0.25)
    } else {
        hexa(0x000000, alpha)
    }
}

/// Text a little softer than the main one (#E4E4E0).
pub fn soft(th: &Theme) -> Hsla {
    hex(if th.light { 0x1E1E1C } else { 0xE4E4E0 })
}

/// Secondary titles (#CFCFCB).
pub fn pale(th: &Theme) -> Hsla {
    hex(if th.light { 0x2E2E2B } else { 0xCFCFCB })
}

/// Transparent, with the hue of the theme so hovers do not flash.
pub fn none() -> Hsla {
    gpui::transparent_black()
}

pub fn panel(th: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(20.))
        .bg(th.card)
        .border_1()
        .border_color(th.card_border)
}

/// Bordered button.
pub fn ghost(th: &Theme, id: impl Into<ElementId>, height: f32, round: f32) -> Stateful<Div> {
    let hover = th.ghost_hover;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(height))
        .rounded(px(round))
        .bg(th.ghost_bg)
        .border_1()
        .border_color(th.ghost_border)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(soft(th))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

/// Orange button.
pub fn cta(th: &Theme, id: impl Into<ElementId>, height: f32, round: f32) -> Stateful<Div> {
    let hover = hex(0xFF6E2E);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .h(px(height))
        .rounded(px(round))
        .bg(th.accent)
        .text_color(th.on_accent)
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

/// Button that is only an icon.
pub fn tool(
    th: &Theme,
    id: impl Into<ElementId>,
    side: f32,
    round: f32,
    name: &str,
    size: f32,
    enabled: bool,
) -> Stateful<Div> {
    let hover = th.nav_on;
    let color = if enabled { th.secondary } else { th.faint };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(side))
        .h(px(side))
        .rounded(px(round))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
        .child(icon(name, size, color))
}

/// A bordered button that stays orange while it is on.
pub fn toggle(th: &Theme, id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    ghost(th, id, 34., 11.).px(px(12.)).map(|d| {
        if on {
            d.bg(th.accent_soft)
                .border_color(hexa(theme::ACCENT, 0.45))
                .text_color(th.accent_text)
        } else {
            d.text_color(th.secondary)
        }
    })
}

pub fn link(th: &Theme, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let hover = th.text;
    div()
        .id(id)
        .flex_none()
        .text_size(px(12.))
        .text_color(th.muted)
        .underline()
        .cursor_pointer()
        .hover(move |s| s.text_color(hover))
        .child(text.into())
}

pub fn mono(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    widgets::mono_text(text, size, color)
}

pub fn note(th: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(relative(1.5))
        .text_color(th.muted)
        .child(text.into())
}

/// Keycap. `on_accent` is the one inside an orange button.
pub fn key(th: &Theme, text: impl Into<SharedString>, on_accent: bool) -> Div {
    let (bg, border, color) = if on_accent {
        (hexa(0x0A0A0A, 0.14), hexa(0x0A0A0A, 0.2), th.on_accent)
    } else {
        (th.ghost_bg, th.cap_border, th.text)
    };
    div()
        .flex_none()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(bg)
        .border_1()
        .when(!on_accent, |d| d.border_b_2())
        .border_color(border)
        .font_family(theme::mono())
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(11.))
        .text_color(color)
        .whitespace_nowrap()
        .child(text.into())
}

pub fn badge(th: &Theme, name: &str, side: f32, round: f32, size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(side))
        .h(px(side))
        .rounded(px(round))
        .bg(th.accent_soft)
        .border_1()
        .border_color(th.accent_edge)
        .child(icon(name, size, th.accent))
}

pub fn shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hexa(0x000000, 0.55),
        offset: point(px(0.), px(24.)),
        blur_radius: px(60.),
        spread_radius: px(-20.),
    }]
}

pub fn popup(th: &Theme, width: f32) -> Div {
    div()
        .absolute()
        .flex()
        .flex_col()
        .w(px(width))
        .rounded(px(16.))
        .bg(th.menu)
        .border_1()
        .border_color(th.ghost_border)
        .shadow(shadow())
        .occlude()
}

pub fn menu_item(th: &Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    let hover = th.nav_on;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .gap(px(12.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(11.))
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

/// The little rectangle that draws a proportion.
pub fn shape(th: &Theme, w: u32, h: u32, side: f32, on: bool) -> Div {
    let k = side / w.max(h) as f32;
    div()
        .flex_none()
        .w(px(w as f32 * k))
        .h(px(h as f32 * k))
        .rounded(px(3.))
        .border_1()
        .border_color(if on { th.accent } else { th.muted })
        .when(on, |d| d.bg(hexa(theme::ACCENT, 0.12)))
}

/// Records where an element was drawn.
pub fn measure(area: &super::Area) -> impl IntoElement {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| ())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// How long an indicator takes to reach its option.
pub const SLIDE: Duration = Duration::from_millis(450);

type Pick = Rc<dyn Fn(&mut Editor, usize, &mut Context<Editor>)>;

pub struct Segments {
    pub id: &'static str,
    pub labels: Vec<SharedString>,
    pub on: usize,
    pub height: f32,
    pub mono: bool,
    pub pad: f32,
    pub text: f32,
}

impl Segments {
    pub fn new(id: &'static str, labels: Vec<SharedString>, on: usize) -> Self {
        Self {
            id,
            labels,
            on,
            height: 30.,
            mono: false,
            pad: 3.,
            text: 12.,
        }
    }
}

impl Editor {
    /// Where the indicator of a group comes from and where it goes.
    pub(super) fn slide(&mut self, id: SharedString, on: usize) -> Slide {
        let slide = self.slides.entry(id).or_insert(Slide {
            from: on,
            to: on,
            generation: 0,
        });
        if slide.to != on {
            *slide = Slide {
                from: slide.to,
                to: on,
                generation: slide.generation + 1,
            };
        }
        *slide
    }

    /// A group of exclusive options with an indicator that slides between them.
    pub(super) fn segments(
        &mut self,
        group: Segments,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Editor, usize, &mut Context<Editor>) + 'static,
    ) -> Div {
        let th = self.th;
        let pick: Pick = Rc::new(pick);
        let id = SharedString::from(group.id);
        let slide = self.slide(id.clone(), group.on);
        let count = group.labels.len().max(1) as f32;
        let indicator = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(relative(1. / count))
            .rounded(px(if group.pad > 3. { 10. } else { 8. }))
            .bg(th.chip_on);
        let indicator = if slide.from == slide.to {
            indicator
                .left(relative(slide.to as f32 / count))
                .into_any_element()
        } else {
            indicator
                .with_animation(
                    ElementId::NamedInteger(id.clone(), slide.generation as u64),
                    Animation::new(SLIDE).with_easing(widgets::ease_out),
                    move |d, at| {
                        let (a, b) = (slide.from as f32, slide.to as f32);
                        d.left(relative((a + (b - a) * at) / count))
                    },
                )
                .into_any_element()
        };
        let mut row = div().relative().flex().w_full().child(indicator);
        for (i, label) in group.labels.into_iter().enumerate() {
            let on = i == group.on;
            let pick = pick.clone();
            row = row.child(
                div()
                    .id(ElementId::NamedInteger(
                        SharedString::from(format!("{id}-item")),
                        i as u64,
                    ))
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .justify_center()
                    .h(px(group.height))
                    .whitespace_nowrap()
                    .text_size(px(group.text))
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(group.mono, |d| d.font_family(theme::mono()))
                    .text_color(if on { th.chip_on_text } else { th.secondary })
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        pick(this, i, cx);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .p(px(group.pad))
            .rounded(px(if group.pad > 3. { 13. } else { 11. }))
            .bg(sunk(&th, 0.35))
            .border_1()
            .border_color(th.field_border)
            .child(row)
    }
}
