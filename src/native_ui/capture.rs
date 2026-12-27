//! "Captura" tab: source picker, mixer, push-to-talk status, replay tape and the save button.
use super::theme::px;
use super::{
    Studio, Tab,
    theme::{self, Theme},
    welcome::Spot,
    widgets::{
        self, Cap, ascii_row, card, cta, divider, ghost, h1, h2, icon, kbd, keycap, mono_text,
        switch,
    },
};
use crate::controller::Command as C;
use gpui::{prelude::*, *};
use std::time::Instant;

const RAMP: [char; 8] = ['·', ':', ';', '+', 'x', 'X', '%', '#'];

/// "−1:30"-style tick label for a point `back` seconds before now.
fn tick(back: u64) -> String {
    format!("−{}:{:02}", back / 60, back % 60)
}

fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

impl Studio {
    /// Switch between whole-monitor and single-window capture.
    pub(super) fn pick_kind(&mut self, monitor: bool) {
        if !monitor && let Some(reason) = self.state.window_capture.clone() {
            // Sin esto la elección se mostraba un instante y volvía a pantalla completa.
            self.controller.send(C::Error(reason));
            return;
        }
        let sources = if monitor {
            &self.state.monitors
        } else {
            &self.state.windows
        };
        let candidate = if monitor {
            sources.first()
        } else {
            crate::controller::preferred_window(sources, self.state.last_window.as_ref())
        };
        let Some(first) = candidate.cloned() else {
            self.controller.send(C::Error(
                tr!(
                    "No hay fuentes disponibles. Actualiza la lista.",
                    "No sources available. Refresh the list."
                )
                .into(),
            ));
            return;
        };
        let keep = sources.iter().any(|s| s.id == self.state.profile.id)
            && self.state.profile.monitor == monitor;
        self.set_profile(|p| {
            p.monitor = monitor;
            if !keep {
                p.id = first.id.clone();
            }
        });
    }

    pub(super) fn refresh_sources(&mut self) {
        self.refreshing = Some(Instant::now());
        self.controller.send(C::Sources);
    }

