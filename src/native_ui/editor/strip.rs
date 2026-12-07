//! The timeline: tools, tracks, fragments, gaps and the playhead.
use super::super::{
    theme::{self, hex, hexa, px},
    widgets::{Glyphs, ease_out, icon},
};
use super::inspector::{kind_icon, video_meta};
use super::parts::*;
use super::smooth::{Pane, sideways};
use super::{Context2, Drag, Editor, Open, Tool};
use crate::editor::{
    audio::PEAKS_PER_SECOND,
    compose::View,
    model::{self, Doc, Lane, Sel, Side, ZOOMS},
    player::{Image, Shot, THUMB_WIDTH},
};
use gpui::{prelude::*, *};
use std::sync::Arc;

const TIPS: [&str; 6] = [
    "Pasa el mouse por la línea de tiempo: la vista previa muestra ese momento sin mover el cabezal.",
    "S corta en el cabezal y Supr quita lo que no quieres. Ctrl+Z deshace cualquier cosa.",
    "M pone un marcador en una jugada; [ y ] saltan entre marcadores.",
    "J y L saltan 5 segundos atrás y adelante; K reproduce o pausa.",
    "Haz clic en el tiempo de la vista previa para escribir un momento exacto.",
    "Al terminar de exportar, Copiar archivo te deja pegar el clip directo en Discord o WhatsApp.",
];
const RAMP: [char; 8] = ['·', ':', ';', '+', 'x', 'X', '%', '#'];
const THUMBS: usize = 260;
/// Width of "Seleccionar" and "Tijeras".
const TOOLS: [f32; 2] = [118., 92.];

fn top(lane: Lane) -> f32 {
    match lane {
        Lane::Video => 0.,
        Lane::Audio(i) => 72. + i as f32 * 60.,
    }
}

fn height(lane: Lane) -> f32 {
    match lane {
        Lane::Video => 64.,
        Lane::Audio(_) => 52.,
    }
}

/// Etiqueta de velocidad sobre el tramo, tan larga como quepa.
fn speed_tag(th: &super::Theme, speed: f64, room: Pixels) -> Option<Div> {
    let label = model::speed_label(speed);
    let slow = speed < 1.;
    let text = if room > px(170.) {
        let kind = if slow { "cámara lenta" } else { "acelerado" };
        format!("{label} · {kind}")
    } else if room > px(66.) {
        label
    } else {
        return None;
    };
    let (bg, color) = if slow {
        (th.accent, th.on_accent)
    } else {
        (th.chip_on, th.chip_on_text)
    };
    Some(
        div()
            .absolute()
            .top(px(5.))
            .left(px(8.))
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(22.))
            .px(px(7.))
            .rounded(px(7.))
            .bg(bg)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .whitespace_nowrap()
            .child(icon("clock", 12., color))
            .child(text),
    )
}

fn lane_key(lane: Lane) -> usize {
    match lane {
        Lane::Video => 0,
        Lane::Audio(i) => i + 1,
    }
}

type ThumbKey = (Option<usize>, u64);

/// Everything the strip paints itself: frames and waveforms.
struct Painting {
    frames: Vec<(f32, f32, Option<Arc<RenderImage>>)>,
    /// x, row, glyph and colour of each character.
    letters: Vec<(f32, f32, usize, Hsla)>,
}

impl Editor {
    pub(super) fn time_at(&self, x: Pixels) -> f64 {
        let area = self.lanes_area.get();
        let dur = self.open.as_ref().map_or(0., |o| o.doc.duration());
        if area.size.width <= gpui::px(0.) {
            return 0.;
        }
        f64::from((x - area.left()) / area.size.width).clamp(0., 1.) * dur
    }

    fn view_width(&self) -> f32 {
        f32::from(self.view_area.get().size.width)
    }

    fn content_width(&self) -> f32 {
        self.view_width() * self.open.as_ref().map_or(1., |o| o.doc.zoom as f32)
    }

    fn scroll_to(&mut self, x: f32) {
        let max = (self.content_width() - self.view_width()).max(0.);
        self.scroll_x = x.clamp(0., max);
        self.glide_x = Default::default();
        self.hover = None;
    }

    /// Like `scroll_to`, but easing there.
    fn glide_to(&mut self, x: f32) {
        let max = (self.content_width() - self.view_width()).max(0.);
        self.glide_x.target = Some(x.clamp(0., max));
        self.hover = None;
    }

    pub(super) fn max_scroll_x(&self) -> f32 {
        (self.content_width() - self.view_width()).max(0.)
    }

    pub(super) fn pan_to(&mut self, x: Pixels) {
        let area = self.pan_area.get();
        let room = (f32::from(area.size.width) - f32::from(px(16.))).max(1.);
        let at = (f32::from(x - area.left()) - f32::from(px(8.))) / room;
        let max = self.content_width() - self.view_width();
        self.scroll_to(at * max);
    }

