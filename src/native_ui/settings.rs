//! "Ajustes" tab: shortcuts, global microphone, behaviour, appearance and about.
use super::theme::px;
use super::{
    Select, Shortcut, Slider, Studio,
    clips::{DURATION_LABELS, DURATIONS, set_duration},
    theme::{self, Theme},
    widgets::{Cap, backed, card, ghost, h1, h2, icon, keycap, mark, switch},
};
use crate::controller::Command as C;
use gpui::{prelude::*, *};
use std::time::Duration;

const SECTIONS: [(&str, usize); 6] = [
    ("Atajos", 1),
    ("Micrófono", 2),
    ("Comportamiento", 3),
    ("Espacio", super::space::SECTION),
    ("Apariencia", 5),
    ("Acerca de", 6),
];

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
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(18.))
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
            .child(switch(th, (id, 1usize), on))
    }

    fn shortcuts_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let capturing = self.editing;
        let ptt = self.state.settings.push_to_talk;
        let short = self.prefs.short_key;
        let replay = self.state.profile.seconds;
        // El clip corto nunca dura más que el replay.
        let short_seconds = self.prefs.short_seconds.min(replay);
        let save_label: SharedString = if capturing == Some(Shortcut::Save) {
            "Pulsa…".into()
        } else {
            self.state.hotkey.label().into()
        };
        let short_label: SharedString = if capturing == Some(Shortcut::Short) {
            "Pulsa…".into()
        } else {
            short
                .or(self.prefs.short_last)
                .map_or("Sin tecla".into(), |b| b.label().into())
        };
        let record = self.prefs.record_key;
        let record_label: SharedString = if capturing == Some(Shortcut::Record) {
            "Pulsa…".into()
        } else {
            record
                .or(self.prefs.record_last)
                .map_or("Sin tecla".into(), |b| b.label().into())
        };
        let shot = self.prefs.shot_key;
        let shot_label: SharedString = if capturing == Some(Shortcut::Shot) {
            "Pulsa…".into()
        } else {
            shot.or(self.prefs.shot_last)
                .map_or("Sin tecla".into(), |b| b.label().into())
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
                .mt(px(16.))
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
            "Pulsa…".into()
        } else {
            ptt.or(self.last_talk)
                .map_or("Sin tecla".into(), |b| b.label().into())
        };
        let hint: SharedString = if capturing.is_some() {
            "Mantén las teclas o botones juntos y suelta para asignar. Esc cancela.".into()
        } else if !self.flash.is_empty() {
            self.flash.clone()
        } else {
            "Haz clic en un atajo para cambiarlo.".into()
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
            .when(!self.wide, |d| d.max_w(px(760.)))
            .child(self.section_title(th, "Atajos", Some("Funcionan con Cut en segundo plano o dentro del juego.")))
            .child(
                div()
                    .pt(px(22.))
                    .pb(px(20.))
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
                                "Guardar clip",
                                format!("Guarda los últimos {} del replay.", duration(replay)),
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
                    .child(duration_row("Duración", long_segments)),
            )
            .child(
                div()
                    .pt(px(22.))
                    .pb(px(20.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(icon("clock", 22., if short.is_some() { th.meter_hi } else { th.muted }))
                            .child(texts(
                                "Guardar clip corto",
                                format!(
                                    "Guarda solo los últimos {}, para jugadas rápidas.",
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
                        d.child(duration_row("Duración corta", short_segments))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(20.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(icon("film", 22., if record.is_some() { th.meter_hi } else { th.muted }))
                    .child(texts(
                        "Grabación manual",
                        "Pulsa para empezar a grabar y otra vez para guardar.".into(),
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
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(20.))
                    .border_b_1()
                    .border_color(th.line)
                    .child(icon("camera", 22., if shot.is_some() { th.meter_hi } else { th.muted }))
                    .child(texts(
                        "Sacar pantallazo",
                        "Guarda un PNG de lo que capturas. Su carpeta se cambia en Clips.".into(),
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
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .py(px(20.))
                    .child(icon("mic", 22., if ptt.is_some() { th.accent } else { th.muted }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Pulsar para hablar"))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(relative(1.4))
                                    .text_color(th.muted)
                                    .child("Tu voz entra al clip mientras mantienes las teclas o botones asignados. Combina teclado y mouse; Esc cancela la asignación."),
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
            )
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
            .unwrap_or_else(|| "Predeterminado".into());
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

        let toggle = |id: &'static str, label: &'static str, desc: &'static str, on: bool| {
            div()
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
                .child(switch(th, (id, 1usize), on))
        };

        card(th)
            .p(px(28.))
            .when(!self.wide, |d| d.max_w(px(760.)))
            .child(self.section_title(
                th,
                "Micrófono global",
                Some("Para todas las capturas nuevas."),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .mt(px(24.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child("Dispositivo"),
                    )
                    .child(self.select_button(th, Select::Mic, "mic-device", device, false, cx)),
            )
            .child(
                div()
                    .mt(px(26.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(th.secondary)
                                    .child("Volumen de grabación"),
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
                                            .child("Restablecer")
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
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .mt(px(24.))
                    .child(
                        toggle("mic-mono", "Mono", "Voz centrada", mono).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.set_audio(|s| s.mono = !s.mono);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle(
                            "mic-mute",
                            "Silenciar",
                            "No entra al clip",
                            !mic_gain.include,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_gain("mic", |g| g.include = !g.include);
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle("mic-noise", "Supresión", "Reduce el ruido", noise).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.set_audio(|s| s.noise_suppression = !s.noise_suppression);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(self.microphone_preview(th, cx))
    }

    fn microphone_preview(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let testing = self.state.mic_preview;
        let ready = self.state.mic_preview_ready;
        let level = self.state.mic_preview_level.clamp(0., 1.);
        let lit = (level.sqrt() * 32.).ceil() as usize;
        div()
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
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Prueba de sonido"))
                            .child(
                                div()
                                    .mt(px(4.))
                                    .text_size(px(12.))
                                    .text_color(th.muted)
                                    .child(if testing && !ready {
                                        "Abriendo el micrófono y la salida de sonido…"
                                    } else if testing {
                                        "Estás escuchando tu voz. Ajusta el volumen, mono y supresión en vivo."
                                    } else {
                                        "Escucha tu voz con los ajustes actuales, incluso con la captura en pausa."
                                    }),
                            ),
                    )
                    .child(
                        ghost(th, "mic-listen")
                            .h(px(38.))
                            .px(px(14.))
                            .child(icon(if testing { "square" } else { "play" }, 15., th.text))
                            .child(if testing && !ready {
                                "Cancelar prueba"
                            } else if testing {
                                "Detener prueba"
                            } else {
                                "Escucharme"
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

    fn behavior_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let startup = self.state.startup;
        let minimize = self.prefs.minimize_on_close;
        let cursor = self.state.profile.cursor;
        let sound = self.prefs.sound;
        let auto_update = self.prefs.auto_update;
        card(th)
            .px(px(28.))
            .pt(px(28.))
            .pb(px(10.))
            .when(!self.wide, |d| d.max_w(px(760.)))
            .child(h2("Comportamiento").mb(px(8.)))
            .child(
                self.setting_row(
                    th,
                    "set-startup",
                    "Iniciar con Windows",
                    "Abrir Cut al iniciar sesión.",
                    startup,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let value = !this.state.startup;
                    this.controller.send(C::Startup(value));
                    cx.notify();
                })),
            )
            .child(self.game_only_rows(th, cx))
            .child(
                self.setting_row(
                    th,
                    "set-minimize",
                    "Minimizar al cerrar",
                    "Si está apagado, Cut sigue en la bandeja.",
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
                    "set-cursor",
                    "Capturar cursor",
                    "Se aplica al siguiente clip.",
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
                    "set-keys",
                    "Mostrar teclado y mouse",
                    "Tus clips muestran las teclas y los clics de la partida, y en el Editor los puedes quitar. Solo se registran con el juego delante; lo que escribas en su chat también se vería.",
                    self.prefs.keys,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.keys = !this.prefs.keys;
                    this.persist();
                    this.controller.send(C::Keys(this.prefs.keys));
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-sound",
                    "Sonido al guardar",
                    "Un tono breve confirma cada clip, sin nada en pantalla.",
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
                    "Indicador de grabación",
                    "Punto rojo y tiempo en una esquina del juego al grabar a mano. No sale en el video.",
                    self.prefs.record_overlay,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.record_overlay = !this.prefs.record_overlay;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-hover-preview",
                    "Vista previa al pasar el mouse",
                    "En la Biblioteca, recorre el clip con el mouse sobre su miniatura. Mientras lo haces usa unos 200 MB más.",
                    self.prefs.hover_preview,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.hover_preview = !this.prefs.hover_preview;
                    this.persist();
                    cx.notify();
                })),
            )
            .child(
                self.setting_row(
                    th,
                    "set-auto-update",
                    "Actualización automática",
                    "Descarga cada versión nueva y la instala cuando dejas de usar el equipo unos minutos.",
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
    }

    fn appearance_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let selected = if self.prefs.system {
            2
        } else if self.prefs.light {
            1
        } else {
            0
        };
        let animated = !self.prefs.paused;
        let segmented = self.segmented(
            th,
            "seg-theme",
            vec!["Oscuro".into(), "Claro".into(), "Sistema".into()],
            selected,
            false,
            34.,
            13.,
            false,
            set_theme,
            cx,
        );
        card(th)
            .p(px(28.))
            .when(!self.wide, |d| d.max_w(px(760.)))
            .child(h2("Apariencia").mb(px(20.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(
                        div()
                            .w(px(112.))
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child("Tema"),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(segmented)),
            )
            .child(
                self.setting_row(
                    th,
                    "set-sharks",
                    "Tiburones animados",
                    "Nadan a 24 FPS y se detienen solos al minimizar Cut.",
                    animated,
                    true,
                )
                .mt(px(22.))
                .pt(px(2.))
                .border_t_1()
                .border_color(th.line)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.paused = !this.prefs.paused;
                    this.persist();
                    cx.notify();
                })),
            )
    }

    fn about_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let has_update = self.state.update.is_some();
        let downloading = self.state.progress.is_some();
        let label = if downloading {
            "Descargando…"
        } else if self.state.update_ready {
            "Instalar ahora"
        } else if has_update {
            "Descargar actualización"
        } else {
            "Buscar actualizaciones"
        };
        let link = |id: &'static str, name: &'static str, text: &'static str| {
            ghost(th, id)
                .h(px(38.))
                .px(px(14.))
                .rounded(px(12.))
                .child(icon(name, 15., th.text))
                .child(text)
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
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(th.secondary)
                                .child("Versión instalada"),
                        )
                    })
                    .when_some(self.state.update.as_ref(), |d, update| {
                        d.child(div().text_size(px(12.)).text_color(th.secondary).child(
                            match self.state.progress {
                                Some(progress) => {
                                    format!("Descargando {} · {progress} %", update.version)
                                }
                                None if self.state.update_ready => format!(
                                    "Versión {} descargada. Se instalará cuando dejes de usar el equipo unos minutos.",
                                    update.version
                                ),
                                None => format!(
                                    "Versión {} disponible. Se instalará y Cut se abrirá de nuevo.",
                                    update.version
                                ),
                            },
                        ))
                    }),
            )
            .child(
                ghost(th, "check-updates")
                    .h(px(38.))
                    .px(px(14.))
                    .rounded(px(12.))
                    .child(icon("refresh", 15., th.text))
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.progress.is_some() {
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
            .gap(px(10.))
            .child(
                link("open-news", "spark", "Novedades")
                    .on_click(cx.listener(|this, _, _, cx| this.open_tour(cx))),
            )
            .child(
                link("open-logs", "folder", "Registros")
                    .on_click(cx.listener(|this, _, _, _| this.controller.send(C::Logs))),
            )
            .child(
                link("open-website", "globe", "Página web")
                    .on_click(|_, _, cx| cx.open_url(super::overlays::WEBSITE)),
            )
            .child(
                link("open-repository", "github", "Repositorio")
                    .on_click(|_, _, cx| cx.open_url(super::overlays::REPOSITORY)),
            )
            .child(
                link("open-license", "license", "Licencia")
                    .on_click(|_, _, cx| cx.open_url(super::overlays::LICENSE_PAGE)),
            );
        card(th)
            .flex_col()
            .gap(px(20.))
            .px(px(28.))
            .py(px(24.))
            .when(!self.wide, |d| d.max_w(px(760.)))
            .child(header)
            .child(div().h(px(1.)).w_full().bg(th.card_border))
            .child(links)
    }

    pub(super) fn scroll_to_section(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.sections.get(&index).map(|slot| slot.get()) else {
            return;
        };
        // La tarjeta se midió ya desplazada.
        let top = item.top() - self.scroll.offset().y;
        let to = self.scroll.bounds().top() - top + px(22.);
        self.scroll_to(f32::from(to), cx);
    }

    /// Envuelve una tarjeta para saber dónde queda.
    fn section(&mut self, index: usize, card: Div) -> Div {
        let slot = self.sections.entry(index).or_default().clone();
        div()
            .relative()
            .flex_none()
            .w_full()
            .child(card.w_full())
            .child(
                canvas(move |bounds, _, _| slot.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
    }

    pub(super) fn settings(&mut self, th: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut chips = div().flex().flex_wrap().gap(px(6.)).mt(px(8.));
        for (i, (label, index)) in SECTIONS.iter().enumerate() {
            let hover_bg = th.ghost_hover;
            let hover_fg = th.text;
            let index = *index;
            chips = chips.child(
                div()
                    .id(("chip", i))
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px(px(12.))
                    .rounded_full()
                    .bg(th.ghost_bg)
                    .border_1()
                    .border_color(th.card_border)
                    .text_size(px(12.))
                    .text_color(th.secondary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scroll_to_section(index, cx);
                    })),
            );
        }
        let header = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .mb(px(4.))
            .child(h1(th, "Ajustes"))
            .child(backed(th, chips))
            .into_any_element();
        let mut cards = [
            (1, self.shortcuts_card(th, cx)),
            (2, self.microphone_card(th, cx)),
            (3, self.behavior_card(th, cx)),
            (super::space::SECTION, self.space_card(th, cx)),
            (5, self.appearance_card(th, cx)),
            (6, self.about_card(th, cx)),
        ]
        .map(|(index, card)| Some(self.section(index, card)));
        if !self.wide {
            let cards = cards
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element);
            return std::iter::once(header).chain(cards).collect();
        }
        // En una ventana ancha, dos columnas de alto parecido.
        let mut column = |picked: [usize; 3]| {
            div()
                .flex_1()
                .min_w(px(0.))
                .max_w(px(860.))
                .flex()
                .flex_col()
                .gap(px(24.))
                .children(picked.map(|at| cards[at].take()).into_iter().flatten())
        };
        let columns = div()
            .flex()
            .flex_none()
            .items_start()
            .gap(px(24.))
            .child(column([0, 3, 5]))
            .child(column([1, 2, 4]));
        vec![header, columns.into_any_element()]
    }
}
