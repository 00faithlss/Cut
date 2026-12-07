//! Right panel: what is selected on the timeline.
use super::super::{
    theme::{self, hexa, px},
    widgets::{self, icon, switch},
};
use super::parts::*;
use super::smooth::Pane;
use super::{Drag, Editor, Open};
use crate::editor::{
    clip::Kind,
    model::{self, FADES, Lane, SPEEDS, Sel, Side},
};
use gpui::{prelude::*, *};

pub(super) fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Discord => "discord",
        Kind::Mic => "mic",
        _ => "game",
    }
}

fn fade_index(value: f64) -> usize {
    FADES.iter().position(|f| f.0 == value).unwrap_or(0)
}

pub(super) fn video_meta(open: &Open) -> String {
    let n = open.doc.edit.video.len();
    let holes = model::gaps(&open.doc.edit.video).len();
    format!(
        "{n} {} · {}",
        if n == 1 { "fragmento" } else { "fragmentos" },
        match holes {
            0 => format!("{} FPS", open.clip.recorded.fps),
            1 => "1 hueco".into(),
            n => format!("{n} huecos"),
        }
    )
}

impl Editor {
    pub(super) fn inspector(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let th = self.th;
        let content = match self.open.as_ref().map(|o| o.doc.sel) {
            Some(Sel::Gap(lane, i)) => self.gap_panel(lane, i, cx),
            Some(Sel::Fragment(Lane::Audio(track), i)) => self.audio_panel(track, i, cx),
            Some(_) => self.video_panel(cx),
            None => div(),
        };
        panel(&th)
            .id("ed-inspector")
            .flex_none()
            .w(px(340.))
            .min_h(px(0.))
            .p(px(22.))
            .overflow_hidden()
            .track_scroll(&self.side_scroll)
            .on_scroll_wheel(cx.listener(|this, event, window, cx| {
                this.wheel(Pane::Side, event, window, cx);
            }))
            .child(content.flex_none())
    }