    /// Keep the playhead in sight after zooming or while it moves.
    fn follow(&mut self) {
        let Some(open) = &self.open else { return };
        let (t, zoom, dur) = (open.doc.t, open.doc.zoom, open.doc.duration());
        let (w, vw) = (self.content_width(), self.view_width());
        let x = (t / dur.max(0.001)) as f32 * w;
        if zoom != self.last_zoom {
            let hover = self.hover;
            self.scroll_to(x - vw / 2.);
            self.hover = hover;
        } else if t != self.last_time
            && zoom > 1.
            && self.drag.is_none()
            && (x < self.scroll_x || x > self.scroll_x + vw - 30.)
        {
            self.glide_to(x - vw * 0.2);
        }
        self.scroll_x = self.scroll_x.clamp(0., (w - vw).max(0.));
        (self.last_zoom, self.last_time) = (zoom, t);
    }

    pub(super) fn keep_thumb(&mut self, shot: &Shot, image: Option<Image>) {
        let key = self.open.as_ref().and_then(|open| {
            self.strip_wanted.iter().copied().find(|(media, frame)| {
                let medium = open.media(*media);
                medium.path == shot.path
                    && (shot.time * f64::from(medium.recorded.fps)).round() as u64 == *frame
            })
        });
        let Some(key) = key else { return };
        self.strip_wanted.retain(|k| *k != key);
        if let Some(old) = self.strip.insert(key, image.and_then(super::images)) {
            self.trash.extend(old);
        } else {
            self.strip_order.push(key);
        }
        if self.strip_order.len() > THUMBS {
            let old = self.strip_order.remove(0);
            self.trash.extend(self.strip.remove(&old).flatten());
        }
    }

    /// What is in sight, with positions inside the whole strip.
    fn painting(&mut self) -> Painting {
        let mut painting = Painting {
            frames: Vec::new(),
            letters: Vec::new(),
        };
        let Some(open) = &self.open else {
            return painting;
        };
        let th = self.th;
        let w = self.content_width();
        let vw = self.view_width();
        let dur = open.doc.duration();
        let x_of = |t: f64| (t / dur) as f32 * w;
        let (left, right) = (self.scroll_x - 150., self.scroll_x + vw + 150.);
        let mut wanted: Vec<(ThumbKey, Shot)> = Vec::new();
        for seg in &open.doc.edit.video {
            let medium = open.media(seg.media);
            let (x0, x1) = (x_of(seg.at), x_of(seg.until()));
            let n = ((x1 - x0) / f32::from(px(110.))).round().max(1.);
            let tile = (x1 - x0) / n;
            for i in 0..n as usize {
                let x = x0 + i as f32 * tile;
                if x + tile < left || x > right {
                    continue;
                }
                let time = seg.start + (i as f64 + 0.5) * (seg.end - seg.start) / f64::from(n);
                let fps = f64::from(medium.recorded.fps.max(1));
                let key = (seg.media, (time * fps).round() as u64);
                let image = self.strip.get(&key);
                if image.is_none() {
                    let (mw, mh) = (medium.recorded.w, medium.recorded.h);
                    let side = (THUMB_WIDTH * mh / mw.max(1) / 2 * 2).max(2);
                    wanted.push((
                        key,
                        Shot {
                            path: medium.path.clone(),
                            time: key.1 as f64 / fps,
                            view: View::plain(0.),
                            size: (THUMB_WIDTH, side),
                        },
                    ));
                }
                painting.frames.push((x, tile, image.cloned().flatten()));
            }
        }
        let keys: Vec<_> = wanted.iter().map(|(key, _)| *key).collect();
        let step = f32::from(px(6.));
        for (i, track) in open.doc.edit.tracks.iter().enumerate() {
            let source = match &track.origin {
                Some(origin) => (Some(origin.media), origin.track),
                None => (None, i),
            };
            let Some(peaks) = open.peaks.get(&source) else {
                continue;
            };
            for seg in &track.segs {
                let from = self.scroll_x.max((x_of(seg.at) / step).ceil() * step);
                let mut x = (from / step).ceil() * step;
                let end = x_of(seg.until()).min(self.scroll_x + vw);
                while x + step * 0.6 < end {
                    let t = f64::from(x / w) * dur;
                    let peak = peaks
                        .get((seg.source(t).max(0.) * PEAKS_PER_SECOND as f64) as usize)
                        .copied()
                        .unwrap_or(0.);
                    let level = (peak * 2. * track.gain(seg, t) as f32).min(1.);
                    if level >= 0.01 {
                        for row in -2i32..=2 {
                            let d = row.abs() as f32;
                            if d > level * 2.5 {
                                continue;
                            }
                            let strong = 1. - d / 2.5;
                            let glyph = (((level * 0.6 + strong * 0.4) * 8.) as usize).min(7);
                            let color = if !track.on {
                                th.meter_off
                            } else if level > 0.85 && d < 1. {
                                th.accent
                            } else if strong > 0.7 {
                                th.meter_hi
                            } else if strong > 0.35 {
                                th.meter_mid
                            } else {
                                th.faint
                            };
                            let y = top(Lane::Audio(i)) + 26. + row as f32 * 10.;
                            painting.letters.push((x, y, glyph, color));
                        }
                    }
                    x += step;
                }
            }
        }
        if keys != self.strip_wanted {
            if !wanted.is_empty() {
                self.thumbs
                    .want(wanted.into_iter().map(|(_, shot)| shot).collect());
            }
            self.strip_wanted = keys;
        }
        painting
    }

