//! Right panel: what is selected on the timeline.
use super::super::{
    theme::{self, px},
    widgets::{self, icon, switch},
};
use super::parts::*;
use super::smooth::Pane;
use super::{Drag, Editor};
use crate::editor::{
    clip::Kind,
    model::{self, Doc, FADES, Lane, SPEEDS, Sel, Side},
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

impl Editor {
    pub(super) fn inspector(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let th = self.th;
        let content = match self.open.as_ref().map(|o| o.doc.sel) {
            Some(Sel::Gap(lane, i)) => self.gap_panel(lane, i, cx),
            Some(Sel::Fragment(Lane::Audio(track), i)) => self.audio_panel(track, i, cx),
            Some(Sel::Fragment(Lane::Video, i)) => self.fragment_panel(i, cx),
            Some(Sel::Text(i)) => self.text_panel(i, window, cx),
            Some(Sel::Zoom(i)) => self.zoom_panel(i, cx),
            Some(Sel::None) => self.project_panel(cx),
            None => div(),
        };
        panel(&th)
            .id("ed-inspector")
            .flex_none()
            .w(px(328.))
            .min_h(px(0.))
            .p(px(22.))
            .overflow_hidden()
            .track_scroll(&self.side_scroll)
            .on_scroll_wheel(cx.listener(|this, event, window, cx| {
                this.wheel(Pane::Side, event, window, cx);
            }))
            .child(content.flex_none())
    }

    pub(super) fn big(text: String) -> Div {
        div()
            .mt(px(6.))
            .font_family(theme::mono())
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(40.))
            .line_height(relative(1.1))
            .whitespace_nowrap()
            .child(text)
    }

    pub(super) fn section(&self, title: impl Into<SharedString>) -> Div {
        div()
            .mt(px(18.))
            .pt(px(16.))
            .border_t_1()
            .border_color(self.th.line)
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.into())
    }

    pub(super) fn title(&self, name: &'static str, title: String, sub: String) -> Div {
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

    pub(super) fn fade(
        &mut self,
        id: &'static str,
        label: &'static str,
        value: f64,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Editor, f64, &mut Context<Editor>) + 'static,
    ) -> Div {
        let th = self.th;
        let labels = FADES.iter().map(|f| f.1.get().into()).collect();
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

    fn fragment_panel(&mut self, at: usize, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let edit = &open.doc.edit;
        let count = edit.video.len();
        let at = at.min(count - 1);
        let seg = edit.video[at];
        let t = open.doc.t;
        let can_trim = open.doc.trimmable().is_some();
        let inside = can_trim && t > seg.at && t < seg.until();
        let sounds: Vec<_> = edit
            .sound_of(at)
            .into_iter()
            .map(|n| {
                (
                    n,
                    kind_icon(open.kind(n)),
                    open.doc.lane_name(Lane::Audio(n)).to_owned(),
                    edit.tracks[n].on,
                    edit.muted(at, n),
                )
            })
            .collect();
        let head = self.title(
            if seg.hold.is_some() { "freeze" } else { "film" },
            trf!("Fragmento {} de {count}", "Segment {} of {count}", at + 1),
            match seg.hold {
                Some(t) => trf!(
                    "Imagen congelada en {}",
                    "Image frozen at {}",
                    model::clock(t)
                ),
                None => trf!(
                    "{} → {} del clip",
                    "{} → {} of the clip",
                    model::clock(seg.start),
                    model::clock(seg.end)
                ),
            },
        );
        let (back, ahead) = (open.doc.can_move(false), open.doc.can_move(true));
        let trim = |id: &'static str, side: Side, tip: &'static str, cx: &mut Context<Self>| {
            let color = soft(&th);
            ghost(&th, id, 40., 12.)
                .flex_1()
                .tooltip(hint(&th, tip))
                .map(|d| match side {
                    Side::In => d
                        .child(icon("cut_before", 16., color))
                        .child(tr!("Antes", "Before"))
                        .child(mono("Q", 11., th.muted)),
                    Side::Out => d
                        .child(tr!("Después", "After"))
                        .child(icon("cut_after", 16., color))
                        .child(mono("W", 11., th.muted)),
                })
                .when(!can_trim, |d| d.opacity(0.4).cursor_default())
                .when(can_trim, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| this.trim_here(side, cx)))
                })
        };
        let trims = div()
            .flex()
            .gap(px(8.))
            .child(trim(
                "ed-trim-in",
                Side::In,
                tr!(
                    "Quita desde el inicio del fragmento hasta el cabezal (Q)",
                    "Removes from the start of the segment to the playhead (Q)"
                ),
                cx,
            ))
            .child(trim(
                "ed-trim-out",
                Side::Out,
                tr!(
                    "Quita desde el cabezal hasta el final del fragmento (W)",
                    "Removes from the playhead to the end of the segment (W)"
                ),
                cx,
            ));
        let rows: Vec<_> = sounds
            .into_iter()
            .map(|(n, kind, name, on, muted)| {
                let heard = on && !muted;
                div()
                    .id(("ed-frag-sound", n))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(8.))
                    .child(icon(kind, 17., if heard { pale(&th) } else { th.faint }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(13.))
                            .text_color(if heard { th.text } else { th.muted })
                            .child(if on {
                                name
                            } else {
                                trf!("{name} · apagada", "{name} · off")
                            }),
                    )
                    .child(switch(&th, ("ed-frag-switch", n), heard))
                    .when(!on, |d| d.opacity(0.5))
                    .when(on, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |doc| doc.set_muted(at, n, !muted));
                            }))
                    })
            })
            .collect();
        let speed = match seg.hold {
            Some(_) => note(
                &th,
                tr!("La imagen se queda quieta y sin el audio del clip. Arrastra sus bordes en la línea de tiempo para que dure más o menos.", "The image stays still, without the clip's audio. Drag its edges on the timeline to make it last longer or shorter."),
            )
            .mt(px(18.)),
            None => self.speed_block(at, !rows.is_empty(), cx),
        };
        let shift = |id: &'static str,
                     label: &'static str,
                     name: &'static str,
                     tip: &'static str,
                     free: bool,
                     forward: bool,
                     cx: &mut Context<Self>| {
            let arrow = icon(name, 15., soft(&th));
            ghost(&th, id, 40., 12.)
                .flex_1()
                .tooltip(hint(&th, tip))
                .map(|d| match forward {
                    false => d.child(arrow).child(label),
                    true => d.child(label).child(arrow),
                })
                .when(!free, |d| d.opacity(0.4).cursor_default())
                .when(free, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |doc| doc.move_fragment(forward));
                    }))
                })
        };
        let order = (count > 1).then(|| {
            Self::block(
                tr!("Mover en el video", "Move in the video"),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(shift(
                        "ed-frag-back",
                        tr!("Antes", "Before"),
                        "frame_prev",
                        tr!(
                            "Cambia de lugar con el fragmento anterior (Ctrl ←)",
                            "Swaps places with the previous segment (Ctrl ←)"
                        ),
                        back,
                        false,
                        cx,
                    ))
                    .child(shift(
                        "ed-frag-ahead",
                        tr!("Después", "After"),
                        "frame_next",
                        tr!(
                            "Cambia de lugar con el fragmento siguiente (Ctrl →)",
                            "Swaps places with the next segment (Ctrl →)"
                        ),
                        ahead,
                        true,
                        cx,
                    )),
            )
            .mt(px(18.))
        });
        div()
            .child(head)
            .child(
                div()
                    .mt(px(22.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child(tr!("Dura en el video", "Length in the video")),
            )
            .child(Self::big(model::clock(seg.len())).when(seg.speed < 1., |d| {
                d.text_color(th.accent_text)
            }))
            .child(
                Self::block(tr!("Recortar en el cabezal", "Trim at the playhead"), trims)
                    .mt(px(22.))
                    .child(note(
                        &th,
                        if inside {
                            tr!("El cabezal está en este fragmento: quita el sobrante y cierra el hueco.", "The playhead is in this segment: removes the excess and closes the gap.")
                        } else if can_trim {
                            tr!("Se recorta el fragmento donde está el cabezal.", "Trims the segment under the playhead.")
                        } else {
                            tr!("Pon el cabezal dentro de un fragmento para usarlos.", "Place the playhead inside a segment to use these.")
                        },
                    )),
            )
            .children(order)
            .child(speed)
            .when(!rows.is_empty(), |d| {
                d.child(self.section(tr!("Audio en este fragmento", "Audio in this segment")))
                    .child(div().mt(px(6.)).children(rows))
            })
            .child(
                self.section("").child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            ghost(&th, "ed-frag-copy", 42., 12.)
                                .w_full()
                                .child(icon("copy", 16., soft(&th)))
                                .child(tr!("Duplicar", "Duplicate"))
                                .child(mono("Ctrl D", 11., th.muted))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.act(cx, Doc::duplicate)),
                                ),
                        )
                        .child(
                            ghost(&th, "ed-frag-split", 42., 12.)
                                .flex_1()
                                .child(icon("split", 16., soft(&th)))
                                .child(tr!("Dividir", "Split"))
                                .child(mono("S", 11., th.muted))
                                .on_click(cx.listener(|this, _, _, cx| this.split_here(cx))),
                        )
                        .child(
                            self.remove_button("ed-frag-remove", tr!("Eliminar", "Delete"), count < 2, cx)
                                .flex_1(),
                        ),
                ),
            )
    }

    fn speed_block(&mut self, at: usize, sound: bool, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let Some(open) = &self.open else { return div() };
        let seg = open.doc.edit.video[at];
        let pitch = open.doc.edit.pitch;
        let fps = open.media(seg.media).recorded.fps;
        let index = SPEEDS.iter().position(|s| s.0 == seg.speed).unwrap_or(3);
        // Sin el signo caben las siete.
        let labels = SPEEDS
            .iter()
            .map(|s| s.1.get().trim_end_matches('×').to_owned().into())
            .collect();
        let mut group = Segments::new("ed-seg-speed", labels, index);
        group.mono = true;
        group.text = 11.;
        let group = self.segments(group, cx, move |this, i, cx| {
            this.act(cx, |doc| doc.set_speed(at, SPEEDS[i].0));
        });
        let left = (f64::from(fps) * seg.speed).round();
        let hint = (seg.speed < 1.).then(|| {
            trf!(
                "Grabado a {fps} FPS, a {} quedan {left} imágenes distintas por segundo.{}",
                "Recorded at {fps} FPS; at {} that leaves {left} distinct frames per second.{}",
                model::speed_label(seg.speed),
                if left < 30. {
                    tr!(
                        " Se verá a saltos: prueba una velocidad más alta.",
                        " It will look choppy: try a higher speed."
                    )
                } else {
                    ""
                }
            )
        });
        div()
            .child(self.section(tr!("Velocidad", "Speed")))
            .child(div().mt(px(10.)).child(group))
            .when_some(hint, |d, text| d.child(note(&th, text).mt(px(10.))))
            .when(seg.speed != 1. && sound, |d| {
                d.child(
                    self.switch_row(
                        "ed-pitch",
                        tr!("Mantener el tono", "Keep the pitch"),
                        tr!(
                            "Las voces no suenan graves ni agudas.",
                            "Voices don't sound deeper or higher."
                        ),
                        pitch,
                    )
                    .mt(px(14.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |doc| doc.change(|e| e.pitch = !pitch));
                    })),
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
            0 => tr!("Al inicio de la pista", "At the start of the track").into(),
            n => trf!(
                "Entre los fragmentos {n} y {}",
                "Between segments {n} and {}",
                n + 1
            ),
        };
        let keep = match lane {
            Lane::Video => tr!(
                "Si lo dejas, ese tramo del video exportado se ve en negro.",
                "If you leave it, that part of the exported video is black."
            ),
            _ => tr!(
                "Si lo dejas, esta pista queda en silencio en ese tramo.",
                "If you leave it, this track is silent in that part."
            ),
        };
        let who = match lane {
            Lane::Video => tr!("el video", "the video"),
            _ => &name,
        };
        let close = trf!(
            "Al cerrarlo, solo {who} se corre: lo que viene después en esta pista se acerca y queda unido. Las demás pistas no se mueven.",
            "Closing it only shifts {who}: what comes next on this track moves closer and joins up. The other tracks don't move."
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
            .child(self.title("close_gap", trf!("Hueco en {name}", "Gap in {name}"), sub))
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child(tr!("Duración", "Length")),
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
                    .child(tr!("Cerrar hueco", "Close gap"))
                    .child(key(&th, tr!("Supr", "Del"), true))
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
                        .child(trf!(
                            "Cerrar los {count} huecos de esta pista",
                            "Close all {count} gaps on this track"
                        ))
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
            tr!("Pista de audio", "Audio track").into(),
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
                            .child(tr!("Volumen", "Volume")),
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
                            .child(tr!("Incluir en el recorte", "Include in the clip")),
                    )
                    .child(note(
                        &th,
                        if on {
                            tr!(
                                "Se escucha en el archivo exportado.",
                                "You'll hear it in the exported file."
                            )
                        } else {
                            tr!(
                                "No entra al archivo exportado.",
                                "Left out of the exported file."
                            )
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
                tr!("Al empezar, sube en", "Fade in at the start over"),
                fade_in,
                cx,
                move |this, value, cx| {
                    this.act(cx, |d| d.change(|e| e.tracks[track].fade_in = value));
                },
            ),
            self.fade(
                "ed-fade-out",
                tr!("Al terminar, baja en", "Fade out at the end over"),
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
                        tr!("Sin fragmentos", "No segments").into()
                    } else {
                        trf!("Fragmento {} de {count}", "Segment {} of {count}", at + 1)
                    })
                    .when(can_match, |d| {
                        d.child(
                            link(&th, "ed-match", tr!("Igualar al video", "Match the video"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.act(cx, |doc| doc.match_video(track))
                                })),
                        )
                    }),
            )
            .when_some(seg, |d, seg| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .mt(px(12.))
                        .child(tile(tr!("Entra", "In"), model::clock(seg.at)))
                        .child(tile(tr!("Sale", "Out"), model::clock(seg.until()))),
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
                tr!("Escuchando solo esta pista", "Hearing only this track")
            } else {
                tr!("Escuchar solo esta pista", "Hear only this track")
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
                            .child(tr!("Volumen suave", "Smooth volume")),
                    )
                    .child(
                        note(
                            &th,
                            tr!("El sonido sube al empezar y baja al terminar cada fragmento, sin cortes bruscos.", "The sound rises at the start and falls at the end of each segment, with no harsh cuts."),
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
