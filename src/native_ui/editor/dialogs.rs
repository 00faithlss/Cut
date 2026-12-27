//! The export dialog and the question before losing changes.
use super::super::{
    theme::{self, hex, hexa, px},
    widgets::icon,
};
use super::parts::*;
use super::preview::{ratio_key, ratio_name, ratio_size};
use super::smooth::Pane;
use super::{Editor, Leave, Status};
use crate::editor::{
    job,
    model::{self, AudioOut, BITRATES, FPS, Fit, Lane, MAX_MB, Preset, RES},
    overlay::Show,
    shell,
};
use crate::lang::{Label, text};
use gpui::{prelude::*, *};
use windows::Win32::Foundation::HWND;

const PRESETS: [(Preset, Label, Label); 3] = [
    (
        Preset::Original,
        text("Sin pérdida", "Lossless"),
        text(
            "Igual que el original. Se exporta en segundos.",
            "Same as the original. Exports in seconds.",
        ),
    ),
    (
        Preset::Light,
        text("Liviano", "Lightweight"),
        text(
            "No pasa del tamaño que elijas. Ideal para Discord.",
            "Stays under the size you choose. Ideal for Discord.",
        ),
    ),
    (
        Preset::Social,
        text("Vertical para redes", "Vertical for social"),
        text(
            "9:16 recortado a 1080 × 1920 para TikTok y Shorts.",
            "9:16 cropped to 1080 × 1920 for TikTok and Shorts.",
        ),
    ),
];

impl Editor {
    pub(super) fn scrim(&self, id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(self.th.modal_scrim)
            .occlude()
    }

    pub(super) fn sheet(&self, width: f32) -> Div {
        let th = self.th;
        div()
            .flex()
            .flex_col()
            .w(px(width))
            .max_h_full()
            .rounded(px(26.))
            .bg(hex(if th.light { 0xFFFFFF } else { 0x131312 }))
            .border_1()
            .border_color(th.ghost_border)
            .shadow(shadow())
    }

    pub(super) fn close_button(&self, id: &'static str) -> Stateful<Div> {
        ghost(&self.th, id, 34., 11.)
            .w(px(34.))
            .child(icon("x", 15., soft(&self.th)))
    }