    fn big(text: String) -> Div {
        div()
            .mt(px(6.))
            .font_family(theme::mono())
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(40.))
            .line_height(relative(1.1))
            .whitespace_nowrap()
            .child(text)
    }

    fn section(&self, title: impl Into<SharedString>) -> Div {
        div()
            .mt(px(18.))
            .pt(px(16.))
            .border_t_1()
            .border_color(self.th.line)
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.into())
    }

    fn title(&self, name: &'static str, title: String, sub: String) -> Div {
        let th = self.th;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(badge(&th, name, 38., 11., 19.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).text_color(th.muted).child(sub)),
            )
    }

    fn fade(
        &mut self,
        id: &'static str,
        label: &'static str,
        value: f64,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Editor, f64, &mut Context<Editor>) + 'static,
    ) -> Div {
        let th = self.th;
        let labels = FADES.iter().map(|f| f.1.into()).collect();
        let group = Segments::new(id, labels, fade_index(value));
        let group = self.segments(group, cx, move |this, i, cx| pick(this, FADES[i].0, cx));
        div()
            .mt(px(12.))
            .child(
                div()
                    .mb(px(6.))
                    .text_size(px(12.))
                    .text_color(th.secondary)
                    .child(label),
            )
            .child(group)
    }

    fn video_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let at = Self::video_index(open);
        let edit = &open.doc.edit;
        let seg = edit.video[at];
        let count = edit.video.len();
        let (fade_in, fade_out) = (edit.fade_in, edit.fade_out);
        let total = model::clock(edit.total());
        let head = self.title("film", "Video".into(), video_meta(open)).child(
            link(&th, "ed-reset-video", "Restablecer").on_click(
                cx.listener(|this, _, _, cx| this.act(cx, |doc| doc.reset_lane(Lane::Video))),
            ),
        );
        let rows: Vec<_> = edit
            .video
            .iter()
            .enumerate()
            .map(|(i, seg)| {
                let on = i == at;
                let start = seg.at;
                let hover = th.hover;
                div()
                    .id(("ed-frag", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if on {
                        hexa(theme::ACCENT, 0.45)
                    } else {
                        none()
                    })
                    .when(on, |d| d.bg(hexa(theme::ACCENT, 0.08)))
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(20.))
                            .h(px(20.))
                            .rounded(px(6.))
                            .bg(if on { th.accent } else { veil(&th, 0.08) })
                            .child(mono(
                                (i + 1).to_string(),
                                11.,
                                if on { th.on_accent } else { th.secondary },
                            )),
                    )
                    .child(
                        mono(
                            format!("{} → {}", model::clock(seg.at), model::clock(seg.until())),
                            12.,
                            th.text,
                        )
                        .flex_1()
                        .whitespace_nowrap(),
                    )
                    .child(mono(model::short(seg.len()), 11., th.muted).whitespace_nowrap())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(Sel::Fragment(Lane::Video, i), cx);
                        this.seek(start, cx);
                    }))
            })
            .collect();
        let mark = |id: &'static str,
                    label: &'static str,
                    value: String,
                    letter: &'static str,
                    side: Side,
                    cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .w(px(44.))
                        .text_size(px(13.))
                        .text_color(th.secondary)
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .h(px(36.))
                        .px(px(12.))
                        .rounded(px(10.))
                        .bg(sunk(&th, 0.35))
                        .border_1()
                        .border_color(th.field_border)
                        .child(mono(value, 13., th.text)),
                )
                .child(
                    ghost(&th, id, 36., 10.)
                        .pl(px(12.))
                        .pr(px(8.))
                        .child("Marcar")
                        .child(key(&th, letter, false))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |doc| {
                                let t = doc.t;
                                doc.mark_edge(Lane::Video, at, side, t);
                            });
                        })),
                )
        };
        let start = mark(
            "ed-mark-in",
            "Inicio",
            model::clock(seg.at),
            "I",
            Side::In,
            cx,
        );
        let end = mark(
            "ed-mark-out",
            "Fin",
            model::clock(seg.until()),
            "O",
            Side::Out,
            cx,
        );
        let speed = self.speed_panel(at, cx);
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
            .child(head)
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child("Duración exportada"),
            )
            .child(Self::big(total))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mt(px(18.))
                    .children(rows),
            )
            .child(self.section(format!("Fragmento {} de {count}", at + 1)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .mt(px(12.))
                    .child(start)
                    .child(end),
            )
            .child(speed)
            .child(self.section("Aparecer y desaparecer"))
            .child(
                note(
                    &th,
                    "En vez de empezar y terminar de golpe, la imagen sale de negro y vuelve a negro poco a poco.",
                )
                .mt(px(4.)),
            )
            .children(fades)
            .child(
                note(
                    &th,
                    "Selecciona un hueco al inicio o entre fragmentos y pulsa Supr para cerrarlo. Solo se mueve esa pista.",
                )
                .mt(px(18.)),
            )
    }

    /// Velocidad del fragmento y qué pasa con su audio.
    fn speed_panel(&mut self, at: usize, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let edit = &open.doc.edit;
        let seg = edit.video[at];
        let (pitch, muted, sound) = (edit.pitch, edit.muted(at), edit.has_sound(at));
        let fps = open.media(seg.media).recorded.fps;
        let index = SPEEDS.iter().position(|s| s.0 == seg.speed).unwrap_or(2);
        let labels = SPEEDS.iter().map(|s| s.1.into()).collect();
        let mut group = Segments::new("ed-seg-speed", labels, index);
        group.mono = true;
        group.text = 11.;
        let group = self.segments(group, cx, move |this, i, cx| {
            this.act(cx, |doc| doc.set_speed(at, SPEEDS[i].0));
        });
        let tile = |label: &'static str, value: f64, color: Hsla| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.))
                .py(px(10.))
                .px(px(14.))
                .rounded(px(12.))
                .bg(sunk(&th, 0.30))
                .border_1()
                .border_color(th.field_border)
                .child(div().text_size(px(11.)).text_color(th.muted).child(label))
                .child(mono(model::clock(value), 15., color))
        };
        let row = |id: &'static str, title: &'static str, text: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(14.))
                .py(px(8.))
                .cursor_pointer()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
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
        };
        let left = (f64::from(fps) * seg.speed).round();
        let hint = (seg.speed < 1.).then(|| {
            format!(
                "Grabado a {fps} FPS, a {} quedan {left} imágenes distintas por segundo.{}",
                model::speed_label(seg.speed),
                if left < 30. {
                    " Se verá a saltos: prueba una velocidad más alta."
                } else {
                    ""
                }
            )
        });
        div()
            .child(self.section("Velocidad"))
            .child(div().mt(px(10.)).child(group))
            .when(seg.speed != 1., |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .mt(px(12.))
                        .child(tile("En el clip", seg.end - seg.start, th.text))
                        .child(tile(
                            "En el video",
                            seg.len(),
                            if seg.speed < 1. {
                                th.accent_text
                            } else {
                                th.text
                            },
                        )),
                )
            })
            .when_some(hint, |d, text| d.child(note(&th, text).mt(px(10.))))
            .when(sound, |d| {
                d.child(
                    div()
                        .mt(px(10.))
                        .when(seg.speed != 1. && !muted, |d| {
                            d.child(
                                row(
                                    "ed-pitch",
                                    "Mantener el tono",
                                    "Las voces no suenan graves ni agudas.",
                                    pitch,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.act(cx, |doc| doc.change(|e| e.pitch = !pitch));
                                    },
                                )),
                            )
                        })
                        .child(
                            row(
                                "ed-seg-mute",
                                "Silenciar el tramo",
                                "Útil en cámara lenta: solo imagen.",
                                muted,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.act(cx, |doc| doc.set_muted(at, !muted));
                                },
                            )),
                        ),
                )
            })
    }

    fn gap_panel(&mut self, lane: Lane, i: usize, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let gaps = model::gaps(open.doc.edit.segs(lane));
        let Some(gap) = gaps.get(i) else { return div() };
        let name = open.doc.lane_name(lane).to_owned();
        let sub = match gap.next {
            0 => "Al inicio de la pista".into(),
            n => format!("Entre los fragmentos {n} y {}", n + 1),
        };
        let keep = match lane {
            Lane::Video => "Si lo dejas, ese tramo del video exportado se ve en negro.",
            _ => "Si lo dejas, esta pista queda en silencio en ese tramo.",
        };
        let who = match lane {
            Lane::Video => "el video",
            _ => &name,
        };
        let close = format!(
            "Al cerrarlo, solo {who} se corre: lo que viene después en esta pista se acerca y queda unido. Las demás pistas no se mueven."
        );
        let line = |name: &str, color: Hsla, text: String| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(icon(name, 15., color).mt(px(2.)))
                .child(
                    note(&th, text)
                        .flex_1()
                        .min_w(px(0.))
                        .text_color(th.secondary),
                )
        };
        let count = gaps.len();
        div()
            .child(self.title("close_gap", format!("Hueco en {name}"), sub))
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child("Duración"),
            )
            .child(Self::big(model::short(gap.len())))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .mt(px(20.))
                    .p(px(14.))
                    .rounded(px(14.))
                    .bg(sunk(&th, 0.25))
                    .border_1()
                    .border_color(th.field_border)
                    .child(line("info", th.muted, keep.into()))
                    .child(line("close_gap", th.accent, close)),
            )
            .child(
                cta(&th, "ed-gap-close", 46., 14.)
                    .w_full()
                    .mt(px(18.))
                    .text_size(px(14.))
                    .child(icon("close_gap", 16., th.on_accent))
                    .child("Cerrar hueco")
                    .child(key(&th, "Supr", true))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |doc| doc.close_gap(lane, i));
                    })),
            )
            .when(count > 1, |d| {
                d.child(
                    ghost(&th, "ed-gaps-close", 42., 13.)
                        .w_full()
                        .mt(px(8.))
                        .text_size(px(13.))
                        .child(format!("Cerrar los {count} huecos de esta pista"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |doc| doc.close_all_gaps(lane));
                        })),
                )
            })
    }

    fn audio_panel(&mut self, track: usize, i: usize, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let Some(lane) = open.doc.edit.tracks.get(track) else {
            return div();
        };
        let (on, vol) = (lane.on, lane.vol);
        let (fade_in, fade_out) = (lane.fade_in, lane.fade_out);
        let count = lane.segs.len();
        let at = i.min(count.saturating_sub(1));
        let seg = lane.segs.get(at).copied();
        let media = lane.origin.as_ref().map(|o| o.media);
        let can_match = open.doc.edit.video.iter().any(|s| s.media == media);
        let dim = if on { 1. } else { 0.45 };
        let head = self.title(
            kind_icon(open.kind(track)),
            open.doc.lane_name(Lane::Audio(track)).into(),
            "Pista de audio".into(),
        );
        let solo = self.solo == Some(track);
        let lit = (usize::from(vol) * 32 + 100) / 200;
        let tiles = (0..32).map(|n| {
            let filled = n < lit;
            let middle = n == 15;
            div()
                .flex_1()
                .h(px(if middle {
                    28.
                } else if filled {
                    20.
                } else {
                    14.
                }))
                .rounded(px(3.))
                .bg(if filled {
                    if n + 1 == lit { th.accent } else { th.text }
                } else if middle {
                    veil(&th, 0.25)
                } else {
                    veil(&th, 0.07)
                })
        });
        let scale = |text: &'static str| mono(text, 11., th.muted);
        let volume = div()
            .mt(px(20.))
            .opacity(dim)
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child("Volumen"),
                    )
                    .child(mono(format!("{vol}%"), 20., th.text).font_weight(FontWeight::MEDIUM)),
            )
            .child(
                div()
                    .id("ed-volume")
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .h(px(28.))
                    .mt(px(12.))
                    .cursor_pointer()
                    .children(tiles)
                    .child(measure(&self.volume_area))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.begin_gesture();
                            this.drag = Some(Drag::Volume);
                            this.volume_to(event.position.x);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mt(px(6.))
                    .child(scale("0%"))
                    .child(scale("100%"))
                    .child(scale("200%")),
            );
        let include = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .mt(px(20.))
            .p(px(14.))
            .rounded(px(14.))
            .bg(sunk(&th, 0.25))
            .border_1()
            .border_color(th.field_border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Incluir en el recorte"),
                    )
                    .child(note(
                        &th,
                        if on {
                            "Se escucha en el archivo exportado."
                        } else {
                            "No entra al archivo exportado."
                        },
                    )),
            )
            .child(
                widgets::switch(&th, ("ed-include", track), on)
                    .on_click(cx.listener(move |this, _, _, cx| this.mute(track, cx))),
            );
        let fades = [
            self.fade(
                "ed-fade-in",
                "Al empezar, sube en",
                fade_in,
                cx,
                move |this, value, cx| {
                    this.act(cx, |d| d.change(|e| e.tracks[track].fade_in = value));
                },
            ),
            self.fade(
                "ed-fade-out",
                "Al terminar, baja en",
                fade_out,
                cx,
                move |this, value, cx| {
                    this.act(cx, |d| d.change(|e| e.tracks[track].fade_out = value));
                },
            ),
        ];
        let tile = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(4.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(sunk(&th, 0.35))
                .border_1()
                .border_color(th.field_border)
                .child(div().text_size(px(11.)).text_color(th.muted).child(label))
                .child(mono(value, 13., th.text))
        };
        let fragment = div()
            .mt(px(22.))
            .pt(px(18.))
            .border_t_1()
            .border_color(th.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if count == 0 {
                        "Sin fragmentos".into()
                    } else {
                        format!("Fragmento {} de {count}", at + 1)
                    })
                    .when(can_match, |d| {
                        d.child(
                            link(&th, "ed-match", "Igualar al video").on_click(cx.listener(
                                move |this, _, _, cx| this.act(cx, |doc| doc.match_video(track)),
                            )),
                        )
                    }),
            )
            .when_some(seg, |d, seg| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .mt(px(12.))
                        .child(tile("Entra", model::clock(seg.at)))
                        .child(tile("Sale", model::clock(seg.until()))),
                )
            });
        let listen = toggle(&th, "ed-solo", solo)
            .w_full()
            .h(px(42.))
            .mt(px(22.))
            .rounded(px(13.))
            .text_size(px(13.))
            .when(!solo, |d| d.text_color(soft(&th)))
            .child(icon(
                "sound",
                16.,
                if solo { th.accent_text } else { soft(&th) },
            ))
            .child(if solo {
                "Escuchando solo esta pista"
            } else {
                "Escuchar solo esta pista"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.solo = (this.solo != Some(track)).then_some(track);
                cx.notify();
            }));
        div()
            .child(head)
            .child(include)
            .child(volume)
            .child(
                div()
                    .mt(px(20.))
                    .opacity(dim)
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Volumen suave"),
                    )
                    .child(
                        note(
                            &th,
                            "El sonido sube al empezar y baja al terminar cada fragmento, sin cortes bruscos.",
                        )
                        .mt(px(4.)),
                    )
                    .children(fades),
            )
            .child(fragment)
            .child(listen)
    }

    pub(super) fn mute(&mut self, track: usize, cx: &mut Context<Self>) {
        self.act(cx, |doc| {
            doc.change(|edit| edit.tracks[track].on = !edit.tracks[track].on);
        });
    }
}
