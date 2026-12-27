//! The preview: picture, framing and playback controls.
use super::super::{
    theme::{self, hex, hexa, px},
    widgets::icon,
};
use super::parts::*;
use super::{Drag, Editor, Open};
use crate::editor::{
    clip::Clip,
    compose::View,
    model::{self, Fit, Lane, RATIOS, Sel},
};
use crate::lang::{Label, same, text};
use gpui::{prelude::*, *};

const SPEEDS: [(f64, Label); 3] = [
    (0.5, text("0,5×", "0.5×")),
    (1., same("1×")),
    (2., same("2×")),
];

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
        RATIOS[i].name.get()
    }
}

pub(super) fn ratio_size(open: &Open, i: usize) -> (u32, u32) {
    match i {
        0 => open.size(),
        _ => (RATIOS[i].w, RATIOS[i].h),
    }
}

impl Editor {
    /// Se está eligiendo qué parte del video entra en el cuadro: se ve entero, con el
    /// recuadro encima.
    pub(super) fn adjusting(&self, open: &Open) -> bool {
        !self.fullscreen
            && open.doc.sel == Sel::None
            && open.framing.changed()
            && open.framing.fit == Fit::Crop
    }

    /// Shape of the picture on screen: the one of the exported video.
    fn frame_shape(&self, open: &Open, medium: &Clip) -> (u32, u32) {
        if self.adjusting(open) {
            (medium.recorded.w, medium.recorded.h)
        } else {
            ratio_size(open, open.framing.ratio)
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
        let mut view = if self.adjusting(open) {
            View::plain(0.)
        } else {
            let mut view = View::on_canvas(&open.framing, source, size);
            // Para colocar el recuadro del zoom hace falta ver la imagen entera.
            if self.playing || self.fullscreen || !matches!(open.doc.sel, Sel::Zoom(_)) {
                view.window = open.doc.edit.window_at(t);
            }
            view
        };
        view.ground = 5. / 255.;
        view.black = open.doc.edit.black_at(t);
        view.tone = open.doc.edit.tone;
        Some((view, size))
    }

    pub(super) fn preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.th;
        let full = self.fullscreen;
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
            .children(self.keys_box(open, t, (w, h), cx))
            .children(self.text_boxes(open, t, fw, fw / aspect, cx))
            .children(self.zoom_frame(open, fw, fw / aspect, cx))
            .child(self.labels(open, t))
            .children(self.speed_badge(open, t));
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
            .p(px(14.))
            .child(space)
            .child(controls.px(px(4.)).pt(px(12.)))
            .into_any_element()
    }

    fn speed_badge(&self, open: &Open, t: f64) -> Option<Div> {
        let seg = open.doc.edit.video[open.video_at(t)?];
        let color = hex(0xF2F2EF);
        let (name, text) = match seg.hold {
            Some(_) => ("freeze", tr!("Congelado", "Frozen").into()),
            None => ("clock", model::speed_label(seg.speed)),
        };
        ((seg.hold.is_some() || seg.speed != 1.) && !self.fullscreen).then(|| {
            div()
                .absolute()
                .top(px(12.))
                .right(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(10.))
                .rounded(px(8.))
                .bg(hexa(0x080808, 0.74))
                .border_1()
                .border_color(hexa(0xFAFAF7, 0.12))
                .child(icon(name, 13., color))
                .child(mono(text, 11., color).font_weight(FontWeight::SEMIBOLD))
        })
    }

