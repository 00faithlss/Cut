//! Pestaña Ajustes: una sección a la vez, con un buscador (ver `finder`).
use super::theme::px;
use super::{
    Select, Shortcut, Slider, Studio,
    clips::{DURATION_LABELS, DURATIONS, set_duration},
    finder::{SECTIONS, Section},
    motion,
    preferences::Preferences,
    theme::{self, Theme},
    widgets::{Cap, card, ghost, h1, h2, icon, keycap, mark, spinner, switch},
};
use crate::{
    controller::Command as C,
    editor::overlay::{SPOTS, UNITS},
    lang::Language,
    updates::Check,
};
use gpui::{prelude::*, *};
use std::time::Duration;

/// El clip corto ofrece las primeras duraciones del replay.
const SHORT_DURATIONS: usize = 4;

fn set_short_duration(s: &mut Studio, i: usize) {
    s.prefs.short_seconds = DURATIONS[i];
    s.persist();
}

/// "30 s" o "2 min".
fn duration(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds / 60)
    }
}

fn set_theme(s: &mut Studio, i: usize) {
    match i {
        0 => {
            s.prefs.system = false;
            s.prefs.light = false;
        }
        1 => {
            s.prefs.system = false;
            s.prefs.light = true;
        }
        _ => s.prefs.system = true,
    }
    s.light = s.prefs.is_light();
    s.persist();
}

const LANGUAGES: [Language; 3] = [Language::System, Language::Spanish, Language::English];

fn set_language(s: &mut Studio, i: usize) {
    s.prefs.language = LANGUAGES[i];
    s.persist();
    s.controller.send(C::Language(s.prefs.language));
    s.sync_language();
}

/// Aplica un cambio de las teclas y se lo pasa a la grabación en curso.
fn change_keys(s: &mut Studio, change: impl FnOnce(&mut Preferences)) {
    change(&mut s.prefs);
    s.persist();
    s.controller.send(C::Keys(s.prefs.keys_mode()));
}

/// Las posiciones del teclado, colocadas como en la pantalla.
fn keys_spots(th: &Theme, spot: usize, cx: &mut Context<Studio>) -> Div {
    let row = |from: usize, cx: &mut Context<Studio>| {
        let spots = SPOTS
            .iter()
            .map(|name| name.get())
            .enumerate()
            .skip(from)
            .take(3);
        let cells = spots.map(|(i, name)| {
            let on = spot.min(SPOTS.len() - 1) == i;
            let text = th.text;
            div()
                .id(("keys-spot", i))
                .tab_stop(true)
                .flex_1()
                .min_w(px(0.))
                .h(px(48.))
                .px(px(12.))
                .flex()
                .map(|d| match i % 3 {
                    0 => d.justify_start(),
                    1 => d.justify_center(),
                    _ => d.justify_end(),
                })
                .items_center()
                .rounded(px(10.))
                .border_1()
                .border_color(if on { th.accent } else { th.line })
                .bg(th.field)
                .text_size(px(12.))
                .font_weight(if on {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if on { th.text } else { th.secondary })
                .cursor_pointer()
                .when(!on, |d| d.hover(move |s| s.text_color(text)))
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    change_keys(this, |prefs| prefs.keys_look.spot = i);
                    cx.notify();
                }))
        });
        div().flex().gap(px(6.)).children(cells.collect::<Vec<_>>())
    };
    let (top, bottom) = (row(0, cx), row(3, cx));
    div().flex().flex_col().gap(px(6.)).child(top).child(bottom)
}