    fn source_menu(&mut self, th: &Theme, shown: f32, cx: &mut Context<Self>) -> AnyElement {
        let monitor = self.state.profile.monitor;
        let item =
            |id: &'static str, ic: &'static str, title: &'static str, sub: String, on: bool| {
                let hover = th.nav_on;
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .w_full()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(11.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(icon(ic, 18., th.secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(mono_text(sub, 11., th.muted).truncate()),
                    )
                    .child(icon("check", 16., th.accent).opacity(if on { 1. } else { 0. }))
            };
        // The chosen source when that kind is active, otherwise the one picking it would use.
        let current = &self.state.profile.id;
        let sub = |list: &[crate::controller::Source], empty: &str| {
            list.iter()
                .find(|s| &s.id == current)
                .or_else(|| list.first())
                .map_or_else(|| empty.to_string(), |s| s.label.clone())
        };
        let mon_sub = sub(
            &self.state.monitors,
            tr!("Sin pantallas detectadas", "No displays detected"),
        );
        let win_sub = if self.state.window_capture.is_some() {
            tr!(
                "No disponible en esta versión de Windows",
                "Not available on this version of Windows"
            )
            .to_string()
        } else {
            sub(
                &self.state.windows,
                tr!("Sin ventanas detectadas", "No windows detected"),
            )
        };
        deferred(
            div()
                .absolute()
                .top(px(46. - 6. * (1. - shown)))
                .left_0()
                .opacity(shown)
                .w(px(300.))
                .p(px(6.))
                .rounded(px(16.))
                .bg(th.menu)
                .border_1()
                .border_color(th.ghost_border)
                .shadow_lg()
                .occlude()
                .child(
                    item(
                        "menu-monitor",
                        "monitor",
                        tr!("Pantalla completa", "Full screen"),
                        mon_sub,
                        monitor,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_kind(true);
                        this.menu = false;
                        cx.notify();
                    })),
                )
                .child(
                    item(
                        "menu-window",
                        "window",
                        tr!("Ventana del juego", "Game window"),
                        win_sub,
                        !monitor,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_kind(false);
                        this.menu = false;
                        cx.notify();
                    })),
                )
                .child(div().mx(px(8.)).my(px(6.)).child(divider(th)))
                .child(
                    div()
                        .id("menu-refresh")
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(11.))
                        .text_size(px(13.))
                        .text_color(th.secondary)
                        .cursor_pointer()
                        .hover({
                            let hover = th.nav_on;
                            move |s| s.bg(hover)
                        })
                        .child(icon("refresh", 16., th.secondary))
                        .child(tr!("Actualizar fuentes", "Refresh sources"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_sources();
                            this.menu = false;
                            cx.notify();
                        })),
                ),
        )
        .with_priority(10)
        .into_any_element()
    }

    fn mixer(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let sources = self.sources();
        let talking = self.talking();
        let ptt = self.state.settings.push_to_talk.is_some();
        let included = sources.iter().filter(|s| self.gain(&s.id).include).count();
        let spinning = self.refreshing.is_some();
        let mut rows = div().flex().flex_col();
        for (i, source) in sources.iter().enumerate() {
            let gain = self.gain(&source.id);
            let on = gain.include;
            let is_mic = source.id == "mic";
            let lower = source.label.to_lowercase();
            let ic = if is_mic {
                "mic"
            } else if lower.contains("discord") {
                "discord"
            } else if lower.contains("spotify") {
                "spotify"
            } else {
                "game"
            };
            let gated = is_mic && ptt && !talking;
            let slider_key = self.track_slider(&source.id);
            let volume = self.slider_value(slider_key);
            // Cada tramo es audio medido, con el volumen de la fuente ya aplicado.
            let wave = self.state.waves.get(&source.id).filter(|_| on);
            let cells: Vec<(char, Hsla)> = (0..crate::wave::CELLS)
                .map(|k| {
                    let shape = wave
                        .and_then(|wave| wave.get(k))
                        .map_or(0., |v| f64::from(*v) / 255.);
                    let idx = ((shape * RAMP.len() as f64) as usize).min(RAMP.len() - 1);
                    let hot = !gated && on && shape > 0.82;
                    let color = if !on {
                        th.meter_off
                    } else if gated {
                        th.meter_lo
                    } else if hot {
                        th.accent
                    } else if shape > 0.45 {
                        th.meter_hi
                    } else if shape > 0.18 {
                        th.meter_mid
                    } else {
                        th.meter_lo
                    };
                    (RAMP[idx], color)
                })
                .collect();
            let icon_color = if !on {
                th.faint
            } else if is_mic && talking {
                th.accent
            } else {
                th.meter_hi
            };
            let id = source.id.clone();
            let slider = self.slider(th, slider_key, 100., on, cx);
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .mx(px(-12.))
                    .px(px(12.))
                    .pt(px(14.))
                    .pb(px(12.))
                    .rounded(px(14.))
                    .border_t_1()
                    .border_color(th.line)
                    .opacity(if on { 1. } else { 0.5 })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(switch(th, ("track-switch", i), on).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set_gain(&id, |g| g.include = !g.include);
                                    cx.notify();
                                },
                            )))
                            .child(icon(ic, 20., icon_color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .truncate()
                                            .child(source.label.clone()),
                                    )
                                    .when(is_mic && ptt, |d| {
                                        d.child(widgets::gate_chip(
                                            th,
                                            talking,
                                            if talking {
                                                tr!("Hablando", "Talking")
                                            } else {
                                                tr!("Silenciado", "Muted")
                                            },
                                        ))
                                    }),
                            )
                            .child(slider)
                            .child(
                                div()
                                    .w(px(40.))
                                    .flex_none()
                                    .text_right()
                                    .font_family(theme::mono())
                                    .text_size(px(12.))
                                    .text_color(if on { th.text } else { th.muted })
                                    .child(format!("{volume}%")),
                            ),
                    )
                    .child(div().mt(px(10.)).child(ascii_row(cells, 11., 14.)))
                    .when_some(self.state.notices.get(&source.id).cloned(), |d, notice| {
                        d.child(
                            div()
                                .mt(px(8.))
                                .text_size(px(12.))
                                .line_height(relative(1.4))
                                .text_color(th.warn_text)
                                .child(notice),
                        )
                    }),
            );
        }
        card(th)
            .px(px(28.))
            .pt(px(26.))
            .pb(px(14.))
            .children(self.spot(Spot::Mixer))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(12.))
                            .child(h2(tr!("Mezclador", "Mixer")))
                            .child(
                                div()
                                    // Misma línea base que el título (GPUI no alinea por línea base).
                                    .pb(px(3.))
                                    .text_size(px(12.))
                                    .text_color(th.muted)
                                    .child(trf!(
                                        "{included} de {} en el clip",
                                        "{included} of {} in the clip",
                                        sources.len()
                                    )),
                            ),
                    )
                    .child(
                        ghost(th, "mixer-refresh")
                            .child(widgets::spinner(th.text, 15., spinning))
                            .child(tr!("Buscar pistas", "Find tracks"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_sources();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mt(px(22.))
                    .pb(px(8.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child(tr!("Incluir en el clip", "Include in clip"))
                    .child(tr!("Volumen", "Volume")),
            )
            .child(rows)
    }

    fn ptt_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let talking = self.talking();
        let binding = self.state.settings.push_to_talk;
        let (label, desc): (SharedString, &str) = match binding {
            Some(b) => (
                b.label().into(),
                tr!(
                    "Tu voz entra al clip mientras mantienes las teclas o botones asignados.",
                    "Your voice is recorded while you hold the assigned keys or buttons."
                ),
            ),
            None => (
                tr!("Sin tecla", "No key").into(),
                tr!(
                    "Tu micrófono está siempre abierto. Asigna un atajo en Ajustes.",
                    "Your microphone is always on. Assign a shortcut in Settings."
                ),
            ),
        };
        let mic = self.gain("mic");
        let gate = match (binding.is_some(), talking) {
            _ if !mic.include || mic.volume == 0 || !self.state.active => {
                tr!("Silenciado", "Muted")
            }
            (false, _) => tr!("Siempre abierto", "Always on"),
            (true, true) => tr!("Hablando", "Talking"),
            (true, false) => tr!("Silenciado", "Muted"),
        };
        card(th)
            .flex_col()
            .items_start()
            .gap(px(12.))
            .px(px(20.))
            .py(px(18.))
            .when(talking && binding.is_some(), |d| {
                d.border_color(theme::hexa(theme::ACCENT, 0.6))
            })
            .child(
                keycap(
                    th,
                    label,
                    if talking && binding.is_some() {
                        Cap::Active
                    } else {
                        Cap::Plain
                    },
                    binding.is_some(),
                )
                .min_w(px(0.))
                .w_full()
                .h_auto()
                .min_h(px(44.))
                .py(px(10.))
                .px(px(12.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr!("Pulsar para hablar", "Push to talk")),
                            )
                            .child(widgets::gate_chip(th, talking && binding.is_some(), gate)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(relative(1.4))
                            .text_color(th.muted)
                            .child(desc),
                    ),
            )
            .when(binding.is_some(), |d| {
                d.child(
                    ghost(th, "ptt-test")
                        .h(px(36.))
                        .px(px(14.))
                        .child(tr!("Mantén para probar", "Hold to test"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.test_talk = true;
                                this.controller.talk_preview(true);
                                cx.notify();
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.stop_talk_preview();
                                cx.notify();
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.stop_talk_preview();
                                cx.notify();
                            }),
                        ),
                )
            })
    }

    /// Pie de la tarjeta del replay mientras no hay un juego abierto o nadie usa el equipo.
    fn waiting_footer(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let away = self.state.away;
        let (status, title, hint) = if away {
            (
                tr!("Nadie usa el PC", "No one is using the PC"),
                tr!("El replay descansa", "Replay is resting"),
                tr!(
                    "Mueve el mouse o pulsa una tecla y vuelve a grabar solo.",
                    "Move the mouse or press a key and it starts recording again on its own."
                ),
            )
        } else {
            (
                tr!("Esperando un juego", "Waiting for a game"),
                tr!("No se graba nada todavía", "Nothing is being recorded yet"),
                tr!(
                    "Abre un juego y el replay empieza solo.",
                    "Open a game and the replay starts on its own."
                ),
            )
        };
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap(px(20.))
            .mt(px(22.))
            .pt(px(20.))
            .border_t_1()
            .border_color(th.line)
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(th.secondary)
                            .child(
                                div()
                                    .w(px(10.))
                                    .h(px(10.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(th.muted),
                            )
                            .child(status),
                    )
                    .child(
                        div()
                            .text_size(px(26.))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(relative(1.6))
                            .text_color(th.secondary)
                            .child(hint),
                    ),
            )
            .when(!away, |d| {
                d.child(
                    ghost(th, "force-capture")
                        .gap(px(10.))
                        .h(px(46.))
                        .px(px(16.))
                        .rounded(px(14.))
                        .text_size(px(13.))
                        .child(icon("play", 15., th.secondary))
                        .child(tr!("Grabar igual ahora", "Record anyway"))
                        .on_click(cx.listener(|this, _, _, _| {
                            this.controller.send(C::Force(true));
                        })),
                )
            })
    }

    fn replay_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let waiting = self.state.waiting && !self.state.paused;
        let available = trf!(
            "{:.0} MB de video",
            "{:.0} MB of video",
            self.state.buffer_bytes as f64 / 1e6
        );
        let label = match &self.state.game {
            Some(game) => trf!(
                "Grabando {game} · {available}",
                "Recording {game} · {available}"
            ),
            None if self.state.forced => trf!(
                "Grabando sin juego · {available}",
                "Recording without a game · {available}"
            ),
            None => trf!("Disponible · {available}", "Available · {available}"),
        };
        let seconds = self.state.profile.seconds.max(4);
        let labels = [
            (seconds, 0.),
            (seconds * 3 / 4, 0.25),
            (seconds / 2, 0.5),
            (seconds / 4, 0.75),
        ];
        let mut ticks = div()
            .relative()
            .h(px(16.))
            .mt(px(10.))
            .text_size(px(11.))
            .font_family(theme::mono())
            .text_color(th.muted);
        // En una tarjeta angosta, la última marca se montaría sobre «ahora».
        let narrow = self
            .tape_slot
            .get()
            .is_some_and(|tape| tape.size.width < px(372.));
        let labels = labels.into_iter().take(if narrow { 3 } else { 4 });
        for (back, at) in labels {
            ticks = ticks.child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(at))
                    .child(tick(back)),
            );
        }
        ticks = ticks.child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .text_color(th.accent_text)
                .child(tr!("ahora", "now")),
        );
        let wide = self.wide;
        card(th)
            .p(px(24.))
            .children(self.spot(Spot::Replay))
            .when(wide, |d| d.flex_1().min_h(px(0.)))
            .child({
                // Room for the tape; `Shell` draws it here on its own layer. A changed
                // position asks for one full redraw so the layer follows.
                let slot = self.tape_slot.clone();
                let shift = self.shift;
                div()
                    .relative()
                    .map(|d| {
                        if wide {
                            d.flex_1().min_h(px(132.))
                        } else {
                            d.h(px(132.))
                        }
                    })
                    .mx(px(-2.))
                    .child(
                        canvas(
                            move |mut bounds, window, _| {
                                // Sin lo que falta para que la página llegue: la capa
                                // lo agrega sola y no hay que redibujar toda la ventana.
                                bounds.origin.y -= shift;
                                let bounds =
                                    bounds.map(|v| gpui::px((f32::from(v) * 8.).round() / 8.));
                                if slot.get() != Some(bounds) {
                                    slot.set(Some(bounds));
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
            })
            .child(ticks)
            .when(waiting, |d| d.child(self.waiting_footer(th, cx)))
            .when(!waiting, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .justify_between()
                        .gap(px(16.))
                        .mt(px(22.))
                        .pt(px(20.))
                        .border_t_1()
                        .border_color(th.line)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(th.secondary)
                                        .child(label),
                                )
                                .when(self.state.forced, |d| {
                                    d.child(
                                        div()
                                            .id("unforce-capture")
                                            .cursor_pointer()
                                            .text_size(px(12.))
                                            .text_color(th.muted)
                                            .underline()
                                            .child(tr!(
                                                "Volver a esperar un juego",
                                                "Go back to waiting for a game"
                                            ))
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.controller.send(C::Force(false));
                                            })),
                                    )
                                })
                                .child(
                                    div()
                                        .id("replay-time")
                                        .cursor_pointer()
                                        .font_family(theme::mono())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(60.))
                                        .line_height(relative(0.95))
                                        .child(clock(
                                            self.state.seconds.min(self.state.profile.seconds),
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_tab(Tab::Clips, cx)
                                        })),
                                ),
                        )
                        .child(
                            cta(th, "save-clip")
                                .h(px(52.))
                                .pl(px(18.))
                                .pr(px(10.))
                                .rounded(px(16.))
                                .text_size(px(15.))
                                .child(icon("save", 19., th.on_accent))
                                .child(tr!("Guardar clip", "Save clip"))
                                .child(kbd(th, self.state.hotkey.label(), true))
                                .opacity(if self.state.seconds > 0 { 1. } else { 0.45 })
                                .on_click(cx.listener(|this, _, _, _| {
                                    if this.state.seconds > 0 {
                                        this.save_clip();
                                    }
                                })),
                        ),
                )
            })
    }

    pub(super) fn capture(&mut self, th: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let monitor = self.state.profile.monitor;
        let p = self.state.profile.clone();
        let open = self.menu.then_some(());
        let menu = self
            .fades
            .source
            .step(open, &mut self.beat)
            .map(|(_, shown)| self.source_menu(th, shown, cx));
        let source_row = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                ghost(th, "source-button")
                    .h(px(38.))
                    .rounded(px(12.))
                    .text_size(px(13.))
                    .child(icon(
                        if monitor { "monitor" } else { "window" },
                        16.,
                        th.text,
                    ))
                    .child(if monitor {
                        tr!("Pantalla completa", "Full screen")
                    } else {
                        tr!("Ventana del juego", "Game window")
                    })
                    .child(icon("chev", 15., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = !this.menu;
                        cx.notify();
                    })),
            )
            .child(mono_text(
                format!(
                    "{}p · {} FPS · {} {}",
                    p.height,
                    p.fps,
                    p.codec.name(),
                    if self.state.software_encoding {
                        "CPU"
                    } else {
                        "GPU"
                    }
                ),
                12.,
                th.secondary,
            ))
            .child(
                div()
                    .id("edit-profile")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .cursor_pointer()
                    .hover({
                        let c = th.text;
                        move |s| s.text_color(c)
                    })
                    .child(tr!("Editar", "Edit"))
                    .child(icon("chevr", 13., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Clips, cx))),
            )
            .children(menu);

        let wide = self.wide;
        let left = div()
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink()
            // Las dos columnas caben así en la ventana más chica. Si tuvieran que
            // encogerse, GPUI calcularía de más el alto de la página.
            .flex_basis(px(460.))
            .min_w(px(420.))
            .max_w(px(640.))
            .gap(px(28.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(h1(th, tr!("Captura", "Capture")))
                    .child(widgets::backed(th, source_row).mt(px(6.))),
            )
            .child(self.mixer(th, cx))
            .child(self.record_card(th, cx))
            .when(wide, |d| d.child(self.ptt_card(th, cx)));

        let right = div()
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink()
            .flex_basis(px(340.))
            .min_w(px(340.))
            .justify_end()
            .gap(px(16.))
            // En una ventana baja, la página crece y se desplaza: esta columna ocupa lo
            // que está a la vista, para que guardar un clip no quede más abajo.
            .when(!wide, |d| {
                d.min_h(px(self.tall))
                    .pt(px(24.))
                    .child(self.ptt_card(th, cx))
            })
            .when(wide, |d| d.child(self.recent_clips(th, cx)))
            .child(self.replay_card(th, cx));

        vec![
            div()
                .flex()
                .gap(px(40.))
                .w_full()
                .map(|d| {
                    if wide {
                        d.h_full()
                    } else {
                        d.flex_none().items_start()
                    }
                })
                .child(left)
                .child(right)
                .into_any_element(),
        ]
    }
}