    /// Empieza a mover un texto o el recuadro del zoom sobre la imagen.
    fn grab(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus);
        self.playing = false;
        let center = self.open.as_ref().and_then(|open| match open.doc.sel {
            Sel::Text(i) => open.doc.edit.texts.get(i).map(|x| (x.x, x.y)),
            Sel::Zoom(i) => open.doc.edit.zooms.get(i).map(|x| (x.x, x.y)),
            _ => None,
        });
        if let Some(center) = center {
            self.begin_gesture();
            self.drag = Some(Drag::Place {
                from: event.position,
                center,
            });
        }
        cx.notify();
    }

    /// El teclado viene dibujado en la imagen: un clic encima abre sus ajustes.
    fn keys_box(
        &self,
        open: &Open,
        t: f64,
        canvas: (u32, u32),
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.fullscreen || self.adjusting(open) || open.video_at(t).is_none() {
            return None;
        }
        let keys = open.doc.edit.keys;
        keys.at(open.medium(t), 0.)?;
        let (x, y, w, h) = keys.area(canvas);
        Some(
            div()
                .id("ed-keys-box")
                .absolute()
                .left(relative(x as f32))
                .top(relative(y as f32))
                .w(relative(w as f32))
                .h(relative(h as f32))
                .cursor_pointer()
                .tooltip(hint(
                    &self.th,
                    tr!(
                        "Ajustar o quitar el teclado y el mouse",
                        "Adjust or remove the keyboard and mouse"
                    ),
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.select(Sel::None, cx);
                })),
        )
    }

    /// Los textos ya vienen dibujados en la imagen: esto es lo que permite tomarlos.
    fn text_boxes(
        &self,
        open: &Open,
        t: f64,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let edit = &open.doc.edit;
        let shown = || (0..edit.texts.len()).filter(|i| edit.texts[*i].shows(t));
        if self.fullscreen || self.adjusting(open) || shown().count() != self.boxes.len() {
            return Vec::new();
        }
        let p = gpui::px;
        let accent = self.th.accent;
        shown()
            .zip(&self.boxes)
            .map(|(i, &(x, y, w, h))| {
                let on = open.doc.sel == Sel::Text(i);
                let corner = || {
                    div()
                        .absolute()
                        .w(px(9.))
                        .h(px(9.))
                        .rounded(px(2.))
                        .bg(accent)
                };
                let far = px(-12.);
                div()
                    .id(("ed-text-box", i))
                    .absolute()
                    .left(p(x as f32 * width))
                    .top(p(y as f32 * height))
                    .w(p(w as f32 * width))
                    .h(p(h as f32 * height))
                    .cursor(CursorStyle::OpenHand)
                    .when(on, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-8.))
                                .bottom(px(-8.))
                                .left(px(-8.))
                                .right(px(-8.))
                                .border_2()
                                .border_color(accent)
                                .rounded(px(6.)),
                        )
                        .child(corner().top(far).left(far))
                        .child(corner().top(far).right(far))
                        .child(corner().bottom(far).left(far))
                        .child(corner().bottom(far).right(far))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.select(Sel::Text(i), cx);
                            this.grab(event, window, cx);
                            if event.click_count == 2 {
                                this.drag = None;
                                this.write = true;
                            }
                        }),
                    )
            })
            .collect()
    }

    /// Oscurece todo menos un rectángulo, en puntos del cuadro.
    fn around((x, y, w, h): (f32, f32, f32, f32), alpha: f32) -> Div {
        let p = gpui::px;
        let shade = || div().absolute().bg(hexa(0x040404, alpha));
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(shade().top_0().left_0().w_full().h(p(y)))
            .child(shade().top(p(y + h)).left_0().w_full().bottom_0())
            .child(shade().top(p(y)).left_0().w(p(x)).h(p(h)))
            .child(shade().top(p(y)).left(p(x + w)).right_0().h(p(h)))
    }

    fn zoom_frame(
        &self,
        open: &Open,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let Sel::Zoom(i) = open.doc.sel else {
            return None;
        };
        if self.playing || self.fullscreen {
            return None;
        }
        let th = self.th;
        let zoom = open.doc.edit.zooms.get(i)?;
        let (x, y, w, h) = zoom.target();
        let (x, w) = (x as f32 * width, w as f32 * width);
        let (y, h) = (y as f32 * height, h as f32 * height);
        let p = gpui::px;
        Some(
            Self::around((x, y, w, h), 0.55).child(
                div()
                    .id("ed-zoom-frame")
                    .absolute()
                    .left(p(x))
                    .top(p(y))
                    .w(p(w))
                    .h(p(h))
                    .border_2()
                    .border_color(th.accent)
                    .rounded(px(8.))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::grab))
                    .child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .px(px(9.))
                            .rounded(px(8.))
                            .bg(th.accent)
                            .text_color(th.on_accent)
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .child(icon("zoom_in", 13., th.on_accent))
                            .child(trf!(
                                "{} · arrastra para mover",
                                "{} · drag to move",
                                model::speed_label(zoom.times)
                            )),
                    ),
            ),
        )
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
                d.child(chip().child(tr!(
                    "Fuera del rango que se exporta",
                    "Outside the exported range"
                )))
            })
            .when(hole, |d| {
                d.child(chip().child(tr!(
                    "Hueco: aquí el video exportado se ve en negro",
                    "Gap: the exported video is black here"
                )))
            })
            .when_some(self.notice, |d, (text, _)| {
                d.child(
                    chip()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .bg(hex(0xF2F2EE))
                        .text_color(th.on_accent)
                        .child(icon("check", 13., hex(0x0A0A0B)))
                        .child(text),
                )
            })
            .when_some(self.solo, |d, i| {
                d.child(chip().bg(th.accent).text_color(th.on_accent).child(trf!(
                    "Escuchando solo: {}",
                    "Hearing only: {}",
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
        if !self.adjusting(open) {
            return None;
        }
        let (x, y, w, h) = open
            .framing
            .crop_box((medium.recorded.w, medium.recorded.h));
        let height = width / aspect;
        let (x, w) = (x as f32 * width, w as f32 * width);
        let (y, h) = (y as f32 * height, h as f32 * height);
        let p = gpui::px;
        let line = || div().absolute().bg(hexa(0xECECE8, 0.22));
        let third = |n: f32| relative(n / 3.);
        Some(
            Self::around((x, y, w, h), 0.68).child(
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
                                    .child(trf!(
                                        "{} · arrastra para encuadrar",
                                        "{} · drag to frame",
                                        RATIOS[open.framing.ratio].key
                                    )),
                            ),
                    ),
            ),
        )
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
        let dur = model::clock(open.doc.edit.total());
        let (now, total) = (open.doc.t, open.doc.duration().max(0.001));
        let (rw, rh) = ratio_size(open, open.framing.ratio);
        let ratio = (!self.fullscreen).then(|| {
            ghost(&th, "ed-ratio", 34., 11.)
                .px(px(12.))
                .child(shape(&th, rw, rh, 14., false))
                .child(
                    mono(ratio_key(open, open.framing.ratio), 12., th.text)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .tooltip(hint(&th, tr!("Proporción del video", "Video aspect ratio")))
                .on_click(cx.listener(|this, _, _, cx| this.select(Sel::None, cx)))
        });
        // Con poco ancho quedan los controles que no tienen otra forma de usarse.
        let roomy = self.stage_area.get().size.width > px(760.);
        // Solo cambia cómo se mira, no lo que se exporta.
        let at = SPEEDS.iter().position(|s| s.0 == self.speed).unwrap_or(1);
        let speed = toggle(&th, "ed-speed", self.speed != 1.)
            .px(px(0.))
            .w(px(50.))
            .font_family(theme::mono())
            .text_size(px(11.))
            .tooltip(hint(
                &th,
                tr!(
                    "Velocidad de la vista previa · no cambia el video",
                    "Preview speed · doesn't change the video"
                ),
            ))
            .child(SPEEDS[at].1.get())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.speed = SPEEDS[(at + 1) % SPEEDS.len()].0;
                cx.notify();
            }));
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
                .tooltip(hint(
                    &th,
                    tr!(
                        "Clic para escribir un tiempo exacto",
                        "Click to type an exact time"
                    ),
                ))
                .child(t)
                .on_click(cx.listener(|this, _, window, cx| this.edit_time(window, cx)))
                .into_any_element(),
        };
        let button = |id: &'static str, name: &str, label: &'static str| {
            tool(&th, id, 38., 11., name, 19., true).tooltip(hint(&th, label))
        };
        let full = if self.fullscreen {
            (
                "shrink",
                tr!("Salir de pantalla completa (F)", "Exit full screen (F)"),
            )
        } else {
            (
                "expand",
                tr!(
                    "Vista previa en pantalla completa (F)",
                    "Full-screen preview (F)"
                ),
            )
        };
        let sound = if self.sounding {
            ("sound", tr!("Silenciar vista previa", "Mute preview"))
        } else {
            (
                "mute",
                tr!("Activar sonido de la vista previa", "Unmute preview"),
            )
        };
        let looping = self.looping;
        let repeat = if looping {
            tr!("Repetir: activado", "Loop: on")
        } else {
            tr!("Repetir: desactivado", "Loop: off")
        };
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
                    .gap(px(4.))
                    .child(
                        button(
                            "ed-to-in",
                            "to_in",
                            tr!("Ir al inicio (Inicio)", "Go to start (Home)"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.seek(a, cx))),
                    )
                    .child(
                        button("ed-prev", "back5", tr!("5 s atrás (J)", "5 s back (J)"))
                            .on_click(cx.listener(|this, _, _, cx| this.step(-5., 0., cx))),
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
                        button(
                            "ed-next",
                            "ahead5",
                            tr!("5 s adelante (L)", "5 s forward (L)"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.step(5., 0., cx))),
                    )
                    .child(
                        button(
                            "ed-to-out",
                            "to_out",
                            tr!("Ir al final (Fin)", "Go to end (End)"),
                        )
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
                    .children(ratio)
                    .when(roomy, |d| {
                        d.child(speed).child(
                            button(
                                "ed-camera",
                                "camera",
                                tr!(
                                    "Guardar fotograma como imagen (P)",
                                    "Save frame as image (P)"
                                ),
                            )
                            .on_click(cx.listener(|this, _, _, _| this.save_frame())),
                        )
                    })
                    .child(
                        toggle(&th, "ed-loop", looping)
                            .px(px(0.))
                            .w(px(34.))
                            .tooltip(hint(&th, repeat))
                            .child(icon(
                                "loop",
                                16.,
                                if looping {
                                    th.accent_text
                                } else {
                                    th.secondary
                                },
                            ))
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