    pub(super) fn timeline(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        self.follow();
        if let Some(lane) = self.reveal {
            // La lista crece al dibujarse: se espera a que haya dónde desplazarse.
            let max = self.lanes_scroll.max_offset().height;
            let lanes = self.open.as_ref().map_or(0, |o| o.doc.edit.tracks.len());
            if lanes <= 3 || max >= px(top(Lane::Audio(lanes)) + 24. - 286. - 2.) {
                let y = px(top(Lane::Audio(lane)) + 32. - 14.).min(max);
                self.glide_lanes.target = Some(-f32::from(y.max(px(0.))));
                self.reveal = None;
            }
            cx.notify();
        }
        let toolbar = self.toolbar(cx);
        let tip = self.tip_bar(cx);
        let Some(open) = &self.open else { return div() };
        let lanes = open.doc.edit.tracks.len();
        let zoomed = open.doc.zoom > 1.;
        let labels = self.lane_labels(open, cx);
        let pan = zoomed.then(|| self.pan_bar(cx));
        let strip = self.strip(cx);
        let rows = div()
            .flex()
            .flex_none()
            .gap(px(16.))
            .child(labels)
            .child(strip);
        panel(&th)
            .flex_none()
            .px(px(22.))
            .pt(px(14.))
            .pb(px(18.))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                if sideways(event, window)
                    && !event.modifiers.control
                    && this.content_width() > this.view_width()
                {
                    let by = if delta.x == gpui::px(0.) {
                        delta.y
                    } else {
                        delta.x
                    };
                    let from = this.glide_x.target.unwrap_or(this.scroll_x);
                    this.glide_to(from - f32::from(by) * 2.);
                    cx.notify();
                }
            }))
            .child(toolbar)
            .children(tip)
            .children(pan)
            .child(
                div()
                    .id("ed-lanes")
                    .mr(px(-14.))
                    .pr(px(14.))
                    .flex()
                    .flex_col()
                    .when(lanes > 3, |d| {
                        d.max_h(px(286.))
                            .overflow_hidden()
                            .track_scroll(&self.lanes_scroll)
                            .on_scroll_wheel(cx.listener(|this, event, window, cx| {
                                if !sideways(event, window) {
                                    this.wheel(Pane::Lanes, event, window, cx);
                                }
                            }))
                    })
                    .child(rows),
            )
    }

    fn pan_bar(&self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let max = (self.content_width() - self.view_width()).max(1.);
        let at = (self.scroll_x / max).clamp(0., 1.);
        let area = self.pan_area.clone();
        div()
            .flex_none()
            .h(px(18.))
            .mb(px(6.))
            .ml(px(216.))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::Pan);
                    this.pan_to(event.position.x);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| area.set(bounds),
                    move |bounds, _, window, _| {
                        let knob = px(16.);
                        let y = bounds.center().y;
                        let line = Bounds::new(
                            point(bounds.left(), y - px(3.)),
                            size(bounds.size.width, px(6.)),
                        );
                        let x = bounds.left() + (bounds.size.width - knob) * at;
                        let done =
                            Bounds::new(line.origin, size(x - bounds.left() + knob / 2., px(6.)));
                        window.paint_quad(fill(line, veil(&th, 0.14)).corner_radii(px(3.)));
                        window.paint_quad(fill(done, th.accent).corner_radii(px(3.)));
                        window.paint_quad(
                            fill(
                                Bounds::new(point(x, y - knob / 2.), size(knob, knob)),
                                th.accent,
                            )
                            .corner_radii(knob / 2.),
                        );
                    },
                )
                .size_full(),
            )
    }

    fn toolbar(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let doc = &open.doc;
        let holes = model::gaps(&doc.edit.video).len();
        let fragments = doc.edit.video.len();
        let summary = format!(
            "Se exporta {}{}",
            model::short(doc.edit.total()),
            match (holes, fragments) {
                (1, _) => " · 1 hueco en el video".into(),
                (0, 1) => String::new(),
                (0, n) => format!(" · {n} fragmentos unidos"),
                (n, _) => format!(" · {n} huecos en el video"),
            }
        );
        let gap = matches!(doc.sel, Sel::Gap(..));
        let blocked = doc.cant_remove();
        let (undo, redo, snap, zoom) = (doc.can_undo(), doc.can_redo(), doc.snap, doc.zoom);
        let tool_button =
            |id: &'static str, name: &str, label: &'static str, width: f32, on: bool| {
                let color = if on { th.chip_on_text } else { th.secondary };
                div()
                    .id(id)
                    .flex()
                    .flex_none()
                    .items_center()
                    .relative()
                    .justify_center()
                    .gap(px(7.))
                    .h(px(30.))
                    .w(px(width))
                    .rounded(px(9.))
                    .text_size(px(12.))
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(color)
                    .cursor_pointer()
                    .child(icon(name, 16., color))
                    .child(label)
            };
        let group = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .p(px(3.))
                .rounded(px(12.))
                .bg(sunk(&th, 0.35))
                .border_1()
                .border_color(th.field_border)
        };
        let rule = || {
            div()
                .flex_none()
                .w(px(1.))
                .h(px(22.))
                .mx(px(4.))
                .bg(veil(&th, 0.08))
        };
        let cut = self.tool == Tool::Cut;
        let indicator = self.tool_indicator(usize::from(cut));
        let remove = if blocked { th.faint } else { soft(&th) };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .mb(px(14.))
            .child(
                div()
                    .mr(px(10.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Línea de tiempo"),
            )
            .child(
                group()
                    .relative()
                    .child(indicator)
                    .child(
                        tool_button("ed-select", "pointer", "Seleccionar", TOOLS[0], !cut)
                            .tooltip(hint(&th, "Seleccionar (V)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tool = Tool::Select;
                                this.hover = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        tool_button("ed-cut", "scissors", "Tijeras", TOOLS[1], cut)
                            .tooltip(hint(&th, "Tijeras: clic en una pista para cortarla (C)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tool = Tool::Cut;
                                this.ctx = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(rule())
            .child(
                ghost(&th, "ed-split", 34., 11.)
                    .px(px(12.))
                    .child(icon("split", 16., soft(&th)))
                    .child("Cortar aquí")
                    .tooltip(hint(
                        &th,
                        "Cortar la pista seleccionada en el cabezal (S) · Mayús+S corta todas",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.split_here(cx))),
            )
            .child(
                ghost(&th, "ed-remove", 34., 11.)
                    .px(px(12.))
                    .text_color(remove)
                    .child(icon("trash", 16., remove))
                    .child(if gap { "Cerrar hueco" } else { "Quitar" })
                    .tooltip(hint(&th, "Quitar el fragmento seleccionado (Supr)"))
                    .when(!blocked, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::remove_selected)))
                    }),
            )
            .child(rule())
            .child(
                tool(&th, "ed-undo", 34., 10., "undo", 17., undo)
                    .tooltip(hint(&th, "Deshacer (Ctrl+Z)"))
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::undo))),
            )
            .child(
                tool(&th, "ed-redo", 34., 10., "redo", 17., redo)
                    .tooltip(hint(&th, "Rehacer (Ctrl+Y)"))
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::redo))),
            )
            .child(
                toggle(&th, "ed-snap", snap)
                    .px(px(11.))
                    .child(icon(
                        "magnet",
                        16.,
                        if snap { th.accent_text } else { th.secondary },
                    ))
                    .child("Imán")
                    .tooltip(hint(
                        &th,
                        "Imán: los bordes se pegan al cabezal y a otros cortes (N)",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = &mut this.open {
                            open.doc.snap = !open.doc.snap;
                        }
                        cx.notify();
                    })),
            )
            .child(
                ghost(&th, "ed-marker", 34., 11.)
                    .px(px(12.))
                    .child(icon("flag", 16., soft(&th)))
                    .child("Marcador")
                    .tooltip(hint(
                        &th,
                        "Poner un marcador en el cabezal (M) · [ y ] saltan entre marcadores",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::toggle_marker))),
            )
            .child(div().flex_1())
            .child(
                mono(summary, 12., th.secondary)
                    .mr(px(8.))
                    .whitespace_nowrap(),
            )
            .child(
                group()
                    .child(
                        tool(
                            &th,
                            "ed-zoom-out",
                            30.,
                            9.,
                            "zoom_out",
                            16.,
                            zoom != ZOOMS[0],
                        )
                        .tooltip(hint(&th, "Alejar (−)"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.act(cx, |doc| doc.zoom_step(false));
                        })),
                    )
                    .child(
                        mono(format!("{zoom}×"), 12., th.text)
                            .w(px(40.))
                            .text_center(),
                    )
                    .child(
                        tool(
                            &th,
                            "ed-zoom-in",
                            30.,
                            9.,
                            "zoom_in",
                            16.,
                            zoom != ZOOMS[ZOOMS.len() - 1],
                        )
                        .tooltip(hint(&th, "Acercar (+)"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.act(cx, |doc| doc.zoom_step(true));
                        })),
                    )
                    .child(
                        tool(&th, "ed-zoom-fit", 30., 9., "fit", 16., true)
                            .tooltip(hint(&th, "Ajustar a la ventana"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.act(cx, |doc| doc.zoom = 1.);
                            })),
                    ),
            )
    }

    /// The pill behind the chosen tool, sliding like the other groups.
    fn tool_indicator(&mut self, on: usize) -> AnyElement {
        let slide = self.slide("ed-tools".into(), on);
        let place = |i: usize| (3. + i as f32 * (TOOLS[0] + 2.), TOOLS[i]);
        let pill = div()
            .absolute()
            .top(px(3.))
            .h(px(30.))
            .rounded(px(9.))
            .bg(self.th.chip_on);
        let (to, from) = (place(slide.to), place(slide.from));
        if slide.from == slide.to {
            return pill.left(px(to.0)).w(px(to.1)).into_any_element();
        }
        pill.with_animation(
            ("ed-tools", slide.generation),
            Animation::new(SLIDE).with_easing(ease_out),
            move |d, at| {
                d.left(px(from.0 + (to.0 - from.0) * at))
                    .w(px(from.1 + (to.1 - from.1) * at))
            },
        )
        .into_any_element()
    }

    fn tip_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let th = self.th;
        let text = TIPS[self.tip? % TIPS.len()];
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .mt(px(-4.))
                .mb(px(12.))
                .pl(px(12.))
                .pr(px(10.))
                .py(px(9.))
                .rounded(px(12.))
                .bg(hexa(theme::ACCENT, 0.07))
                .border_1()
                .border_color(hexa(theme::ACCENT, 0.22))
                .child(icon("bulb", 16., th.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.))
                        .text_color(pale(&th))
                        .child(text),
                )
                .child(
                    link(&th, "ed-tip-next", "Otro consejo").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.tip = this.tip.map(|i| i + 1);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    ghost(&th, "ed-tip-hide", 28., 9.)
                        .px(px(10.))
                        .child("Entendido")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tip = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn lane_labels(&self, open: &Open, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let selected = match open.doc.sel {
            Sel::Fragment(lane, _) => Some(lane),
            Sel::Gap(..) => None,
        };
        let at = Self::video_index(open);
        let label = |id: ElementId, on: bool, name: &str, title: String, sub: String| {
            let hover = th.hover;
            div()
                .id(id)
                .flex()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .rounded(px(12.))
                .border_1()
                .border_color(if on {
                    hexa(theme::ACCENT, 0.45)
                } else {
                    none()
                })
                .when(on, |d| d.bg(hexa(theme::ACCENT, 0.08)))
                .when(!on, |d| d.hover(move |s| s.bg(hover)))
                .cursor_pointer()
                .child(icon(name, 18., pale(&th)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(title),
                        )
                        .child(mono(sub, 10.5, th.muted).truncate()),
                )
        };
        let rows: Vec<_> = open
            .doc
            .edit
            .tracks
            .iter()
            .enumerate()
            .map(|(i, track)| {
                let holes = model::gaps(&track.segs).len();
                let sub = if !track.on {
                    "Silenciada".into()
                } else {
                    let detail = match (holes, track.segs.len()) {
                        (1, _) => "1 hueco".into(),
                        (0, n) if n > 1 => format!("{n} fragm."),
                        (0, _) => model::short(track.segs.iter().map(|s| s.len()).sum()),
                        (n, _) => format!("{n} huecos"),
                    };
                    format!("{}% · {detail}", track.vol)
                };
                let on = track.on;
                let name = open.doc.lane_name(Lane::Audio(i)).to_owned();
                let full = name.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(52.))
                    .child(
                        label(
                            ("ed-lane", i).into(),
                            selected == Some(Lane::Audio(i)),
                            kind_icon(open.kind(i)),
                            name,
                            sub,
                        )
                        .when(!on, |d| d.opacity(0.55))
                        .tooltip(hint(&th, full))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select(Sel::Fragment(Lane::Audio(i), 0), cx);
                        })),
                    )
                    .child(
                        tool(
                            &th,
                            ("ed-mute", i),
                            30.,
                            9.,
                            if on { "sound" } else { "mute" },
                            16.,
                            true,
                        )
                        .when(!on, |d| d.bg(hexa(theme::ACCENT, 0.12)))
                        .on_click(cx.listener(move |this, _, _, cx| this.mute(i, cx))),
                    )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(200.))
            .gap(px(8.))
            .pt(px(32.))
            .child(
                div().flex().flex_none().h(px(64.)).child(
                    label(
                        "ed-lane-video".into(),
                        selected == Some(Lane::Video),
                        "film",
                        "Video".into(),
                        video_meta(open),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(Sel::Fragment(Lane::Video, at), cx);
                    })),
                ),
            )
            .children(rows)
    }

    fn strip(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let painting = self.painting();
        let w = self.content_width();
        let Some(open) = &self.open else { return div() };
        let doc = &open.doc;
        let dur = doc.duration();
        let x = |t: f64| gpui::px((t / dur) as f32 * w);
        let p = gpui::px;
        let lanes_height = (72. + doc.edit.tracks.len() as f32 * 60. - 8.).max(244.);
        let cut = self.tool == Tool::Cut;

        // Regla y marcadores.
        let seen = dur / doc.zoom;
        let every = match seen {
            s if s <= 20. => 2.,
            s if s <= 40. => 5.,
            s if s <= 130. => 10.,
            s if s <= 320. => 30.,
            _ => 60.,
        };
        let ticks = (0..=(dur / every) as usize).map(|n| {
            let t = n as f64 * every;
            let text = format!("{}:{:02}", (t / 60.) as u64, (t % 60.) as u64);
            let wide = f32::from(px(40.));
            let left = match n {
                0 => p(0.),
                _ => x(t).min(p(w - wide)) - p(if t >= dur { 0. } else { wide / 2. }),
            };
            mono(text, 11., th.muted)
                .absolute()
                .top(px(2.))
                .left(left)
                .w(p(wide))
                .whitespace_nowrap()
                .map(|d| {
                    if n == 0 {
                        d
                    } else if t >= dur {
                        d.text_right()
                    } else {
                        d.text_center()
                    }
                })
        });
        let markers: Vec<_> = doc
            .markers
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                div()
                    .id(("ed-marker-at", i))
                    .absolute()
                    .top(px(3.))
                    .left(x(t) - px(5.))
                    .w(px(10.))
                    .h(px(14.))
                    .rounded(px(3.))
                    .bg(th.accent)
                    .cursor_pointer()
                    .occlude()
                    .tooltip(hint(
                        &th,
                        format!(
                            "Marcador {} · {} · clic derecho lo borra",
                            i + 1,
                            model::clock(t)
                        ),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.seek(t, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.act(cx, |doc| {
                                if i < doc.markers.len() {
                                    doc.markers.remove(i);
                                }
                            });
                        }),
                    )
            })
            .collect();
        let ruler = div()
            .id("ed-ruler")
            .relative()
            .flex_none()
            .w_full()
            .h(px(24.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::Scrub);
                    let t = this.time_at(event.position.x);
                    this.seek(t, cx);
                }),
            )
            .children(ticks)
            .children(markers);

        // Fragmentos y huecos.
        let mut blocks: Vec<AnyElement> = Vec::new();
        let mut close_gap = None;
        let all: Vec<Lane> = doc.lanes().collect();
        for lane in all {
            let muted = matches!(lane, Lane::Audio(i) if !doc.edit.tracks[i].on);
            let (y, h) = (px(top(lane)), px(height(lane)));
            let id = lane_key(lane) * 10_000;
            for (i, gap) in model::gaps(doc.edit.segs(lane)).into_iter().enumerate() {
                let sel = Sel::Gap(lane, i);
                let on = doc.sel == sel;
                if on {
                    close_gap = Some((lane, i, x((gap.a + gap.b) / 2.)));
                }
                let wide = gap.len() / seen > 0.07;
                blocks.push(
                    div()
                        .id(("ed-gap", id + i))
                        .absolute()
                        .top(y)
                        .left(x(gap.a))
                        .w(x(gap.len()))
                        .h(h)
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .rounded(px(8.))
                        .bg(if on { th.accent_soft } else { veil(&th, 0.03) })
                        .when(on, |d| d.border_2().border_color(th.accent))
                        .when(!on, |d| d.border_1().border_color(veil(&th, 0.16)))
                        .cursor_pointer()
                        .when(wide, |d| {
                            d.child(
                                div()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(7.))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .whitespace_nowrap()
                                    .bg(if on { th.accent } else { veil(&th, 0.06) })
                                    .text_color(if on { th.on_accent } else { th.secondary })
                                    .child(format!("Hueco · {}", model::short(gap.len()))),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.ctx.take().is_none() {
                                this.select(sel, cx);
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.open_ctx(sel, event, cx);
                            }),
                        )
                        .into_any_element(),
                );
            }
            for (i, seg) in doc.edit.segs(lane).iter().enumerate() {
                let sel = Sel::Fragment(lane, i);
                let on = doc.sel == sel;
                blocks.push(
                    div()
                        .id(("ed-block", id + i))
                        .absolute()
                        .top(y)
                        .left(x(seg.at))
                        .w(x(seg.len()))
                        .h(h)
                        .rounded(px(8.))
                        .when(seg.speed != 1. && !seg.mute, |d| {
                            d.bg(hexa(theme::ACCENT, 0.10))
                        })
                        .when(seg.mute, |d| {
                            d.bg(veil(&th, 0.03)).child(
                                div()
                                    .absolute()
                                    .top(px(6.))
                                    .left(px(8.))
                                    .child(icon("mute", 13., th.muted)),
                            )
                        })
                        .when(lane == Lane::Video && seg.speed != 1., |d| {
                            d.children(speed_tag(&th, seg.speed, x(seg.len())))
                        })
                        .when(on, |d| d.border_2().border_color(th.accent))
                        .when(!on, |d| {
                            d.border_1()
                                .border_color(veil(&th, if muted { 0.08 } else { 0.22 }))
                        })
                        .cursor(if cut {
                            CursorStyle::Crosshair
                        } else {
                            CursorStyle::PointingHand
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if this.ctx.take().is_some() {
                                cx.notify();
                            } else if this.tool == Tool::Cut {
                                let t = this.time_at(event.position().x);
                                this.act(cx, |doc| {
                                    let t = doc.snap_to(t, None).0;
                                    doc.split_at(lane, t);
                                });
                            } else {
                                this.select(sel, cx);
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.open_ctx(sel, event, cx);
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        // Lo que queda fuera de la exportación se ve apagado.
        let end = doc.edit.span().1;
        let veils = (0..doc.edit.tracks.len())
            .filter(|_| dur - end > 0.01)
            .map(|i| {
                div()
                    .absolute()
                    .top(px(top(Lane::Audio(i))))
                    .h(px(52.))
                    .left(x(end))
                    .w(x(dur - end))
                    .bg(if th.light {
                        hexa(0xFFFFFF, 0.74)
                    } else {
                        hexa(0x10100F, 0.6)
                    })
            });
        let handles = match doc.sel {
            Sel::Fragment(lane, i) if !cut => doc.edit.segs(lane).get(i).map(|s| (lane, *s)),
            _ => None,
        };
        let handles = handles.into_iter().flat_map(|(lane, seg)| {
            [(Side::In, x(seg.at) - px(12.)), (Side::Out, x(seg.until()))]
                .map(|(side, left)| {
                    div()
                        .id(match side {
                            Side::In => "ed-handle-in",
                            Side::Out => "ed-handle-out",
                        })
                        .absolute()
                        .top(px(top(lane)))
                        .h(px(height(lane)))
                        .left(left)
                        .w(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(th.accent)
                        .map(|d| match side {
                            Side::In => d.rounded_l(px(7.)),
                            Side::Out => d.rounded_r(px(7.)),
                        })
                        .cursor(CursorStyle::ResizeLeftRight)
                        .occlude()
                        .child(div().w(px(2.)).h(px(16.)).bg(hexa(0x0A0A0A, 0.55)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.begin_gesture();
                                this.playing = false;
                                this.drag = Some(Drag::Edge(side));
                                cx.notify();
                            }),
                        )
                })
                .into_iter()
                .collect::<Vec<_>>()
        });
        let handles: Vec<_> = handles.collect();
        let close_gap = close_gap.map(|(lane, i, middle)| {
            cta(&th, "ed-strip-close", 30., 10.)
                .absolute()
                .top(px(top(lane) + height(lane) + 6.))
                .left((middle - px(66.)).max(p(0.)))
                .w(px(132.))
                .gap(px(6.))
                .text_size(px(12.))
                .occlude()
                .child(icon("close_gap", 14., th.on_accent))
                .child("Cerrar hueco")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |doc| doc.close_gap(lane, i));
                }))
        });
        let vertical = |t: f64, wide: f32, color: Hsla| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(x(t) - p(wide / 2.))
                .w(p(wide))
                .bg(color)
        };
        let flag = |text: String, bg: Hsla, color: Hsla| {
            div()
                .absolute()
                .top(px(-26.))
                .left(px(-45.))
                .w(px(92.))
                .flex()
                .justify_center()
                .child(
                    mono(text, 11., color)
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .bg(bg),
                )
        };
        let hover = self
            .hover
            .filter(|_| self.drag.is_none() && self.ctx.is_none());
        let cut_line = hover.filter(|_| cut).map(|t| {
            let t = doc.snap_to(t, None).0;
            vertical(t, 2., th.accent).child(flag(model::clock(t), th.accent, th.on_accent))
        });
        let skim = hover.filter(|_| !cut).map(|t| {
            let ink = hex(if th.light { 0x141413 } else { 0xECECE8 });
            let mut line = ink;
            line.a = 0.6;
            vertical(t, 1., line).child(flag(model::clock(t), ink, theme::hex(th.bg)))
        });
        let snapped = self
            .snap_line
            .filter(|_| self.drag.is_some())
            .map(|t| vertical(t, 1., th.warn_text));
        let lines: Vec<_> = doc
            .markers
            .iter()
            .map(|&t| vertical(t, 1., hexa(theme::ACCENT, 0.5)))
            .collect();
        let scroll = p(self.scroll_x);
        let view = self.view_area.clone();
        let lanes_area = self.lanes_area.clone();
        let light = th.light;
        let drawn = canvas(
            move |bounds, _, _| lanes_area.set(bounds),
            move |bounds, _, window, _| {
                for (left, wide, image) in painting.frames {
                    let tile = Bounds::new(
                        point(bounds.left() + p(left + 1.), bounds.top()),
                        size(p((wide - 2.).max(0.)), px(64.)),
                    );
                    window.paint_quad(fill(tile, hex(0x050505)));
                    if let Some(image) = image {
                        let natural = image.size(0);
                        let (iw, ih) = (natural.width.0 as f32, natural.height.0 as f32);
                        let k =
                            (f32::from(tile.size.width) / iw).max(f32::from(tile.size.height) / ih);
                        let whole = size(p(iw * k), p(ih * k));
                        let at = point(
                            tile.center().x - whole.width / 2.,
                            tile.center().y - whole.height / 2.,
                        );
                        window.with_content_mask(Some(ContentMask { bounds: tile }), |window| {
                            let _ = window.paint_image(
                                Bounds::new(at, whole),
                                Corners::default(),
                                image,
                                0,
                                false,
                            );
                        });
                    }
                }
                let glyphs = Glyphs::new(
                    window,
                    &RAMP,
                    Font {
                        weight: if light {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        ..font(theme::mono())
                    },
                    px(9.),
                    px(10.),
                );
                for (left, y, glyph, color) in painting.letters {
                    glyphs.paint(
                        window,
                        glyph,
                        point(bounds.left() + p(left), bounds.top() + px(y - 5.)),
                        color,
                    );
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let lanes = div()
            .id("ed-strip")
            .relative()
            .flex_none()
            .w_full()
            .h(px(lanes_height))
            .mt(px(8.))
            .when(cut, |d| d.cursor(CursorStyle::Crosshair))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    let t = this.time_at(event.position.x);
                    if this.hover != Some(t) {
                        this.hover = Some(t);
                        cx.notify();
                    }
                }
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    this.hover = None;
                    cx.notify();
                }
            }))
            .child(drawn)
            .children(veils)
            .children(blocks)
            .children(handles)
            .children(lines)
            .children(cut_line)
            .children(skim)
            .children(snapped)
            .children(close_gap);
        let playhead = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(x(doc.t) - p(1.))
            .w(p(2.))
            .bg(th.text)
            .child(
                div()
                    .id("ed-playhead")
                    .absolute()
                    .top_0()
                    .left(px(-11.))
                    .w(px(24.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(th.text)
                    .cursor_pointer()
                    .occlude()
                    .tooltip(hint(&th, "Cortar en el cabezal (S)"))
                    .child(icon("scissors", 14., th.chip_on_text))
                    .on_click(cx.listener(|this, _, _, cx| this.split_here(cx))),
            );
        let ctx = self.ctx.as_ref().map(|ctx| self.ctx_menu(ctx, cx));
        let entity = cx.entity();
        div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h(px(lanes_height + 32. + 6.))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        if view.get().size.width != bounds.size.width {
                            let entity = entity.clone();
                            cx.defer(move |cx| entity.update(cx, |_, cx| cx.notify()));
                        }
                        view.set(bounds);
                    },
                    |_, _, _, _| (),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                // Los tiradores sobresalen un poco de los extremos.
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-13.))
                    .right(px(-13.))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(13.) - scroll)
                            .w(p(w))
                            .flex()
                            .flex_col()
                            .child(ruler)
                            .child(lanes)
                            .child(playhead),
                    ),
            )
            .children(ctx)
    }

    fn open_ctx(&mut self, sel: Sel, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.select(sel, cx);
        self.ctx = Some(Context2 {
            t: self.time_at(event.position.x),
            at: event.position,
        });
        cx.notify();
    }

    fn ctx_menu(&self, ctx: &Context2, cx: &mut Context<Self>) -> Deferred {
        let th = self.th;
        let doc = self.open.as_ref().map(|o| &o.doc);
        let gap = doc.is_some_and(|d| matches!(d.sel, Sel::Gap(..)));
        let blocked = doc.is_some_and(Doc::cant_remove);
        let t = ctx.t;
        let item = |id: &'static str, name: &str, text: &'static str, letter: &'static str| {
            menu_item(&th, id)
                .px(px(10.))
                .py(px(9.))
                .gap(px(10.))
                .child(icon(name, 15., pale(&th)))
                .child(div().flex_1().child(text))
                .child(mono(letter, 11., th.muted))
        };
        let menu = div()
            .id("ed-ctx")
            .flex()
            .flex_col()
            .w(px(230.))
            .p(px(5.))
            .rounded(px(13.))
            .bg(th.menu)
            .border_1()
            .border_color(th.ghost_border)
            .shadow(shadow())
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.ctx = None;
                cx.notify();
            }))
            .child(
                item("ed-ctx-split", "scissors", "Cortar aquí", "S").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.act(cx, |doc| {
                            let (lane, t) = (doc.sel.lane(), doc.snap_to(t, None).0);
                            doc.split_at(lane, t);
                        });
                    },
                )),
            )
            .child(
                item(
                    "ed-ctx-remove",
                    "trash",
                    if gap {
                        "Cerrar hueco"
                    } else {
                        "Quitar fragmento"
                    },
                    "Supr",
                )
                .when(blocked, |d| d.opacity(0.4))
                .when(!blocked, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::remove_selected)))
                }),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(1.))
                    .mx(px(6.))
                    .my(px(4.))
                    .bg(th.line),
            )
            .child(
                item("ed-ctx-reset", "reset", "Restablecer esta pista", "").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.act(cx, |doc| {
                            let lane = doc.sel.lane();
                            doc.reset_lane(lane);
                        });
                    },
                )),
            );
        deferred(
            anchored()
                .position(ctx.at)
                .snap_to_window_with_margin(px(8.))
                .child(menu),
        )
        .with_priority(3)
    }
}
