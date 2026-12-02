//! The preview: picture, framing and playback controls.
use super::super::{
    theme::{self, hex, hexa, px},
    widgets::icon,
};
use super::parts::*;
use super::{Drag, Editor, Menu, Open};
use crate::editor::{
    clip::Clip,
    compose::View,
    model::{self, Bars, CROP_ZOOMS, Fit, Lane, RATIOS},
};
use gpui::{prelude::*, *};

const SPEEDS: [(f64, &str); 3] = [(0.5, "0,5×"), (1., "1×"), (2., "2×")];

/// Name of the clip's own shape: "16:9", "64:27"…
pub(super) fn original_key(open: &Open) -> String {
    let (w, h) = open.size();
    let (mut a, mut b) = (w, h);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    format!("{}:{}", w / a.max(1), h / a.max(1))
}

pub(super) fn ratio_key(open: &Open, i: usize) -> String {
    match i {
        0 => original_key(open),
        _ => RATIOS[i].key.into(),
    }
}

pub(super) fn ratio_name(open: &Open, i: usize) -> &'static str {
    if i == 0 && original_key(open) != "16:9" {
        "Original"
    } else {
        RATIOS[i].name
    }
}

pub(super) fn ratio_size(open: &Open, i: usize) -> (u32, u32) {
    match i {
        0 => open.size(),
        _ => (RATIOS[i].w, RATIOS[i].h),
    }
}

impl Editor {
    /// Shape of the picture on screen.
    fn frame_shape(&self, open: &Open, medium: &Clip) -> (u32, u32) {
        let output = open.framing.changed() && (open.framing.fit != Fit::Crop || self.fullscreen);
        if output {
            ratio_size(open, open.framing.ratio)
        } else if self.fullscreen {
            open.size()
        } else {
            (medium.recorded.w, medium.recorded.h)
        }
    }

    /// How to draw the picture and at which size, in pixels of the screen.
    pub(super) fn view(&self, open: &Open, medium: &Clip, t: f64) -> Option<(View, (u32, u32))> {
        let area = self.frame_area.get().size;
        if area.width <= gpui::px(1.) {
            return None;
        }
        let source = (medium.recorded.w, medium.recorded.h);
        let (w, h) = self.frame_shape(open, medium);
        let width = (f64::from(area.width) * self.scale).clamp(16., 1920.);
        let size = (
            (width / 2.).round() as u32 * 2,
            ((width * f64::from(h) / f64::from(w) / 2.).round() as u32 * 2).clamp(16, 2160),
        );
        let cropping = open.framing.changed() && open.framing.fit == Fit::Crop && !self.fullscreen;
        let mut view = if cropping {
            View::plain(0.)
        } else {
            View::on_canvas(&open.framing, source, size)
        };
        view.ground = 5. / 255.;
        view.black = open.doc.edit.black_at(t);
        Some((view, size))
    }

