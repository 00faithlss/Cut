//! La columna «Añadir» y los paneles del proyecto, del texto y del zoom.
use super::super::{
    theme::{hex, hexa, px},
    widgets::{icon, switch},
};
use super::parts::*;
use super::preview::{ratio_key, ratio_name, ratio_size};
use super::{Add, Editor, Open};
use crate::editor::{
    items::{CLOSER, COLORS, Font as Letter, MOTIONS, SIZES},
    job,
    model::{self, Bars, CROP_ZOOMS, Doc, Fit, RATIOS, Sel, TONES, Tone},
    overlay::{SPOTS, Show, UNITS},
};
use gpui::{prelude::*, *};

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn summary(open: &Open) -> String {
    let edit = &open.doc.edit;
    [
        Some(count(edit.video.len(), "fragmento", "fragmentos")),
        (!edit.texts.is_empty()).then(|| count(edit.texts.len(), "texto", "textos")),
        (!edit.zooms.is_empty()).then(|| count(edit.zooms.len(), "zoom", "zooms")),
        (!edit.markers.is_empty()).then(|| count(edit.markers.len(), "marcador", "marcadores")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

impl Editor {
    pub(super) fn rail(&self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let keys = self
            .open
            .as_ref()
            .filter(|open| open.has_keys())
            .map(|open| open.doc.edit.keys.show == Show::On);
        let item = |id: &'static str,
                    name: &str,
                    lines: &[&'static str],
                    tip: &'static str,
                    kind: Add,
                    cx: &mut Context<Self>| {
            let (hover, text) = (th.nav_on, th.text);
            let lit = kind == Add::Keys && keys == Some(true);
            let ink = if lit { th.accent } else { pale(&th) };
            div()
                .id(id)
                .flex()
                .flex_col()
                .flex_shrink()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .w(px(64.))
                .h(px(64.))
                .min_h(px(50.))
                .rounded(px(14.))
                .text_size(px(11.))
                .line_height(relative(1.15))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(text))
                .child(icon(name, 20., ink))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .children(lines.iter().map(|line| div().child(*line))),
                )
                .tooltip(hint(&th, tip))
                .on_click(cx.listener(move |this, _, _, cx| this.add(kind, cx)))
        };
        panel(&th)
            .flex_none()
            .w(px(76.))
            .items_center()
            .gap(px(4.))
            .pt(px(14.))
            .pb(px(6.))
            .overflow_hidden()
            .child(
                mono("AÑADIR", 10., th.muted)
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .pb(px(4.)),
            )
            .child(item(
                "ed-add-text",
                "text",
                &["Texto"],
                "Texto en el cabezal (T)",
                Add::Text,
                cx,
            ))
            .child(item(
                "ed-add-zoom",
                "zoom_in",
                &["Zoom"],
                "Zoom en el cabezal (Z)",
                Add::Zoom,
                cx,
            ))
            .child(item(
                "ed-add-slow",
                "clock",
                &["Cámara", "lenta"],
                "3 s en cámara lenta alrededor del cabezal",
                Add::Slow,
                cx,
            ))
            .child(item(
                "ed-add-freeze",
                "freeze",
                &["Congelar"],
                "Deja quieta la imagen del cabezal durante 2 s (H)",
                Add::Freeze,
                cx,
            ))
            .child(item(
                "ed-add-marker",
                "flag",
                &["Marcador"],
                "Marcador en el cabezal (M) · [ y ] saltan entre marcadores",
                Add::Marker,
                cx,
            ))
            .when_some(keys, |d, _| {
                d.child(item(
                    "ed-add-keys",
                    "keyboard",
                    &["Teclas"],
                    "Muestra o quita el teclado y el mouse de la partida",
                    Add::Keys,
                    cx,
                ))
            })
    }

    /// Un título con su control debajo.
    pub(super) fn block(title: impl Into<SharedString>, content: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
            .child(content)
    }

    /// Interruptor con título y explicación; toda la fila responde al clic.
    pub(super) fn switch_row(
        &self,
        id: &'static str,
        title: &'static str,
        text: &'static str,
        on: bool,
    ) -> Stateful<Div> {
        let th = self.th;
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(14.))
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(note(&th, text)),
            )
            .child(switch(&th, (id, 1usize), on))
    }

    pub(super) fn remove_button(
        &self,
        id: &'static str,
        label: &'static str,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let th = self.th;
        let hover = th.danger_soft();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .h(px(42.))
            .rounded(px(12.))
            .bg(th.danger_tint())
            .border_1()
            .border_color(th.danger_edge())
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(th.danger())
            .whitespace_nowrap()
            .child(icon("trash", 15., th.danger()))
            .child(label)
            .when(blocked, |d| d.opacity(0.4))
            .when(!blocked, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::remove_selected)))
            })
    }

    // ---------- proyecto ----------

    pub(super) fn project_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let framing = open.framing;
        let (fade_in, fade_out) = (open.doc.edit.fade_in, open.doc.edit.fade_out);
        let total = model::clock(open.doc.edit.total());
        let (what, dims) = (summary(open), open.out_dims());
        let tiles: Vec<_> = (0..RATIOS.len())
            .map(|i| {
                let on = framing.ratio == i;
                let (w, h) = ratio_size(open, i);
                let hover = th.hover;
                div()
                    .id(("ed-ratio", i))
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .w(relative(0.316))
                    .pt(px(12.))
                    .pb(px(10.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(if on { th.accent } else { veil(&th, 0.08) })
                    .bg(if on {
                        hexa(super::theme::ACCENT, 0.08)
                    } else {
                        sunk(&th, 0.25)
                    })
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .cursor_pointer()
                    .tooltip(hint(&th, RATIOS[i].usage))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(30.))
                            .child(shape(&th, w, h, 26., on)),
                    )
                    .child(mono(ratio_key(open, i), 12., th.text).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(th.muted)
                            .child(ratio_name(open, i)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(open) = &mut this.open {
                            open.framing.pick(i);
                        }
                        cx.notify();
                    }))
            })
            .collect();
        let has_keys = open.has_keys();
        let untouched = open.doc.untouched() && !framing.changed();
        let frame = framing.changed().then(|| self.framing_block(cx));
        let tone = self.tone_block(cx);
        let keys = has_keys.then(|| self.keys_block(cx));
        let fades = [
            self.fade(
                "ed-vfade-in",
                "Al empezar, aparece desde negro en",
                fade_in,
                cx,
                |this, value, cx| this.act(cx, |d| d.change(|e| e.fade_in = value)),
            ),
            self.fade(
                "ed-vfade-out",
                "Al terminar, se apaga a negro en",
                fade_out,
                cx,
                |this, value, cx| this.act(cx, |d| d.change(|e| e.fade_out = value)),
            ),
        ];
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Proyecto"),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child("Nada seleccionado"),
            )
            .children(keys.map(|keys| Self::block("Teclado y mouse", keys).mt(px(22.))))
            .child(
                Self::block(
                    "Proporción",
                    div().flex().flex_wrap().gap(px(7.)).children(tiles),
                )
                .mt(px(22.)),
            )
            .children(frame)
            .child(
                self.section("")
                    .mt(px(22.))
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(th.secondary)
                            .child("Duración del video"),
                    )
                    .child(Self::big(total))
                    .child(
                        div()
                            .mt(px(6.))
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(12.))
                            .text_color(th.muted)
                            .child(what),
                    )
                    .child(mono(format!("Salida {dims}"), 11., th.muted).mt(px(6.))),
            )
            .child(self.section("Color"))
            .child(tone)
            .child(self.section("Aparecer y desaparecer"))
            .children(fades)
            .when(!untouched, |d| {
                d.child(
                    ghost(&th, "ed-start-over", 40., 12.)
                        .w_full()
                        .mt(px(22.))
                        .child(icon("reset", 15., soft(&th)))
                        .child("Empezar de cero")
                        .tooltip(hint(&th, "Quita todos los cambios. Ctrl Z los devuelve."))
                        .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .mt(px(22.))
                    .px(px(14.))
                    .py(px(13.))
                    .rounded(px(14.))
                    .bg(hexa(super::theme::ACCENT, 0.07))
                    .border_1()
                    .border_color(hexa(super::theme::ACCENT, 0.22))
                    .child(icon("bulb", 16., th.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .line_height(relative(1.5))
                            .text_color(pale(&th))
                            .child(
                                "Haz clic en cualquier tramo de abajo para editarlo aquí. Texto, zoom y cámara lenta se añaden desde la columna izquierda, en el cabezal.",
                            ),
                    ),
            )
    }

    fn keys_block(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(keys) = self.open.as_ref().map(|o| o.doc.edit.keys) else {
            return div();
        };
        let on = keys.show == Show::On;
        let show = self
            .switch_row(
                "ed-keys-show",
                "Mostrar en el video",
                "Las teclas y los clics que hiciste en la partida.",
                on,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_keys(cx)));
        if !on {
            return div().child(show);
        }
        let mut shape = Segments::new(
            "ed-keys-shape",
            vec!["Completo".into(), "Compacto".into()],
            usize::from(keys.compact),
        );
        shape.text = 12.;
        let shape = self.segments(shape, cx, |this, i, cx| {
            this.act(cx, |doc| doc.change(|edit| edit.keys.compact = i == 1));
        });
        let sizes = UNITS.iter().map(|unit| unit.1.into()).collect();
        let mut size = Segments::new("ed-keys-size", sizes, keys.size);
        size.text = 12.;
        let size = self.segments(size, cx, |this, i, cx| {
            this.act(cx, |doc| doc.change(|edit| edit.keys.size = i));
        });
        let hover = veil(&th, 0.05);
        let spots = SPOTS.into_iter().enumerate().map(|(i, name)| {
            let on = keys.spot == i;
            div()
                .id(("ed-keys-spot", i))
                .relative()
                .w(relative(0.316))
                .h(px(34.))
                .rounded(px(9.))
                .border_1()
                .border_color(if on { th.accent } else { veil(&th, 0.08) })
                .bg(if on {
                    hexa(super::theme::ACCENT, 0.08)
                } else {
                    sunk(&th, 0.25)
                })
                .when(!on, |d| d.hover(move |s| s.bg(hover)))
                .cursor_pointer()
                .tooltip(hint(&th, name))
                .flex()
                .p(px(6.))
                .map(|d| match i % 3 {
                    0 => d.justify_start(),
                    1 => d.justify_center(),
                    _ => d.justify_end(),
                })
                .map(|d| {
                    if i < 3 {
                        d.items_start()
                    } else {
                        d.items_end()
                    }
                })
                .child(div().w(px(20.)).h(px(8.)).rounded(px(3.)).bg(if on {
                    th.accent
                } else {
                    soft(&th)
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |doc| doc.change(|edit| edit.keys.spot = i));
                }))
        });
        let spots: Vec<_> = spots.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(show)
            .child(shape)
            .child(size)
            .child(div().flex().flex_wrap().gap(px(7.)).children(spots))
    }

    fn tone_block(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(tone) = self.open.as_ref().map(|o| o.doc.edit.tone) else {
            return div();
        };
        let labels = TONES.iter().map(|t| t.1.into()).collect();
        let on = TONES.iter().position(|t| t.0 == tone);
        let mut presets = Segments::new("ed-tone", labels, on.unwrap_or(0));
        presets.text = 12.;
        let presets = self.segments(presets, cx, |this, i, cx| {
            this.act(cx, |doc| doc.change(|edit| edit.tone = TONES[i].0));
        });
        type Part = fn(&mut Tone) -> &mut i32;
        let parts: [(&str, i32, Part); 3] = [
            ("Luz", tone.light, |t| &mut t.light),
            ("Contraste", tone.contrast, |t| &mut t.contrast),
            ("Color", tone.color, |t| &mut t.color),
        ];
        let rows = parts
            .into_iter()
            .enumerate()
            .map(|(n, (label, value, part))| {
                let step =
                    |id: &'static str, name: &'static str, by: i32, cx: &mut Context<Self>| {
                        let free = (value + by).abs() <= 100;
                        tool(&th, (id, n), 28., 8., name, 15., free).when(free, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |doc| {
                                    doc.change(|edit| *part(&mut edit.tone) = value + by);
                                });
                            }))
                        })
                    };
                div()
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(th.secondary)
                            .child(label),
                    )
                    .child(step("ed-tone-less", "minus", -5, cx))
                    .child(
                        mono(format!("{value:+}").replace("+0", "0"), 12., th.text)
                            .w(px(48.))
                            .text_center(),
                    )
                    .child(step("ed-tone-more", "plus", 5, cx))
            });
        let rows: Vec<_> = rows.collect();
        div()
            .mt(px(10.))
            .child(presets)
            .child(div().mt(px(6.)).children(rows))
    }

    fn framing_block(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(framing) = self.open.as_ref().map(|o| o.framing) else {
            return div();
        };
        let fit = Segments::new(
            "ed-fit",
            vec!["Llenar".into(), "Ajustar".into(), "Estirar".into()],
            match framing.fit {
                Fit::Crop => 0,
                Fit::Whole => 1,
                Fit::Stretch => 2,
            },
        );
        let fit = self.segments(fit, cx, |this, i, _| {
            if let Some(open) = &mut this.open {
                open.framing.fit = [Fit::Crop, Fit::Whole, Fit::Stretch][i];
            }
        });
        let text = match framing.fit {
            Fit::Crop => {
                "Llena el cuadro y recorta lo que sobra. Arrastra el recuadro en la vista previa para elegir qué se ve."
            }
            Fit::Whole => "Muestra el video completo con franjas.",
            Fit::Stretch => "Deforma la imagen hasta llenar el cuadro.",
        };
        let more = match framing.fit {
            Fit::Crop => {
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
                Some(
                    div()
                        .flex()
                        .gap(px(8.))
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
                                    mono(
                                        format!("{}%", (framing.zoom * 100.).round()),
                                        12.,
                                        th.text,
                                    )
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
                            ghost(&th, "ed-center", 36., 11.)
                                .flex_1()
                                .child("Centrar")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(open) = &mut this.open {
                                        open.framing.pan = (0.5, 0.5);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            }
            Fit::Whole => {
                let bars = Segments::new(
                    "ed-bars",
                    vec!["Negro".into(), "Desenfocado".into()],
                    usize::from(framing.bars == Bars::Blur),
                );
                Some(self.segments(bars, cx, |this, i, _| {
                    if let Some(open) = &mut this.open {
                        open.framing.bars = [Bars::Black, Bars::Blur][i];
                    }
                }))
            }
            Fit::Stretch => None,
        };
        Self::block(
            "Encuadre",
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(fit)
                .children(more)
                .child(note(&th, text)),
        )
        .mt(px(22.))
    }

    // ---------- texto ----------

    /// El campo muestra el texto seleccionado, también después de deshacer.
    pub(super) fn sync_text(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let Sel::Text(i) = open.doc.sel else { return };
        let Some(text) = open.doc.edit.texts.get(i) else {
            return;
        };
        if self.text_field.read(cx).text() != text.text {
            let text = text.text.clone();
            self.text_field.update(cx, |field, cx| field.set(text, cx));
        }
    }

    fn span_text(at: f64, until: f64) -> String {
        format!("{} → {}", model::clock(at), model::clock(until))
    }

    pub(super) fn text_panel(&mut self, i: usize, window: &Window, cx: &mut Context<Self>) -> Div {
        self.sync_text(cx);
        let th = self.th;
        let text = self.open.as_ref().and_then(|o| o.doc.edit.texts.get(i));
        let Some(text) = text.cloned() else {
            return div();
        };
        let writing = self.text_field.read(cx).focused(window);
        let head = self.title(
            "text",
            "Texto".into(),
            Self::span_text(text.at, text.until()),
        );
        let field = div()
            .flex()
            .items_center()
            .h(px(44.))
            .px(px(14.))
            .rounded(px(12.))
            .bg(sunk(&th, 0.35))
            .border_1()
            .border_color(if writing { th.accent } else { th.ghost_border })
            .text_size(px(14.))
            .child(self.text_field.clone());
        let labels = SIZES.iter().map(|s| s.1.into()).collect();
        let size = Segments::new("ed-text-size", labels, text.size);
        let size = self.segments(size, cx, |this, i, cx| {
            this.restyle(cx, |text| text.size = i);
        });
        let letter = Segments::new(
            "ed-text-font",
            vec!["Títulos".into(), "Mono".into()],
            usize::from(text.font == Letter::Mono),
        );
        let letter = self.segments(letter, cx, |this, i, cx| {
            this.restyle(cx, |text| text.font = [Letter::Title, Letter::Mono][i]);
        });
        let labels = MOTIONS.iter().map(|m| m.1.into()).collect();
        let on = MOTIONS.iter().position(|m| m.0 == text.motion).unwrap_or(0);
        let mut motion = Segments::new("ed-text-motion", labels, on);
        motion.text = 12.;
        let motion = self.segments(motion, cx, |this, i, cx| {
            this.restyle(cx, |text| text.motion = MOTIONS[i].0);
        });
        let known = COLORS.iter().position(|c| c.0 == text.color);
        // El aro naranja va separado del color para que se note sobre el naranja.
        let ring = |on: bool| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(34.))
                .h(px(34.))
                .rounded_full()
                .border_2()
                .border_color(if on { th.accent } else { none() })
        };
        let swatches: Vec<_> = COLORS
            .iter()
            .enumerate()
            .map(|(n, &(color, name))| {
                ring(known == Some(n))
                    .id(("ed-color", n))
                    .cursor_pointer()
                    .tooltip(hint(&th, name))
                    .child(
                        div()
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_full()
                            .bg(hex(color))
                            .border_1()
                            .border_color(veil(&th, 0.2)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.restyle(cx, |text| text.color = color);
                    }))
            })
            .collect();
        let current = text.color;
        let custom = ring(known.is_none())
            .id("ed-color-other")
            .cursor_pointer()
            .tooltip(hint(&th, "Otro color…"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(26.))
                    .h(px(26.))
                    .rounded_full()
                    .border_1()
                    .border_color(veil(&th, 0.2))
                    .map(|d| match known {
                        Some(_) => d.bg(veil(&th, 0.05)).child(icon("plus", 14., th.text)),
                        None => d.bg(hex(current)),
                    }),
            )
            .on_click(cx.listener(move |this, _, _, _| {
                job::color(this.hwnd, current, this.tx.clone());
            }));
        let colors = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Color")
                    .child(mono(format!("#{current:06X}"), 11., th.muted)),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mx(px(-2.))
                    .children(swatches)
                    .child(custom),
            );
        let back = text.back;
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(head)
            .child(Self::block("Texto", field))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(Self::block("Tamaño", size))
                    .child(Self::block("Letra", letter)),
            )
            .child(colors)
            .child(Self::block("Entrada", motion))
            .child(
                self.switch_row(
                    "ed-text-back",
                    "Fondo detrás del texto",
                    "Se lee sobre cualquier escena.",
                    back,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.restyle(cx, |text| text.back = !back);
                })),
            )
            .child(note(
                &th,
                "Arrastra el texto en la vista previa para moverlo. Sus bordes en la pista cambian cuándo aparece.",
            ))
            .child(self.remove_button("ed-text-remove", "Quitar texto", false, cx))
    }

    // ---------- zoom ----------

    pub(super) fn zoom_panel(&mut self, i: usize, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let zoom = self.open.as_ref().and_then(|o| o.doc.edit.zooms.get(i));
        let Some(zoom) = zoom.copied() else {
            return div();
        };
        let labels = CLOSER.iter().map(|c| c.1.into()).collect();
        let on = CLOSER.iter().position(|c| c.0 == zoom.times).unwrap_or(1);
        let mut times = Segments::new("ed-zoom-times", labels, on);
        times.mono = true;
        times.text = 11.;
        let times = self.segments(times, cx, |this, i, cx| {
            this.rezoom(cx, |zoom| {
                zoom.times = CLOSER[i].0;
                zoom.place(zoom.x, zoom.y);
            });
        });
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(self.title(
                "zoom_in",
                "Zoom".into(),
                Self::span_text(zoom.at, zoom.until()),
            ))
            .child(Self::block(
                "Acercamiento",
                div().flex().flex_col().gap(px(8.)).child(times).child(note(
                    &th,
                    "Mueve el recuadro naranja en la vista previa para elegir qué parte se ve.",
                )),
            ))
            .child(
                self.switch_row(
                    "ed-zoom-ease",
                    "Entrada suave",
                    "Acerca en 0,4 s en vez de saltar.",
                    zoom.ease,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.rezoom(cx, |z| z.ease = !zoom.ease);
                })),
            )
            .child(self.remove_button("ed-zoom-remove", "Quitar zoom", false, cx))
    }
}