impl Studio {
    fn section_title(&self, th: &Theme, title: &'static str, note: Option<&'static str>) -> Div {
        div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(12.))
            .child(h2(title))
            .when_some(note, |d, note| {
                d.child(div().text_size(px(12.)).text_color(th.muted).child(note))
            })
    }

    pub(super) fn setting_row(
        &self,
        th: &Theme,
        id: &'static str,
        label: &'static str,
        desc: &'static str,
        on: bool,
        last: bool,
    ) -> Stateful<Div> {
        let row = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(16.))
            .cursor_pointer()
            .when(!last, |d| d.border_b_1().border_color(th.line))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .child(div().text_size(px(12.)).text_color(th.muted).child(desc)),
            )
            .child(switch(th, (id, 1usize), on));
        self.lit(th, id, row)
    }

    fn shortcuts_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let capturing = self.editing;
        let ptt = self.state.settings.push_to_talk;
        let short = self.prefs.short_key;
        let replay = self.state.profile.seconds;
        // El clip corto nunca dura más que el replay.
        let short_seconds = self.prefs.short_seconds.min(replay);
        let save_label: SharedString = if capturing == Some(Shortcut::Save) {
            tr!("Pulsa…", "Press…").into()
        } else {
            self.state.hotkey.label().into()
        };
        let short_label: SharedString = if capturing == Some(Shortcut::Short) {
            tr!("Pulsa…", "Press…").into()
        } else {
            short
                .or(self.prefs.short_last)
                .map_or(tr!("Sin tecla", "No key").into(), |b| b.label().into())
        };
        let record = self.prefs.record_key;
        let record_label: SharedString = if capturing == Some(Shortcut::Record) {
            tr!("Pulsa…", "Press…").into()
        } else {
            record
                .or(self.prefs.record_last)
                .map_or(tr!("Sin tecla", "No key").into(), |b| b.label().into())
        };
        let shot = self.prefs.shot_key;
        let shot_label: SharedString = if capturing == Some(Shortcut::Shot) {
            tr!("Pulsa…", "Press…").into()
        } else {
            shot.or(self.prefs.shot_last)
                .map_or(tr!("Sin tecla", "No key").into(), |b| b.label().into())
        };
        let index = |seconds: u64| {
            DURATIONS
                .iter()
                .rposition(|value| *value <= seconds)
                .unwrap_or(0)
        };
        let long_segments = self.segmented(
            th,
            "seg-key-long",
            DURATION_LABELS.iter().map(|s| s.to_string()).collect(),
            index(replay),
            true,
            34.,
            13.,
            false,
            set_duration,
            cx,
        );
        self.seg_last.insert("seg-key-short", index(replay));
        let short_segments = self.segmented(
            th,
            "seg-key-short",
            DURATION_LABELS[..SHORT_DURATIONS]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            index(short_seconds).min(SHORT_DURATIONS - 1),
            true,
            34.,
            13.,
            false,
            set_short_duration,
            cx,
        );
        let duration_row = |label: &'static str, segments: Div| {
            div()
                .flex()
                .items_center()
                .mt(px(12.))
                .pl(px(38.))
                .child(
                    div()
                        .w(px(118.))
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(th.secondary)
                        .child(label),
                )
                // Ancho mínimo para los seis valores: sin él, el selector se encogía al ancho
                // del atajo de arriba y las duraciones se montaban unas sobre otras.
                .child(div().flex_1().min_w(px(400.)).child(segments))
        };
        let texts = |title: &'static str, note: String| {
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().text_size(px(12.)).text_color(th.muted).child(note))
        };
        let talk_label: SharedString = if capturing == Some(Shortcut::Talk) {
            tr!("Pulsa…", "Press…").into()
        } else {
            ptt.or(self.last_talk)
                .map_or(tr!("Sin tecla", "No key").into(), |b| b.label().into())
        };
        let hint: SharedString = if capturing.is_some() {
            tr!(
                "Mantén las teclas o botones juntos y suelta para asignar. Esc cancela.",
                "Hold the keys or buttons together and release to assign. Esc cancels."
            )
            .into()
        } else if !self.flash.is_empty() {
            self.flash.clone()
        } else {
            tr!(
                "Haz clic en un atajo para cambiarlo.",
                "Click a shortcut to change it."
            )
            .into()
        };
        let hint_color = if capturing.is_some() {
            th.accent_text
        } else if !self.flash.is_empty() {
            th.text
        } else {
            th.muted
        };
        card(th)
            .p(px(28.))
            .child(self.section_title(th, tr!("Atajos", "Shortcuts"), Some(tr!("Funcionan con Cut en segundo plano o dentro del juego.", "They work with Cut in the background or while in game."))))
            .child(self.lit(th, "cap-save", div()
                    .pt(px(16.))
                    .pb(px(14.))
                    .mt(px(4.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(icon("save", 22., th.meter_hi))
                            .child(texts(
                                tr!("Guardar clip", "Save clip"),
                                trf!("Guarda los últimos {} del replay.", "Saves the last {} of the replay.", duration(replay)),
                            ))
                            .child(
                                div()
                                    .id("cap-save")
                                    .cursor_pointer()
                                    .child(keycap(
                                        th,
                                        save_label,
                                        if capturing == Some(Shortcut::Save) { Cap::Active } else { Cap::Plain },
                                        true,
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.begin_edit(Shortcut::Save);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(duration_row(tr!("Duración", "Length"), long_segments)),
            ))
            .child(self.lit(th, "cap-short", div()
                    .pt(px(16.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(icon("clock", 22., if short.is_some() { th.meter_hi } else { th.muted }))
                            .child(texts(
                                tr!("Guardar clip corto", "Save short clip"),
                                trf!(
                                    "Guarda solo los últimos {}, para jugadas rápidas.", "Saves only the last {}, for quick plays.",
                                    duration(short_seconds)
                                ),
                            ))
                            .child(switch(th, "short-switch", short.is_some()).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.toggle_extra(Shortcut::Short);
                                    cx.notify();
                                },
                            )))
                            .child(
                                div()
                                    .id("cap-short")
                                    .when(short.is_some(), |d| d.cursor_pointer())
                                    .child(keycap(
                                        th,
                                        short_label,
                                        if capturing == Some(Shortcut::Short) { Cap::Active } else { Cap::Plain },
                                        short.is_some() || capturing == Some(Shortcut::Short),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.prefs.short_key.is_some() {
                                            this.begin_edit(Shortcut::Short);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .when(short.is_some(), |d| {
                        d.child(duration_row(tr!("Duración corta", "Short length"), short_segments))
                    }),
            ))
            .child(self.lit(th, "cap-record", div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(icon("film", 22., if record.is_some() { th.meter_hi } else { th.muted }))
                    .child(texts(
                        tr!("Grabación manual", "Manual recording"),
                        tr!("Pulsa para empezar a grabar y otra vez para guardar.", "Press to start recording and again to save.").into(),
                    ))
                    .child(switch(th, "record-switch", record.is_some()).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_extra(Shortcut::Record);
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .id("cap-record")
                            .when(record.is_some(), |d| d.cursor_pointer())
                            .child(keycap(
                                th,
                                record_label,
                                if capturing == Some(Shortcut::Record) { Cap::Active } else { Cap::Plain },
                                record.is_some() || capturing == Some(Shortcut::Record),
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.prefs.record_key.is_some() {
                                    this.begin_edit(Shortcut::Record);
                                    cx.notify();
                                }
                            })),
                    ),
            ))
            .child(self.lit(th, "cap-shot", div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(icon("camera", 22., if shot.is_some() { th.meter_hi } else { th.muted }))
                    .child(texts(
                        tr!("Sacar pantallazo", "Take screenshot"),
                        tr!("Guarda un PNG de lo que capturas. Su carpeta se cambia en Clips.", "Saves a PNG of what you're capturing. Change its folder in Clips.").into(),
                    ))
                    .child(switch(th, "shot-switch", shot.is_some()).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_extra(Shortcut::Shot);
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .id("cap-shot")
                            .when(shot.is_some(), |d| d.cursor_pointer())
                            .child(keycap(
                                th,
                                shot_label,
                                if capturing == Some(Shortcut::Shot) { Cap::Active } else { Cap::Plain },
                                shot.is_some() || capturing == Some(Shortcut::Shot),
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.prefs.shot_key.is_some() {
                                    this.begin_edit(Shortcut::Shot);
                                    cx.notify();
                                }
                            })),
                    ),
            ))
            .child(self.lit(th, "cap-talk", div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(14.))
                    .child(icon("mic", 22., if ptt.is_some() { th.accent } else { th.muted }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Pulsar para hablar", "Push to talk")))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(relative(1.4))
                                    .text_color(th.muted)
                                    .child(tr!("Tu voz entra al clip mientras mantienes las teclas o botones asignados. Combina teclado y mouse; Esc cancela la asignación.", "Your voice is recorded while you hold the assigned keys or buttons. You can combine keyboard and mouse; Esc cancels the assignment.")),
                            ),
                    )
                    .child(switch(th, "talk-switch", ptt.is_some()).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_talk();
                        cx.notify();
                    })))
                    .child(
                        div()
                            .id("cap-talk")
                            .when(ptt.is_some(), |d| d.cursor_pointer())
                            .child(keycap(
                                th,
                                talk_label,
                                if capturing == Some(Shortcut::Talk) { Cap::Active } else { Cap::Talk },
                                ptt.is_some() || capturing == Some(Shortcut::Talk),
                            ).max_w(px(280.)).h_auto().min_h(px(44.)).py(px(10.)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.state.settings.push_to_talk.is_some() {
                                    this.begin_edit(Shortcut::Talk);
                                    cx.notify();
                                }
                            })),
                    ),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(18.))
                    .text_size(px(12.))
                    .text_color(hint_color)
                    .when(capturing.is_some(), |d| {
                        d.child(div().w(px(7.)).h(px(14.)).rounded(px(2.)).bg(th.accent).with_animation(
                            "caret",
                            Animation::new(Duration::from_millis(1000)).repeat(),
                            |el, t| el.opacity(if t < 0.5 { 1. } else { 0.2 }),
                        ))
                    })
                    .child(hint),
            )
    }

    fn microphone_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let volume = self.slider_value(Slider::Mic);
        let lit = ((volume as f32 / 200.) * 40.).round() as usize;
        let device: String = self
            .state
            .devices
            .devices
            .iter()
            .find(|d| d.id == self.state.settings.device)
            .map(|d| d.label.clone())
            .unwrap_or_else(|| tr!("Predeterminado", "Default").into());
        let mic_gain = self.gain("mic");
        let (mono, noise) = (
            self.state.settings.mono,
            self.state.settings.noise_suppression,
        );
        let cell = self.slider_bounds(Slider::Mic);

        let tiles = div()
            .relative()
            .mt(px(14.))
            .h(px(30.))
            .id("mic-tiles")
            .cursor_pointer()
            .child(
                canvas(move |b, _, _| *cell.borrow_mut() = b, |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .children((0..40).map(|i| {
                        let on = i < lit;
                        let mid = i == 19;
                        let color = if on {
                            if i + 1 == lit { th.accent } else { th.text }
                        } else if mid {
                            th.tile_mid
                        } else {
                            th.tile_off
                        };
                        div()
                            .flex_1()
                            .h(px(if mid {
                                30.
                            } else if on {
                                22.
                            } else {
                                16.
                            }))
                            .rounded(px(3.))
                            .bg(color)
                    })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.drag_done = false;
                    this.drag_to(Slider::Mic, ev.position);
                    cx.notify();
                }),
            );

        let devices = self.select_button(th, Select::Mic, "mic-device", device, false, cx);
        let found = self.finder.found.clone();
        let toggle = |id: &'static str, label: &'static str, desc: &'static str, on: bool| {
            let tile = div()
                .id(id)
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(16.))
                .border_1()
                .border_color(if on { th.cap_border } else { th.field_border })
                .bg(if on { th.nav_on } else { th.field })
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(label),
                        )
                        .child(div().text_size(px(12.)).text_color(th.muted).child(desc)),
                )
                .child(switch(th, (id, 1usize), on));
            super::finder::lit(found.as_ref(), th, id, tile)
        };

        card(th)
            .p(px(28.))
            .child(self.section_title(
                th,
                tr!("Micrófono global", "Global microphone"),
                Some(tr!(
                    "Para todas las capturas nuevas.",
                    "For all new captures."
                )),
            ))
            .child(
                self.lit(
                    th,
                    "mic-device",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .mt(px(20.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(th.secondary)
                                .child(tr!("Dispositivo", "Device")),
                        )
                        .child(devices),
                ),
            )
            .child(
                self.lit(
                    th,
                    "mic-volume",
                    div()
                        .mt(px(20.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(th.secondary)
                                        .child(tr!("Volumen de grabación", "Recording volume")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(px(16.))
                                        .child({
                                            let hover = th.text;
                                            div()
                                                .id("mic-reset")
                                                .cursor_pointer()
                                                .text_size(px(12.))
                                                .text_color(th.muted)
                                                .underline()
                                                .hover(move |s| s.text_color(hover))
                                                .child(tr!("Restablecer", "Reset"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.set_gain("mic", |g| g.volume = 100);
                                                    cx.notify();
                                                }))
                                        })
                                        .child(
                                            div()
                                                .font_family(theme::mono())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_size(px(22.))
                                                .child(format!("{volume}%")),
                                        ),
                                ),
                        )
                        .child(tiles)
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .mt(px(8.))
                                .font_family(theme::mono())
                                .text_size(px(11.))
                                .text_color(th.muted)
                                .child("0%")
                                .child("100% · original")
                                .child("200%"),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .mt(px(24.))
                    .child(
                        toggle(
                            "mic-mono",
                            "Mono",
                            tr!("Voz centrada", "Centered voice"),
                            mono,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_audio(|s| s.mono = !s.mono);
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle(
                            "mic-mute",
                            tr!("Silenciar", "Mute"),
                            tr!("No entra al clip", "Left out of clips"),
                            !mic_gain.include,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_gain("mic", |g| g.include = !g.include);
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle(
                            "mic-noise",
                            tr!("Supresión", "Suppression"),
                            tr!("Reduce el ruido", "Reduces noise"),
                            noise,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_audio(|s| s.noise_suppression = !s.noise_suppression);
                            cx.notify();
                        })),
                    ),
            )
            .child(self.microphone_preview(th, cx))
    }

    fn microphone_preview(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let testing = self.state.mic_preview;
        let ready = self.state.mic_preview_ready;
        let level = self.state.mic_preview_level.clamp(0., 1.);
        let lit = (level.sqrt() * 32.).ceil() as usize;
        self.lit(th, "mic-preview", div())
            .mt(px(24.))
            .pt(px(20.))
            .border_t_1()
            .border_color(th.line)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Prueba de sonido", "Sound test")))
                            .child(
                                div()
                                    .mt(px(4.))
                                    .text_size(px(12.))
                                    .text_color(th.muted)
                                    .child(if testing && !ready {
                                        tr!("Abriendo el micrófono y la salida de sonido…", "Opening the microphone and sound output…")
                                    } else if testing {
                                        tr!("Estás escuchando tu voz. Ajusta el volumen, mono y supresión en vivo.", "You're hearing your voice. Adjust volume, mono, and suppression live.")
                                    } else {
                                        tr!("Escucha tu voz con los ajustes actuales, incluso con la captura en pausa.", "Hear your voice with the current settings, even while capture is paused.")
                                    }),
                            ),
                    )
                    .child(
                        ghost(th, "mic-listen")
                            .h(px(38.))
                            .px(px(14.))
                            .child(icon(if testing { "square" } else { "play" }, 15., th.text))
                            .child(if testing && !ready {
                                tr!("Cancelar prueba", "Cancel test")
                            } else if testing {
                                tr!("Detener prueba", "Stop test")
                            } else {
                                tr!("Escucharme", "Hear myself")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.controller.send(C::MicPreview(!this.state.mic_preview));
                                cx.notify();
                            })),
                    ),
            )
            .when(testing && ready, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .h(px(16.))
                        .mt(px(16.))
                        .children((0..32).map(|i| {
                            div()
                                .flex_1()
                                .h(px(8.))
                                .rounded(px(2.))
                                .bg(if i < lit { th.meter_hi } else { th.tile_off })
                        })),
                )
            })
    }

    /// Dónde se ven las teclas y, si van en la imagen, cómo: después no se pueden mover.
    fn keys_options(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let (apart, look) = (self.prefs.keys_apart, self.prefs.keys_look);
        type Row = (
            &'static str,
            &'static str,
            Vec<&'static str>,
            usize,
            fn(&mut Studio, usize),
        );
        let mut rows: Vec<Row> = vec![(
            "seg-keys-where",
            tr!("Dónde se ven", "Where they show"),
            vec![
                tr!("En todas partes", "Everywhere"),
                tr!("Solo en Cut", "Only in Cut"),
            ],
            usize::from(apart),
            |this, i| change_keys(this, |prefs| prefs.keys_apart = i == 1),
        )];
        if !apart {
            rows.extend::<[Row; 2]>([
                (
                    "seg-keys-shape",
                    tr!("Teclas", "Keys"),
                    vec![tr!("Todas", "All"), tr!("Solo moverse", "Movement only")],
                    usize::from(look.compact),
                    |this, i| change_keys(this, |prefs| prefs.keys_look.compact = i == 1),
                ),
                (
                    "seg-keys-size",
                    tr!("Tamaño", "Size"),
                    UNITS.iter().map(|unit| unit.1.get()).collect(),
                    look.size.min(UNITS.len() - 1),
                    |this, i| change_keys(this, |prefs| prefs.keys_look.size = i),
                ),
            ]);
        }
        let line = |label: &'static str, control: Div| {
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(th.secondary)
                        .child(label),
                )
                .child(div().flex_1().min_w(px(0.)).child(control))
        };
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .py(px(16.))
            .border_b_1()
            .border_color(th.line);
        for (at, (id, label, names, selected, apply)) in rows.into_iter().enumerate() {
            let names = names.into_iter().map(String::from).collect();
            let segments =
                self.segmented(th, id, names, selected, false, 34., 13., false, apply, cx);
            list = list.child(line(label, segments));
            if at == 0 {
                list = list.child(
                    div()
                        .text_size(px(12.))
                        .text_color(th.muted)
                        .child(if apart {
                            tr!("Se ven en Cut y en lo que exportes, y en el Editor las puedes mover o quitar. En otros programas, el clip original no las muestra.", "They show in Cut and in what you export, and you can move or remove them in the Editor. In other programs, the original clip doesn't show them.")
                        } else {
                            tr!("Quedan en el video y se ven en cualquier programa. Después no se pueden quitar ni mover. Se aplica a lo que grabes desde ahora.", "They're part of the video and show in any program. You can't remove or move them later. Applies to what you record from now on.")
                        }),
                );
            }
        }
        if apart {
            return list;
        }
        list.child(line(
            tr!("Posición", "Position"),
            keys_spots(th, look.spot, cx),
        ))
        .child(line(
            tr!("Vista previa", "Preview"),
            self.keys_preview(th, cx),
        ))
    }

    fn recording_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let cursor = self.state.profile.cursor;
        let sound = self.prefs.sound;
        let keys_options = self.prefs.keys.then(|| self.keys_options(th, cx));
        card(th)
            .px(px(28.))
            .pt(px(28.))
            .pb(px(10.))
            .child(h2(tr!("Grabación", "Recording")).mb(px(8.)))
            .child(
                self.setting_row(
                    th,
                    "set-keys",
                    tr!("Mostrar teclado y mouse", "Show keyboard and mouse"),
                    tr!("Tus clips muestran las teclas y los clics de la partida. Solo se registran con el juego delante; lo que escribas en su chat también se vería.", "Your clips show the keys and clicks from your game. They're only captured while the game is in front; anything you type in its chat would show too."),
                    self.prefs.keys,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.keys = !this.prefs.keys;
                    this.persist();
                    this.controller.send(C::Keys(this.prefs.keys_mode()));
                    cx.notify();
                })),
            )
            .children(keys_options)
            .child(
                self.setting_row(
                    th,
                    "set-cursor",
                    tr!("Capturar cursor", "Capture cursor"),
                    tr!("Se aplica al siguiente clip.", "Applies to your next clip."),
                    cursor,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_profile(|p| p.cursor = !p.cursor);
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-sound",
                    tr!("Sonido al guardar", "Sound when saving"),
                    tr!("Un sonido breve distinto para clips, clips cortos y pantallazos, sin nada en pantalla.", "A different brief sound for clips, short clips, and screenshots, with nothing on screen."),
                    sound,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.sound = !this.prefs.sound;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-record-overlay",
                    tr!("Indicador de grabación", "Recording indicator"),
                    tr!("Punto rojo y tiempo en una esquina del juego al grabar a mano. No sale en el video.", "A red dot and timer in a corner of the game during manual recording. It isn't in the video."),
                    self.prefs.record_overlay,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.record_overlay = !this.prefs.record_overlay;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(self.pause_away_row(th, cx))
            // Al final, porque la lista de juegos crece.
            .child(self.game_only_rows(th, cx))
    }

    fn general_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let startup = self.state.startup;
        let minimize = self.prefs.minimize_on_close;
        let selected = if self.prefs.system {
            2
        } else if self.prefs.light {
            1
        } else {
            0
        };
        let animated = !self.prefs.paused;
        let language = LANGUAGES
            .iter()
            .position(|language| *language == self.prefs.language)
            .unwrap_or(0);
        let languages = self.segmented(
            th,
            "seg-language",
            // Los idiomas van en su propio idioma, para encontrarlos sin entender el otro.
            vec![
                tr!("Sistema", "System").into(),
                "Español".into(),
                "English".into(),
            ],
            language,
            false,
            34.,
            13.,
            false,
            set_language,
            cx,
        );
        let segmented = self.segmented(
            th,
            "seg-theme",
            vec![
                tr!("Oscuro", "Dark").into(),
                tr!("Claro", "Light").into(),
                tr!("Sistema", "System").into(),
            ],
            selected,
            false,
            34.,
            13.,
            false,
            set_theme,
            cx,
        );
        card(th)
            .px(px(28.))
            .pt(px(28.))
            .pb(px(10.))
            .child(h2("General").mb(px(8.)))
            .child(
                self.setting_row(
                    th,
                    "set-startup",
                    tr!("Iniciar con Windows", "Start with Windows"),
                    tr!("Abrir Cut al iniciar sesión.", "Open Cut when you sign in."),
                    startup,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let value = !this.state.startup;
                    this.controller.send(C::Startup(value));
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-minimize",
                    tr!("Minimizar al cerrar", "Minimize on close"),
                    tr!("Si está apagado, Cut sigue en la bandeja.", "If it's off, Cut stays in the system tray."),
                    minimize,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.minimize_on_close = !this.prefs.minimize_on_close;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-hover-preview",
                    tr!("Vista previa al pasar el mouse", "Preview on hover"),
                    tr!("En la Biblioteca, recorre el clip con el mouse sobre su miniatura. Mientras lo haces usa unos 200 MB más.", "In the Library, move the mouse over a thumbnail to skim the clip. Uses about 200 MB more while you do."),
                    self.prefs.hover_preview,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.hover_preview = !this.prefs.hover_preview;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(self.lit(
                th,
                "set-language",
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!("Idioma", "Language")),
                    )
                    .child(div().w(px(300.)).flex_none().child(languages)),
            ))
            .child(self.lit(
                th,
                "set-theme",
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!("Tema", "Theme")),
                    )
                    .child(div().w(px(300.)).flex_none().child(segmented)),
            ))
            .child(
                self.setting_row(
                    th,
                    "set-sharks",
                    tr!("Tiburones animados", "Animated sharks"),
                    tr!("Nadan a 24 FPS y se detienen solos al minimizar Cut.", "They swim at 24 FPS and stop when you minimize Cut."),
                    animated,
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.paused = !this.prefs.paused;
                    this.persist();
                    cx.notify();
                })),
            )
    }

    fn about_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let auto_update = self.prefs.auto_update;
        let has_update = self.state.update.is_some();
        let downloading = self.state.progress.is_some();
        let searching = self.state.check == Check::Searching;
        let label = if downloading {
            tr!("Descargando…", "Downloading…")
        } else if searching && !has_update {
            tr!("Buscando…", "Checking…")
        } else if self.state.update_ready {
            tr!("Instalar ahora", "Install now")
        } else if has_update {
            tr!("Descargar actualización", "Download update")
        } else {
            tr!("Buscar actualizaciones", "Check for updates")
        };
        let found = self.finder.found.clone();
        let link = |id: &'static str, name: &'static str, text: &'static str| {
            let button = ghost(th, id)
                .h(px(38.))
                .rounded(px(12.))
                .child(icon(name, 15., th.text))
                .child(text);
            super::finder::lit(found.as_ref(), th, id, button)
        };
        // Arriba la versión y su acción; debajo, los enlaces en una sola fila.
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(56.))
                    .h(px(56.))
                    .flex_none()
                    .rounded(px(16.))
                    .bg(theme::hex(th.bg))
                    .border_1()
                    .border_color(th.ghost_border)
                    .child(mark(th, 30.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Cut {}", env!("CARGO_PKG_VERSION"))),
                    )
                    .when(self.state.update.is_none(), |d| {
                        let failed = self.state.check == Check::Failed;
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(if failed { th.warn_text } else { th.secondary })
                                .child(match self.state.check {
                                    Check::Current => tr!("Tienes la última versión.", "You have the latest version."),
                                    Check::Failed => {
                                        tr!("No se pudo buscar. Revisa tu conexión y vuelve a intentarlo.", "Couldn't check. Check your connection and try again.")
                                    }
                                    _ => tr!("Versión instalada", "Installed version"),
                                }),
                        )
                    })
                    .when_some(self.state.update.as_ref(), |d, update| {
                        d.child(div().text_size(px(12.)).text_color(th.secondary).child(
                            match self.state.progress {
                                Some(progress) => {
                                    trf!("Descargando {} · {progress} %", "Downloading {} · {progress}%", update.version)
                                }
                                None if self.state.update_ready => trf!(
                                    "Versión {} descargada. Se instalará cuando dejes de usar el equipo unos minutos.", "Version {} downloaded. It will install when you've been away from your PC for a few minutes.",
                                    update.version
                                ),
                                None => trf!(
                                    "Versión {} disponible. Se instalará y Cut se abrirá de nuevo.", "Version {} available. It will install and Cut will reopen.",
                                    update.version
                                ),
                            },
                        ))
                    }),
            )
            .child(
                self.lit(th, "check-updates", ghost(th, "check-updates"))
                    .h(px(38.))
                    .px(px(14.))
                    .rounded(px(12.))
                    .child(spinner(th.text, 15., searching))
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.progress.is_some() || this.state.check == Check::Searching {
                            return;
                        }
                        let command = if this.state.update.is_some() {
                            C::InstallUpdate
                        } else {
                            C::CheckUpdates
                        };
                        this.controller.send(command);
                        cx.notify();
                    })),
            );
        let links = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                link("open-news", "spark", tr!("Novedades", "What's new"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_tour(cx))),
            )
            .child(
                link("open-tutorial", "play", "Tutorial")
                    .on_click(cx.listener(|this, _, _, cx| this.open_welcome(cx))),
            )
            .child(
                link("about-logs", "list", tr!("Registros", "Logs"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_records(cx))),
            )
            .child(
                link("open-website", "globe", tr!("Página web", "Website"))
                    .on_click(|_, _, cx| cx.open_url(super::overlays::WEBSITE)),
            )
            .child(
                link(
                    "open-repository",
                    "github",
                    tr!("Repositorio", "Repository"),
                )
                .on_click(|_, _, cx| cx.open_url(super::overlays::REPOSITORY)),
            )
            .child(
                link("open-license", "license", tr!("Licencia", "License"))
                    .on_click(|_, _, cx| cx.open_url(super::overlays::LICENSE_PAGE)),
            );
        card(th)
            .flex_col()
            .gap(px(20.))
            .px(px(28.))
            .py(px(24.))
            .child(header)
            .child(
                div()
                    .border_t_1()
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        self.setting_row(
                            th,
                            "set-auto-update",
                            tr!("Actualización automática", "Automatic updates"),
                            tr!("Descarga cada versión nueva y la instala cuando dejas de usar el equipo unos minutos.", "Downloads each new version and installs it when you've been away from your PC for a few minutes."),
                            auto_update,
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prefs.auto_update = !this.prefs.auto_update;
                            this.persist();
                            if this.prefs.auto_update {
                                // Revisa enseguida en vez de esperar a la próxima búsqueda.
                                this.controller.send(C::CheckUpdates);
                            }
                            cx.notify();
                        })),
                    )
            )
            .child(links)
    }

    pub(super) fn settings(
        &mut self,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let field = self.finder.field.clone();
        // Al irse a otra pestaña, los resultados se quedan hasta que la página desaparece.
        let here = self.turn.leaving().is_none();
        if here && std::mem::take(&mut self.finder.leave) && !field.read(cx).text().is_empty() {
            field.update(cx, |field, cx| field.set(String::new(), cx));
        }
        let wide = if self.wide { 860. } else { 760. };
        let column = || div().flex_none().w_full().max_w(px(wide));
        let search = self
            .search_box(
                th,
                "settings-search",
                &field,
                self.finder.focused,
                tr!("Buscar un ajuste", "Search settings"),
                cx,
            )
            .w(px(300.));
        let header = column()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(20.))
            .child(h1(th, tr!("Ajustes", "Settings")))
            .child(search)
            .into_any_element();
        // Solo se construye lo que se ve: la sección elegida o los resultados.
        if let Some(results) = self.results(th, cx) {
            return vec![header, column().child(results).into_any_element()];
        }
        let section = self.finder.section;
        let tabs = self.segmented(
            th,
            "seg-settings",
            SECTIONS
                .iter()
                .map(|(_, name)| name.get().to_string())
                .collect(),
            section as usize,
            false,
            34.,
            13.,
            false,
            |this, i| this.pick_section(SECTIONS[i].0),
            cx,
        );
        self.finder.turn.step(&mut self.beat);
        let (alpha, side) = self.finder.turn.place();
        let shift = motion::snap(18. * side * theme::scale(), window);
        let shown = self.finder.turn.leaving().copied().unwrap_or(section);
        let card = match shown {
            Section::Shortcuts => self.shortcuts_card(th, cx),
            Section::Recording => self.recording_card(th, cx),
            Section::Mic => self.microphone_card(th, cx),
            Section::Space => self.space_card(th, cx),
            Section::General => self.general_card(th, cx),
            Section::Usage => self.usage_card(th, cx),
            Section::Records => self.records_card(th, cx),
            Section::About => self.about_card(th, cx),
        };
        vec![
            header,
            column().child(tabs.bg(th.card)).into_any_element(),
            column()
                .relative()
                .left(shift)
                .opacity(alpha)
                .child(card)
                .into_any_element(),
        ]
    }
}