    pub(super) fn preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.th;
        let full = self.fullscreen;
        let heading = (!full).then(|| self.preview_heading(cx));
        let controls = self.controls(cx);
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        let t = self.preview_t();
        let medium = open.medium(t);
        let (w, h) = self.frame_shape(open, medium);
        let aspect = w as f32 / h as f32;
        let picture = open
            .video_at(t)
            .and(self.shown.as_ref())
            .filter(|(shot, _)| shot.path == medium.path)
            .map(|(_, image)| image.clone());
        let area = self.frame_area.clone();
        let round = if full { px(0.) } else { px(12.) };
        let stage = self.stage_area.clone();
        let space = stage.get().size;
        // El cuadro cabe entero en el espacio disponible.
        let (sw, sh) = (f32::from(space.width), f32::from(space.height));
        let fw = sw.min(sh * aspect).max(1.);
        let frame = div()
            .id("ed-frame")
            .relative()
            .flex_none()
            .w(gpui::px(fw))
            .h(gpui::px(fw / aspect))
            .rounded(round)
            .overflow_hidden()
            .bg(hex(0x050505))
            .child(
                canvas(
                    move |bounds, _, _| area.set(bounds),
                    move |bounds, _, window, _| {
                        if let Some(image) = picture {
                            let _ =
                                window.paint_image(bounds, Corners::all(round), image, 0, false);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.toggle_fullscreen(window, cx);
                }
            }))
            .when_some(self.crop_frame(open, medium, fw, aspect, cx), |d, crop| {
                d.child(crop)
            })
            .child(self.labels(open, t));
        let entity = cx.entity();
        let space = div()
            .relative()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if stage.get().size != bounds.size {
                            stage.set(bounds);
                            let scale = f64::from(window.scale_factor());
                            // El tamaño cambió: se vuelve a dibujar con el nuevo.
                            let entity = entity.clone();
                            cx.defer(move |cx| {
                                entity.update(cx, |this, cx| {
                                    this.scale = scale;
                                    cx.notify();
                                });
                            });
                        }
                    },
                    |_, _, _, _| (),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(frame);
        if full {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .px(px(16.))
                .py(px(8.))
                .text_color(hex(0xE2E2DE))
                .child(space)
                .child(controls.bg(th.menu).rounded(px(12.)).px(px(12.)).py(px(8.)))
                .into_any_element();
        }
        panel(&th)
            .flex_1()
            .min_w(px(0.))
            .p(px(12.))
            .children(heading)
            .child(space)
            .child(controls.px(px(6.)).pt(px(12.)).pb(px(2.)))
            .into_any_element()
    }

    fn labels(&self, open: &Open, _: f64) -> Div {
        let th = self.th;
        let t = open.doc.t;
        let chip = || {
            div()
                .flex_none()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(9.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .bg(hexa(0x040404, 0.72))
                .text_color(hex(0xD6D6D2))
        };
        let black = open.video_at(t).is_none();
        let hole = black
            && model::gaps(&open.doc.edit.video)
                .iter()
                .any(|g| t >= g.a && t < g.b);
        div()
            .absolute()
            .top(px(12.))
            .left(px(12.))
            .flex()
            .gap(px(6.))
            .when(black && !hole, |d| {
                d.child(chip().child("Fuera del rango que se exporta"))
            })
            .when(hole, |d| {
                d.child(chip().child("Hueco: aquí el video exportado se ve en negro"))
            })
            .when(self.frame_saved.is_some(), |d| {
                d.child(
                    chip()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .bg(hex(0xF2F2EE))
                        .text_color(th.on_accent)
                        .child(icon("check", 13., hex(0x0A0A0B)))
                        .child("Fotograma guardado como PNG"),
                )
            })
            .when_some(self.solo, |d, i| {
                d.child(chip().bg(th.accent).text_color(th.on_accent).child(format!(
                    "Escuchando solo: {}",
                    open.doc.lane_name(Lane::Audio(i))
                )))
            })
    }

    fn crop_frame(
        &self,
        open: &Open,
        medium: &Clip,
        width: f32,
        aspect: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.fullscreen || !open.framing.changed() || open.framing.fit != Fit::Crop {
            return None;
        }
        let (x, y, w, h) = open
            .framing
            .crop_box((medium.recorded.w, medium.recorded.h));
        let height = width / aspect;
        let (x, w) = (x as f32 * width, w as f32 * width);
        let (y, h) = (y as f32 * height, h as f32 * height);
        let p = gpui::px;
        let shade = || div().absolute().bg(hexa(0x040404, 0.68));
        let line = || div().absolute().bg(hexa(0xECECE8, 0.22));
        let third = |n: f32| relative(n / 3.);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(shade().top_0().left_0().w_full().h(p(y)))
                .child(shade().top(p(y + h)).left_0().w_full().bottom_0())
                .child(shade().top(p(y)).left_0().w(p(x)).h(p(h)))
                .child(shade().top(p(y)).left(p(x + w)).right_0().h(p(h)))
                .child(
                    div()
                        .id("ed-crop")
                        .absolute()
                        .left(p(x))
                        .top(p(y))
                        .w(p(w))
                        .h(p(h))
                        .border_2()
                        .border_color(hex(0xF2F2EE))
                        .rounded(px(4.))
                        .cursor(CursorStyle::ClosedHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, _| {
                                if let Some(open) = &this.open {
                                    this.drag = Some(Drag::Crop {
                                        from: event.position,
                                        pan: open.framing.pan,
                                    });
                                }
                            }),
                        )
                        .child(line().left(third(1.)).top_0().bottom_0().w(px(1.)))
                        .child(line().left(third(2.)).top_0().bottom_0().w(px(1.)))
                        .child(line().top(third(1.)).left_0().right_0().h(px(1.)))
                        .child(line().top(third(2.)).left_0().right_0().h(px(1.)))
                        .child(
                            div()
                                .absolute()
                                .bottom(px(10.))
                                .left_0()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .px(px(9.))
                                        .py(px(4.))
                                        .rounded(px(8.))
                                        .bg(hexa(0x040404, 0.8))
                                        .text_size(px(11.))
                                        .text_color(hex(0xE2E2DE))
                                        .whitespace_nowrap()
                                        .child(format!(
                                            "{} · arrastra para encuadrar",
                                            RATIOS[open.framing.ratio].key
                                        )),
                                ),
                        ),
                ),
        )
    }

    fn preview_heading(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let framing = open.framing;
        let (w, h) = ratio_size(open, framing.ratio);
        let label = ratio_key(open, framing.ratio);
        let dims = open.out_dims();
        let ratio = div()
            .relative()
            .flex_none()
            .child(
                ghost(&th, "ed-ratio", 34., 11.)
                    .pl(px(11.))
                    .pr(px(10.))
                    .gap(px(9.))
                    .child(shape(&th, w, h, 16., false))
                    .child("Proporción")
                    .child(mono(label, 12., th.text).font_weight(FontWeight::SEMIBOLD))
                    .child(icon("chev", 14., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = (this.menu != Some(Menu::Ratio)).then_some(Menu::Ratio);
                        cx.notify();
                    })),
            )
            .when(self.menu == Some(Menu::Ratio), |d| {
                d.child(deferred(self.ratio_menu(cx)).with_priority(2))
            });
        let mut row = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(2.))
            .pb(px(10.))
            .child(ratio);
        if framing.changed() {
            let mut fit = Segments::new(
                "ed-fit",
                vec!["Recortar".into(), "Completo".into(), "Estirar".into()],
                match framing.fit {
                    Fit::Crop => 0,
                    Fit::Whole => 1,
                    Fit::Stretch => 2,
                },
            );
            fit.height = 28.;
            row = row.child(
                self.segments(fit, cx, |this, i, _| {
                    if let Some(open) = &mut this.open {
                        open.framing.fit = match i {
                            0 => Fit::Crop,
                            1 => Fit::Whole,
                            _ => Fit::Stretch,
                        };
                    }
                })
                .w(px(276.)),
            );
            if framing.fit == Fit::Crop {
                let zoom = |this: &mut Self, step: isize| {
                    if let Some(open) = &mut this.open {
                        let at = CROP_ZOOMS
                            .iter()
                            .position(|z| *z == open.framing.zoom)
                            .unwrap_or(0);
                        let to = at.saturating_add_signed(step).min(CROP_ZOOMS.len() - 1);
                        open.framing.zoom = CROP_ZOOMS[to];
                    }
                };
                row = row
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(2.))
                            .p(px(3.))
                            .rounded(px(11.))
                            .bg(sunk(&th, 0.35))
                            .border_1()
                            .border_color(th.field_border)
                            .child(
                                tool(&th, "ed-crop-out", 28., 8., "zoom_out", 15., true)
                                    .tooltip(hint(&th, "Alejar el encuadre"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        zoom(this, -1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                mono(format!("{}%", (framing.zoom * 100.).round()), 12., th.text)
                                    .w(px(44.))
                                    .text_center(),
                            )
                            .child(
                                tool(&th, "ed-crop-in", 28., 8., "zoom_in", 15., true)
                                    .tooltip(hint(&th, "Acercar el encuadre"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        zoom(this, 1);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        ghost(&th, "ed-center", 34., 11.)
                            .px(px(12.))
                            .child("Centrar")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(open) = &mut this.open {
                                    open.framing.pan = (0.5, 0.5);
                                }
                                cx.notify();
                            })),
                    );
            } else if framing.fit == Fit::Whole {
                let mut bars = Segments::new(
                    "ed-bars",
                    vec!["Negro".into(), "Desenfocado".into()],
                    usize::from(framing.bars == Bars::Blur),
                );
                bars.height = 28.;
                row = row.child(
                    self.segments(bars, cx, |this, i, _| {
                        if let Some(open) = &mut this.open {
                            open.framing.bars = if i == 0 { Bars::Black } else { Bars::Blur };
                        }
                    })
                    .w(px(210.)),
                );
            }
        }
        row.child(div().flex_1())
            .child(mono(format!("Salida {dims}"), 12., th.muted).whitespace_nowrap())
    }

    fn ratio_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let th = self.th;
        let rows: Vec<_> = self
            .open
            .iter()
            .flat_map(|open| {
                (0..RATIOS.len()).map(move |i| {
                    let on = open.framing.ratio == i;
                    let (w, h) = ratio_size(open, i);
                    let name = ratio_name(open, i);
                    let suffix = if i == 0 && name != "Original" {
                        " (original)"
                    } else {
                        ""
                    };
                    (
                        i,
                        on,
                        shape(&th, w, h, 26., on),
                        ratio_key(open, i),
                        format!("· {name}{suffix}"),
                    )
                })
            })
            .map(|(i, on, drawn, key, name)| {
                menu_item(&th, ("ed-ratio-item", i))
                    .px(px(10.))
                    .py(px(9.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(34.))
                            .h(px(34.))
                            .child(drawn),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(5.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(mono(key, 13., th.text))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(th.muted)
                                    .child(RATIOS[i].usage),
                            ),
                    )
                    .when(on, |d| d.child(icon("check", 16., th.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(open) = &mut this.open {
                            open.framing.pick(i);
                        }
                        this.menu = None;
                        cx.notify();
                    }))
            })
            .collect();
        popup(&th, 340.)
            .id("ed-ratio-menu")
            .top(px(42.))
            .left_0()
            .p(px(6.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss(Menu::Ratio, cx)))
            .children(rows)
    }

    fn controls(&mut self, cx: &mut Context<Self>) -> Div {
        // A pantalla completa los controles van sobre negro en ambos temas.
        let th = if self.fullscreen {
            theme::Theme::dark()
        } else {
            self.th
        };
        let Some(open) = &self.open else { return div() };
        let (a, b) = open.doc.edit.span();
        let t = model::clock(open.doc.t);
        let dur = model::clock(open.doc.duration());
        let (now, total) = (open.doc.t, open.doc.duration().max(0.001));
        let mut speed = Segments::new(
            "ed-speed",
            SPEEDS.iter().map(|s| s.1.into()).collect(),
            SPEEDS.iter().position(|s| s.0 == self.speed).unwrap_or(1),
        );
        speed.height = 28.;
        speed.mono = true;
        speed.text = 11.;
        let speed = self
            .segments(speed, cx, |this, i, _| this.speed = SPEEDS[i].0)
            .flex_none()
            .w(px(140.));
        let time = match &self.time_field {
            Some(field) => div()
                .flex()
                .items_center()
                .w(px(112.))
                .h(px(32.))
                .px(px(8.))
                .rounded(px(9.))
                .bg(sunk(&th, 0.35))
                .border_1()
                .border_color(th.accent)
                .child(field.clone())
                .into_any_element(),
            None => div()
                .id("ed-time")
                .flex()
                .items_center()
                .h(px(32.))
                .px(px(8.))
                .ml(px(-8.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(move |s| s.bg(th.nav_on))
                .tooltip(hint(&th, "Clic para escribir un tiempo exacto"))
                .child(t)
                .on_click(cx.listener(|this, _, window, cx| this.edit_time(window, cx)))
                .into_any_element(),
        };
        let button = |id: &'static str, name: &str, label: &'static str| {
            tool(&th, id, 38., 11., name, 19., true).tooltip(hint(&th, label))
        };
        let full = if self.fullscreen {
            ("shrink", "Salir de pantalla completa (F)")
        } else {
            ("expand", "Vista previa en pantalla completa (F)")
        };
        let sound = if self.sounding {
            ("sound", "Silenciar vista previa")
        } else {
            ("mute", "Activar sonido de la vista previa")
        };
        let looping = self.looping;
        // A pantalla completa no se ve la línea de tiempo: esta barra permite moverse
        // por el clip sin salir.
        let seek = self.fullscreen.then(|| {
            let played = (now / total).clamp(0., 1.) as f32;
            let (from, to) = ((a / total) as f32, (b / total) as f32);
            div()
                .id("ed-full-seek")
                .relative()
                .flex_none()
                .w_full()
                .h(px(22.))
                .cursor_pointer()
                .child(measure(&self.seek_area))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(9.))
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(theme::hexa(0xFFFFFF, 0.12)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(9.))
                        .h(px(4.))
                        .left(relative(from))
                        .w(relative((to - from).max(0.)))
                        .bg(theme::hexa(theme::ACCENT, 0.35)),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(9.))
                        .h(px(4.))
                        .w(relative(played))
                        .rounded(px(2.))
                        .bg(th.text),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left(relative(played))
                        .ml(px(-8.))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded_full()
                        .bg(th.text),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.drag = Some(Drag::Seek);
                        let t = this.seek_time(event.position.x);
                        this.seek(t, cx);
                    }),
                )
        });
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .font_family(theme::mono())
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .child(time)
                    .child(div().text_color(th.muted).child(format!(" / {dur}"))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        button("ed-to-in", "to_in", "Ir al inicio del rango")
                            .on_click(cx.listener(move |this, _, _, cx| this.seek(a, cx))),
                    )
                    .child(
                        button("ed-prev", "frame_prev", "Fotograma anterior")
                            .on_click(cx.listener(|this, _, _, cx| this.step(0., -1., cx))),
                    )
                    .child(
                        div()
                            .id("ed-play")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(46.))
                            .h(px(46.))
                            .mx(px(4.))
                            .rounded_full()
                            .bg(th.chip_on)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .child(icon(
                                if self.playing { "pause" } else { "play" },
                                18.,
                                th.chip_on_text,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                    )
                    .child(
                        button("ed-next", "frame_next", "Fotograma siguiente")
                            .on_click(cx.listener(|this, _, _, cx| this.step(0., 1., cx))),
                    )
                    .child(
                        button("ed-to-out", "to_out", "Ir al final del rango")
                            .on_click(cx.listener(move |this, _, _, cx| this.seek(b, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(speed)
                    .child(
                        button("ed-camera", "camera", "Guardar fotograma como imagen (P)")
                            .on_click(cx.listener(|this, _, _, _| this.save_frame())),
                    )
                    .child(
                        toggle(&th, "ed-loop", looping)
                            .child(icon(
                                "loop",
                                16.,
                                if looping {
                                    th.accent_text
                                } else {
                                    th.secondary
                                },
                            ))
                            .child("Repetir")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.looping = !this.looping;
                                cx.notify();
                            })),
                    )
                    .child(button("ed-full", full.0, full.1).on_click(
                        cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx)),
                    ))
                    .child(button("ed-sound", sound.0, sound.1).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.sounding = !this.sounding;
                            cx.notify();
                        },
                    ))),
            );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .children(seek)
            .child(row)
    }
}