    pub(super) fn confirm_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.th;
        let Some(confirm) = self.confirm.clone() else {
            return div().into_any_element();
        };
        let busy = confirm.busy;
        let switch = matches!(confirm.then, Leave::Switch(_));
        let (title, leave_label) = match (busy, switch) {
            (true, _) => (
                tr!(
                    "La exportación sigue en curso",
                    "The export is still running"
                ),
                tr!("Cancelar exportación y salir", "Cancel export and quit"),
            ),
            (_, true) => (
                tr!("No se pudo guardar tu edición", "Couldn't save your edit"),
                tr!("Cambiar sin exportar", "Switch without exporting"),
            ),
            _ => (
                tr!("No se pudo guardar tu edición", "Couldn't save your edit"),
                tr!("Salir sin exportar", "Quit without exporting"),
            ),
        };
        let body = if busy {
            tr!(
                "Si sales ahora se cancela y el archivo no se guarda. Faltan unos segundos.",
                "If you quit now, it's canceled and the file isn't saved. Just a few seconds left."
            )
            .to_owned()
        } else {
            trf!(
                "Cut no pudo escribir en su carpeta de datos, quizá por falta de espacio. Si {} ahora, tus cortes y ajustes se pierden.",
                "Cut couldn't write to its data folder, maybe because the disk is full. If you {} now, your cuts and adjustments are lost.",
                if switch {
                    tr!("cambias de clip", "switch clips")
                } else {
                    tr!("sales", "quit")
                }
            )
        };
        let changes = self.open.as_ref().map(|o| o.changes()).unwrap_or_default();
        let name = self
            .open
            .as_ref()
            .map_or(String::new(), |o| o.clip.file_name());
        let then = confirm.then.clone();
        let later = confirm.then;
        let stay = |this: &mut Self, cx: &mut Context<Self>| {
            this.confirm = None;
            cx.notify();
        };
        self.scrim("ed-confirm")
            .child(
                self.sheet(540.)
                    .p(px(28.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .child(badge(&th, "alert", 46., 14., 22.))
                            .child(
                                self.close_button("ed-confirm-x")
                                    .on_click(cx.listener(move |this, _, _, cx| stay(this, cx))),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(20.))
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .text_size(px(13.))
                            .line_height(relative(1.6))
                            .text_color(th.secondary)
                            .child(body),
                    )
                    .when(!busy, |d| {
                        d.child(
                            div()
                                .mt(px(18.))
                                .pb(px(8.))
                                .rounded(px(16.))
                                .bg(sunk(&th, 0.3))
                                .border_1()
                                .border_color(th.card_border)
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(5.))
                                        .px(px(16.))
                                        .pt(px(12.))
                                        .pb(px(6.))
                                        .text_size(px(12.))
                                        .text_color(th.muted)
                                        .child(tr!(
                                            "Cambios sin exportar en",
                                            "Unexported changes in"
                                        ))
                                        .child(
                                            mono(name, 12., soft(&th))
                                                .flex_1()
                                                .min_w(px(0.))
                                                .truncate(),
                                        ),
                                )
                                .children(changes.into_iter().map(|text| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .px(px(16.))
                                        .py(px(8.))
                                        .text_size(px(13.))
                                        .text_color(soft(&th))
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(px(5.))
                                                .h(px(5.))
                                                .rounded_full()
                                                .bg(th.accent),
                                        )
                                        .child(div().flex_1().min_w(px(0.)).child(text))
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .mt(px(22.))
                            .child(
                                ghost(&th, "ed-leave", 46., 14.)
                                    .px(px(16.))
                                    .bg(none())
                                    .border_color(hexa(0xFF8A4C, 0.35))
                                    .text_color(th.accent_text)
                                    .text_size(px(13.))
                                    .child(leave_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.leave(then.clone(), cx);
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                ghost(&th, "ed-stay", 46., 14.)
                                    .px(px(16.))
                                    .text_size(px(13.))
                                    .child(if busy {
                                        tr!("Esperar", "Wait")
                                    } else {
                                        tr!("Seguir editando", "Keep editing")
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| stay(this, cx))),
                            )
                            .when(!busy, |d| {
                                d.child(
                                    cta(&th, "ed-export-first", 46., 14.)
                                        .px(px(18.))
                                        .gap(px(8.))
                                        .text_size(px(13.))
                                        .child(icon("upload", 16., th.on_accent))
                                        .child(tr!("Exportar primero", "Export first"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm = None;
                                            this.open_export(cx);
                                            this.after = Some(later.clone());
                                        })),
                                )
                            }),
                    )
                    .child(
                        note(
                            &th,
                            tr!("Esc vuelve al editor.", "Esc returns to the editor."),
                        )
                        .mt(px(16.))
                        .text_center(),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn export_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.th;
        self.probe_copy();
        let body = match &self.status {
            Status::Ready => self.export_ready(cx),
            Status::Exporting(at) => {
                let at = *at;
                self.export_running(at, cx)
            }
            Status::Done { name, details } => {
                let (name, details) = (name.clone(), details.clone());
                self.export_done(name, details, cx)
            }
        };
        self.scrim("ed-export-scrim")
            .on_key_down(cx.listener(Self::key))
            .child(
                self.sheet(620.)
                    .id("ed-export-sheet")
                    .overflow_hidden()
                    .track_scroll(&self.sheet_scroll)
                    .on_scroll_wheel(cx.listener(|this, event, window, cx| {
                        this.wheel(Pane::Sheet, event, window, cx);
                    }))
                    .p(px(28.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr!("Exportar recorte", "Export clip")),
                            )
                            .child(self.close_button("ed-export-x").on_click(
                                cx.listener(|this, _, window, cx| this.close_export(window, cx)),
                            )),
                    )
                    .child(body.flex_none()),
            )
            .text_color(th.text)
            .into_any_element()
    }

    fn row(&self, label: &'static str, content: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_none()
                    .w(px(112.))
                    .text_size(px(13.))
                    .text_color(self.th.secondary)
                    .child(label),
            )
            .child(div().flex_1().min_w(px(0.)).child(content))
    }

    fn export_ready(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let light = th.light;
        self.name_field.update(cx, |field, _| field.light = light);
        let Some(open) = &self.open else { return div() };
        let settings = open.settings;
        let recorded = open.clip.recorded;
        let edit = &open.doc.edit;
        let total = edit.total();
        let framing = open.framing;
        let again = settings.reencode(&framing) || !self.copyable;
        let source = if again { recorded.as_h264() } else { recorded };
        let eff = settings.effective(source, total);
        let (rw, rh) = ratio_size(open, framing.ratio);
        let ratio = (
            ratio_key(open, framing.ratio),
            ratio_name(open, framing.ratio),
        );
        let fit = match (framing.changed(), framing.fit) {
            (false, _) => tr!("sin cambios", "unchanged"),
            (_, Fit::Crop) => tr!("recortado", "cropped"),
            (_, Fit::Whole) => tr!("completo con franjas", "full with bars"),
            (_, Fit::Stretch) => tr!("estirado", "stretched"),
        };
        let dims = open.out_dims();
        let holes = model::gaps(&edit.video);
        let fragments = edit.video.len();
        let added = edit.video.iter().any(|s| s.media.is_some());
        let effects = !edit.texts.is_empty() || !edit.zooms.is_empty();
        let lane = |on: bool| {
            edit.tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.on == on)
                .map(|(i, _)| open.doc.lane_name(Lane::Audio(i)).to_owned())
                .collect::<Vec<_>>()
        };
        let (included, excluded) = (lane(true), lane(false));
        let notes = trf!(
            "Original = como se grabó: {}p · {} FPS · {} Mb/s. {}{}",
            "Original = as recorded: {}p · {} FPS · {} Mb/s. {}{}",
            recorded.short(),
            recorded.fps,
            model::decimal(recorded.mbps),
            if included.is_empty() {
                tr!("Sin audio.", "No audio.").into()
            } else {
                trf!("Entran: {}.", "Included: {}.", included.join(", "))
            },
            if excluded.is_empty() {
                String::new()
            } else {
                trf!(" Silenciadas: {}.", " Muted: {}.", excluded.join(", "))
            }
        );
        let mut reasons = Vec::new();
        if settings.preset == Preset::Light {
            reasons.push(tr!("elegiste un tamaño máximo", "you chose a maximum size"));
        } else if settings.res != 0 || settings.fps != 0 || settings.br != 0 {
            reasons.push(tr!("cambiaste la calidad", "you changed the quality"));
        }
        if framing.changed() {
            reasons.push(tr!(
                "cambiaste la proporción",
                "you changed the aspect ratio"
            ));
        }
        if added {
            reasons.push(tr!(
                "agregaste video al montaje",
                "you added video to the edit"
            ));
        }
        if effects {
            reasons.push(tr!("agregaste texto o zoom", "you added text or zoom"));
        }
        if edit.video.iter().any(|s| s.speed != 1.) {
            reasons.push(tr!("cambiaste la velocidad", "you changed the speed"));
        }
        if edit.video.iter().any(|s| s.hold.is_some()) {
            reasons.push(tr!("congelaste la imagen", "you froze the image"));
        }
        if !edit.tone.neutral() {
            reasons.push(tr!("ajustaste el color", "you adjusted the color"));
        }
        if edit.keys.show == Show::On && open.has_keys() {
            reasons.push(tr!(
                "muestras el teclado y el mouse",
                "you're showing the keyboard and mouse"
            ));
        }
        if edit.fade_in > 0. || edit.fade_out > 0. {
            reasons.push(tr!("agregaste un fundido", "you added a fade"));
        }
        let reasons = match &reasons[..] {
            [] => String::new(),
            [one] => (*one).to_owned(),
            [most @ .., last] => trf!("{} y {last}", "{} and {last}", most.join(", ")),
        };
        let speed = match (again, reasons.is_empty()) {
            (false, _) => tr!("Todo en Original: el video se copia tal cual, así que se exporta en segundos y sin perder calidad.", "Everything set to Original: the video is copied as is, so it exports in seconds with no quality loss.").to_owned(),
            (_, true) => tr!("Cut vuelve a codificar el video para respetar los cortes y efectos. Tarda más, y puedes seguir jugando mientras tanto.", "Cut re-encodes the video to keep your cuts and effects. It takes longer, and you can keep playing in the meantime.").into(),
            _ => trf!("Como {}, Cut vuelve a codificar el video. Tarda más, y puedes seguir jugando mientras tanto.", "Because {}, Cut re-encodes the video. It takes longer, and you can keep playing in the meantime.", reasons),
        };
        let gap_text = match &holes[..] {
            [] => None,
            [gap] => Some(trf!(
                "Queda 1 hueco de {}: se verá en negro.",
                "There's 1 gap of {}: it will show as black.",
                model::short(gap.len())
            )),
            many => Some(trf!(
                "Quedan {} huecos: se verán en negro.",
                "There are {} gaps: they will show as black.",
                many.len()
            )),
        };
        let light_note = if eff.low {
            trf!(
                "El recorte es largo para {} MB y se vería con poca calidad. Prueba un tamaño mayor o acórtalo.",
                "The clip is too long for {} MB and would look poor. Try a larger size or shorten it.",
                settings.max_mb
            )
        } else {
            trf!(
                "Cut busca la mejor imagen que entra en {} MB, hasta {}p · {} FPS. Codifica el clip más de una vez para aprovechar todo el espacio.",
                "Cut finds the best picture that fits in {} MB, up to {}p · {} FPS. It encodes the clip more than once to use all the space.",
                settings.max_mb,
                eff.h,
                eff.fps
            )
        };

        let options = |list: &[u32], limit: u32| -> Vec<u32> {
            std::iter::once(0)
                .chain(list.iter().copied().filter(|v| *v < limit))
                .collect()
        };
        let res = options(&RES, recorded.short());
        let fps = options(&FPS, recorded.fps);
        let br = options(&BITRATES, u32::MAX);
        let text = |list: &[u32], suffix: &str| -> Vec<SharedString> {
            list.iter()
                .map(|v| match v {
                    0 => "Original".into(),
                    v => format!("{v}{suffix}").into(),
                })
                .collect()
        };
        let index = |list: &[u32], value: u32| list.iter().position(|v| *v == value).unwrap_or(0);
        let group = |id, labels, on, mono| Segments {
            height: 34.,
            pad: 4.,
            mono,
            ..Segments::new(id, labels, on)
        };
        let mut rows = Vec::new();
        if settings.preset != Preset::Light {
            let control = group("ed-res", text(&res, "p"), index(&res, settings.res), true);
            let values = res.clone();
            let control = self.segments(control, cx, move |this, i, _| {
                if let Some(open) = &mut this.open {
                    open.settings.res = values[i];
                    open.settings.preset = Preset::Custom;
                }
            });
            rows.push(self.row(tr!("Resolución", "Resolution"), control));
            let control = group("ed-fps", text(&fps, ""), index(&fps, settings.fps), true);
            let values = fps.clone();
            let control = self.segments(control, cx, move |this, i, _| {
                if let Some(open) = &mut this.open {
                    open.settings.fps = values[i];
                    open.settings.preset = Preset::Custom;
                }
            });
            rows.push(self.row(tr!("Fotogramas", "Frame rate"), control));
            let control = group("ed-br", text(&br, " Mb/s"), index(&br, settings.br), true);
            let values = br.clone();
            let control = self.segments(control, cx, move |this, i, _| {
                if let Some(open) = &mut this.open {
                    open.settings.br = values[i];
                    open.settings.preset = Preset::Custom;
                }
            });
            rows.push(self.row(tr!("Calidad", "Quality"), control));
        }
        let control = group(
            "ed-audio",
            vec![
                tr!("Mezcla en una pista", "Mixed on one track").into(),
                tr!("Una pista por fuente", "One track per source").into(),
            ],
            usize::from(settings.audio == AudioOut::PerSource),
            false,
        );
        let control = self.segments(control, cx, |this, i, _| {
            if let Some(open) = &mut this.open {
                open.settings.audio = if i == 0 {
                    AudioOut::Mix
                } else {
                    AudioOut::PerSource
                };
            }
        });
        rows.push(self.row("Audio", control));
        let max = (settings.preset == Preset::Light).then(|| {
            let control = group(
                "ed-max",
                MAX_MB.iter().map(|m| format!("{m} MB").into()).collect(),
                index(&MAX_MB, settings.max_mb),
                true,
            );
            let control = self.segments(control, cx, |this, i, _| {
                if let Some(open) = &mut this.open {
                    open.settings.max_mb = MAX_MB[i];
                }
            });
            div()
                .mt(px(16.))
                .child(self.row(tr!("Tamaño máximo", "Maximum size"), control))
                .child(note(&th, light_note).mt(px(8.)).ml(px(128.)))
        });
        let presets: Vec<_> = PRESETS
            .iter()
            .enumerate()
            .map(|(i, &(preset, title, desc))| {
                let on = settings.preset == preset;
                let hover = th.hover;
                div()
                    .id(("ed-preset", i))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(if on {
                        hexa(theme::ACCENT, 0.55)
                    } else {
                        th.card_border
                    })
                    .bg(if on {
                        hexa(theme::ACCENT, 0.08)
                    } else {
                        sunk(&th, 0.25)
                    })
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.get()),
                    )
                    .child(note(&th, desc.get()).line_height(relative(1.4)))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_preset(preset, cx)))
            })
            .collect();
        let tile = |label: &'static str, value: String| {
            div()
                .flex_1()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(14.))
                .bg(sunk(&th, 0.3))
                .border_1()
                .border_color(th.field_border)
                .child(div().text_size(px(11.)).text_color(th.muted).child(label))
                .child(
                    mono(value, 15., th.text)
                        .mt(px(4.))
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap(),
                )
        };
        let label = |text: &'static str| {
            div()
                .mt(px(22.))
                .text_size(px(13.))
                .text_color(th.secondary)
                .child(text)
        };
        let warn = if again { th.warn_text } else { th.muted };
        let folder = self.output.to_string_lossy().into_owned();
        div()
            .child(label(tr!("Nombre del archivo", "File name")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(42.))
                    .mt(px(8.))
                    .px(px(12.))
                    .rounded(px(12.))
                    .bg(sunk(&th, 0.35))
                    .border_1()
                    .border_color(th.ghost_border)
                    .font_family(theme::mono())
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(self.name_field.clone()),
                    )
                    .child(div().text_color(th.muted).child(".mp4")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .mt(px(12.))
                    .child(icon("folder", 16., th.muted))
                    .child(
                        mono(folder, 12., soft(&th))
                            .flex_1()
                            .min_w(px(0.))
                            .truncate(),
                    )
                    .child(
                        ghost(&th, "ed-folder", 32., 10.)
                            .px(px(12.))
                            .child(tr!("Cambiar…", "Change…"))
                            .on_click(cx.listener(|this, _, _, _| {
                                job::folder(this.hwnd, this.output.clone(), this.tx.clone());
                            })),
                    ),
            )
            .child(label(tr!("Preparar para", "Prepare for")))
            .child(div().flex().gap(px(8.)).mt(px(8.)).children(presets))
            .children(max)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .mt(px(20.))
                    .pt(px(20.))
                    .border_t_1()
                    .border_color(th.line)
                    .child(
                        self.row(
                            tr!("Proporción", "Aspect ratio"),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .h(px(42.))
                                .pl(px(12.))
                                .pr(px(6.))
                                .rounded(px(13.))
                                .bg(sunk(&th, 0.35))
                                .border_1()
                                .border_color(th.field_border)
                                .text_size(px(13.))
                                .child(shape(&th, rw, rh, 16., false))
                                .child(
                                    mono(ratio.0, 13., th.text).font_weight(FontWeight::SEMIBOLD),
                                )
                                .child(format!("· {}", ratio.1))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_color(th.muted)
                                        .child(format!("· {fit}")),
                                )
                                .child(
                                    ghost(&th, "ed-change-ratio", 30., 9.)
                                        .px(px(10.))
                                        .child(tr!("Cambiar", "Change"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_export(window, cx);
                                            this.select(model::Sel::None, cx);
                                        })),
                                ),
                        ),
                    )
                    .children(rows)
                    .child(note(&th, notes).ml(px(128.))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(20.))
                    .child(tile(tr!("Duración", "Length"), model::clock(total)))
                    .child(tile(
                        tr!("Tamaño estimado", "Estimated size"),
                        model::size_text(eff.mb),
                    ))
                    .child(tile(
                        if settings.preset == Preset::Light {
                            tr!("Salida máxima", "Maximum output")
                        } else {
                            tr!("Salida MP4", "MP4 output")
                        },
                        dims,
                    )),
            )
            .when_some(gap_text, |d, text| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .mt(px(12.))
                        .px(px(14.))
                        .py(px(12.))
                        .rounded(px(14.))
                        .bg(hexa(theme::ACCENT, 0.08))
                        .border_1()
                        .border_color(th.accent_edge)
                        .child(icon("alert", 15., th.accent))
                        .child(div().flex_1().min_w(px(0.)).text_size(px(12.)).child(text))
                        .child(
                            ghost(&th, "ed-close-gaps", 32., 10.)
                                .px(px(12.))
                                .child(tr!("Cerrar huecos del video", "Close video gaps"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.act(cx, |doc| doc.close_all_gaps(Lane::Video));
                                })),
                        ),
                )
            })
            .when(holes.is_empty() && fragments > 1, |d| {
                d.child(
                    note(
                        &th,
                        trf!(
                            "Los {fragments} fragmentos del video van unidos en un solo archivo.",
                            "The {fragments} video segments are joined into a single file."
                        ),
                    )
                    .mt(px(12.)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(icon("info", 15., warn).mt(px(2.)))
                    .child(note(&th, speed).flex_1().min_w(px(0.)).text_color(warn)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(22.))
                    .child(
                        ghost(&th, "ed-export-cancel", 46., 14.)
                            .px(px(18.))
                            .text_size(px(13.))
                            .child(tr!("Cancelar", "Cancel"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_export(window, cx)),
                            ),
                    )
                    .child(
                        cta(&th, "ed-export-go", 46., 14.)
                            .px(px(20.))
                            .text_size(px(14.))
                            .child(icon("upload", 17., th.on_accent))
                            .child(tr!("Exportar", "Export"))
                            .on_click(cx.listener(|this, _, _, cx| this.start_export(cx))),
                    ),
            )
    }

    fn export_running(&self, at: f64, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let lit = (at * 40.).round() as usize;
        let name = format!("{}.mp4", self.name_field.read(cx).text());
        let text = self.open.as_ref().map_or(String::new(), |open| {
            let eff = open
                .settings
                .effective(open.clip.recorded.as_h264(), open.doc.edit.total());
            if open.settings.preset == Preset::Light {
                return trf!(
                    "Buscando la mejor calidad que entra en {} MB. La captura de Cut sigue activa.", "Finding the best quality that fits in {} MB. Cut's capture stays on.",
                    open.settings.max_mb
                );
            }
            if open.settings.reencode(&open.framing) || !self.copyable {
                trf!(
                    "Volviendo a codificar a {} · {} FPS · {} Mb/s. La captura de Cut sigue activa.", "Re-encoding to {} · {} FPS · {} Mb/s. Cut's capture stays on.",
                    open.out_dims(),
                    eff.fps,
                    model::decimal(eff.br)
                )
            } else {
                tr!("Copiando el video sin recodificar. La captura de Cut sigue activa.", "Copying the video without re-encoding. Cut's capture stays on.").into()
            }
        });
        div()
            .mt(px(24.))
            .child(mono(name, 12., soft(&th)).truncate())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mt(px(18.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr!("Exportando…", "Exporting…"))
                    .child(mono(
                        trf!("{} %", "{}%", (at * 100.).round()),
                        14.,
                        th.accent_text,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(3.))
                    .mt(px(12.))
                    .children((0..40).map(|i| {
                        div().flex_1().h(px(20.)).rounded(px(2.)).bg(if i >= lit {
                            th.tile_off
                        } else if i < 24 {
                            hex(0xFF8A4C)
                        } else {
                            th.accent
                        })
                    })),
            )
            .child(note(&th, text).mt(px(14.)))
            .child(
                div().flex().justify_end().mt(px(20.)).child(
                    ghost(&th, "ed-stop", 42., 13.)
                        .px(px(16.))
                        .text_size(px(13.))
                        .child(tr!("Cancelar exportación", "Cancel export"))
                        .on_click(cx.listener(|this, _, _, _| this.cancel_export())),
                ),
            )
    }

    fn export_done(&self, name: String, details: String, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let total = self.open.as_ref().map_or(0., |open| open.doc.edit.total());
        let copied = self.copied;
        let main = match &self.after {
            Some(Leave::Switch(_)) => tr!("Abrir el otro clip", "Open the other clip"),
            Some(Leave::Close) => tr!("Cerrar el editor", "Close the editor"),
            None => tr!("Seguir editando", "Keep editing"),
        };
        div()
            .mt(px(24.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(32.))
                            .h(px(32.))
                            .rounded_full()
                            .bg(th.accent)
                            .child(icon("check", 17., th.on_accent)),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!("Recorte guardado", "Clip saved")),
                    ),
            )
            .child(
                div()
                    .mt(px(14.))
                    .px(px(16.))
                    .py(px(14.))
                    .rounded(px(14.))
                    .bg(sunk(&th, 0.3))
                    .border_1()
                    .border_color(th.field_border)
                    .child(mono(name, 12., soft(&th)).truncate())
                    .child(
                        mono(
                            format!("{} · {details}", model::clock(total)),
                            11.,
                            th.muted,
                        )
                        .mt(px(6.)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(20.))
                    .child(
                        toggle(&th, "ed-copy", copied)
                            .h(px(42.))
                            .px(px(16.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .when(!copied, |d| d.text_color(soft(&th)))
                            .child(icon(
                                "copy",
                                16.,
                                if copied { th.accent_text } else { soft(&th) },
                            ))
                            .child(if copied {
                                tr!("Copiado: pégalo donde quieras", "Copied: paste it anywhere")
                            } else {
                                tr!("Copiar archivo", "Copy file")
                            })
                            .tooltip(hint(
                                &th,
                                tr!("Copia el archivo para pegarlo en Discord, WhatsApp o una carpeta", "Copies the file so you can paste it in Discord, WhatsApp, or a folder"),
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some(path) = &this.exported else { return };
                                match shell::copy(HWND(this.hwnd as *mut _), path) {
                                    Ok(()) => this.copied = true,
                                    Err(error) => this.fail(error.to_string()),
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        ghost(&th, "ed-reveal", 42., 13.)
                            .px(px(16.))
                            .text_size(px(13.))
                            .child(icon("folder", 16., soft(&th)))
                            .child(tr!("Mostrar en carpeta", "Show in folder"))
                            .on_click(cx.listener(|this, _, _, _| {
                                if let Some(path) = this.exported.clone() {
                                    job::reveal(path, this.tx.clone());
                                }
                            })),
                    )
                    .child(
                        div()
                            .id("ed-done")
                            .flex()
                            .items_center()
                            .h(px(42.))
                            .px(px(18.))
                            .rounded(px(13.))
                            .bg(th.chip_on)
                            .text_color(th.chip_on_text)
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .child(main)
                            .on_click(cx.listener(|this, _, window, cx| match this.after.take() {
                                Some(then) => this.leave(then, cx),
                                None => this.close_export(window, cx),
                            })),
                    ),
            )
    }
}
