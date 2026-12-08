//! Presentación de lo nuevo: se abre una vez después de actualizar y enseña las funciones
//! principales de una en una, con un botón que lleva a cada una. La lista completa sigue
//! en la hoja de Novedades.
use super::{
    Studio, Tab,
    theme::{self, Theme, hex, hexa, px},
    widgets::{self, cta, ghost, icon, mark},
};
use gpui::{prelude::*, *};
use std::time::Duration;

#[derive(Clone, Copy, Default)]
pub(super) struct Tour {
    at: usize,
    /// Cambia con cada paso para repetir la animación.
    generation: usize,
}

#[derive(Clone, Copy)]
enum Go {
    Editor,
    Tab(Tab),
    /// Una tarjeta de Ajustes.
    Section(usize),
}

struct Step {
    name: &'static str,
    title: &'static str,
    body: &'static str,
    action: &'static str,
    go: Go,
    art: fn(&Theme) -> Div,
}

const STEPS: [Step; 5] = [
    Step {
        name: "Editor",
        title: "Un Editor nuevo, con texto, zoom y cámara lenta",
        body: "Abre un clip, agrega lo que quieras desde la columna izquierda y mira el resultado al instante. Q y W recortan lo que sobra antes y después del cabezal.",
        action: "Abrir el Editor",
        go: Go::Editor,
        art: editor_art,
    },
    Step {
        name: "Grabación manual",
        title: "Graba la partida completa, no solo el final",
        body: "Un botón en Captura, o el atajo que elijas, graba hasta que lo detengas. El replay sigue funcionando al mismo tiempo.",
        action: "Ir a Captura",
        go: Go::Tab(Tab::Capture),
        art: record_art,
    },
    Step {
        name: "Solo con juego",
        title: "Cut puede esperar a que abras un juego",
        body: "Si lo activas, no graba el escritorio: empieza a capturar cuando abres un juego y se detiene cuando lo cierras.",
        action: "Ver la opción",
        go: Go::Section(3),
        art: game_art,
    },
    Step {
        name: "Discord",
        title: "Tus clips en Discord, sin Nitro",
        body: "En los tres puntos de un clip elige Copiar para Discord. Cut prepara una copia de menos de 20 MB y la deja en el portapapeles: abre el chat y pégala con Ctrl V.",
        action: "Ir a la Biblioteca",
        go: Go::Tab(Tab::Library),
        art: discord_art,
    },
    Step {
        name: "HEVC y AV1",
        title: "El mismo detalle en clips más livianos",
        body: "Si tu GPU lo admite, HEVC ocupa cerca de 40 % menos que H.264 con la misma calidad. Se elige en Clips › Video y audio.",
        action: "Elegir el códec",
        go: Go::Tab(Tab::Clips),
        art: codec_art,
    },
];

fn bar(width: f32, color: Hsla) -> Div {
    div()
        .flex_none()
        .w(relative(width))
        .h(px(26.))
        .rounded(px(7.))
        .bg(color)
}

fn label(text: &'static str, color: Hsla) -> Div {
    widgets::mono_text(text, 12., color).font_weight(FontWeight::MEDIUM)
}

/// Una vista previa con un texto encima y su línea de tiempo.
fn editor_art(th: &Theme) -> Div {
    let soft = th.ink(0.10);
    let line = |parts: Vec<Div>| div().flex().gap(px(4.)).children(parts);
    let gap = |width: f32| div().flex_none().w(relative(width));
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .relative()
                .h(px(150.))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(linear_gradient(
                    140.,
                    linear_color_stop(hex(0x2A2A27), 0.),
                    linear_color_stop(hex(0x1A1A18), 1.),
                ))
                .child(
                    div()
                        .absolute()
                        .top(px(22.))
                        .left(relative(0.56))
                        .w(relative(0.34))
                        .h(px(74.))
                        .rounded(px(8.))
                        .border_2()
                        .border_color(theme::hex(theme::ACCENT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(label("2×", hex(0xF2F2EF)).text_size(px(20.))),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(20.))
                        .left(px(26.))
                        .text_size(px(28.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hex(0xF2F2EF))
                        .child("¡QUÉ JUGADA!"),
                ),
        )
        .child(line(vec![
            gap(0.1),
            bar(0.36, hexa(theme::ACCENT, 0.85))
                .flex()
                .items_center()
                .px(px(10.))
                .child(label("Texto", hex(0x0A0A0B))),
            gap(0.08),
            bar(0.3, hexa(theme::ACCENT, 0.3))
                .flex()
                .items_center()
                .px(px(10.))
                .child(label("Zoom", th.text)),
        ]))
        .child(line(vec![
            bar(0.3, soft),
            bar(0.26, th.ink(0.22))
                .flex()
                .items_center()
                .px(px(10.))
                .child(label("0,5×", th.text)),
            bar(0.4, soft),
        ]))
}

fn record_art(th: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(26.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .child(div().size(px(20.)).rounded_full().bg(th.record()))
                .child(
                    div()
                        .font_family(theme::mono())
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(62.))
                        .line_height(relative(1.))
                        .child("42:17"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(48.))
                .px(px(20.))
                .rounded(px(15.))
                .bg(th.record())
                .text_color(hex(0xFFFFFF))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().size(px(12.)).rounded(px(3.)).bg(hex(0xFFFFFF)))
                .child("Detener y guardar"),
        )
}

fn game_art(th: &Theme) -> Div {
    let row = |name: &'static str, text: &'static str, note: &'static str, on: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .p(px(16.))
            .rounded(px(16.))
            .border_1()
            .border_color(if on { th.accent } else { th.ink(0.10) })
            .bg(if on { th.accent_soft } else { th.ink(0.03) })
            .child(icon(name, 22., if on { th.accent } else { th.muted }))
            .child(
                div()
                    .flex_1()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if on { th.text } else { th.secondary })
                    .child(text),
            )
            .child(label(note, if on { th.accent_text } else { th.muted }))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(row("monitor", "Escritorio", "En espera", false))
        .child(row("game", "Tu juego", "Grabando", true))
        .child(row("globe", "Navegador", "En espera", false))
}

/// Dos barras con su nombre y su medida: cuánto ocupaba y cuánto ocupa.
fn compare(
    th: &Theme,
    before: (&'static str, &'static str),
    after: (&'static str, &'static str, f32),
) -> Div {
    let row = |name: &'static str, amount: &'static str, width: f32, on: bool| {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if on { th.text } else { th.secondary })
                            .child(name),
                    )
                    .child(
                        div()
                            .font_family(theme::mono())
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(if on { 30. } else { 18. }))
                            .line_height(relative(1.))
                            .text_color(if on { th.accent_text } else { th.muted })
                            .child(amount),
                    ),
            )
            .child(bar(width, if on { th.accent } else { th.ink(0.14) }))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(30.))
        .child(row(before.0, before.1, 1., false))
        .child(row(after.0, after.1, after.2, true))
}

fn discord_art(th: &Theme) -> Div {
    compare(
        th,
        ("Tu clip", "360 MB"),
        ("Copia para Discord", "19 MB", 0.08),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(widgets::kbd(th, "Ctrl", false))
            .child(div().text_color(th.muted).child("+"))
            .child(widgets::kbd(th, "V", false))
            .child(
                div()
                    .pl(px(6.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child("en el chat y listo"),
            ),
    )
}

fn codec_art(th: &Theme) -> Div {
    compare(th, ("H.264", "100 %"), ("HEVC", "≈ 60 %", 0.6))
}

impl Studio {
    pub(super) fn open_tour(&mut self, cx: &mut Context<Self>) {
        self.tour = Some(Tour::default());
        cx.notify();
    }

    pub(super) fn close_tour(&mut self, cx: &mut Context<Self>) {
        self.tour = None;
        self.prefs.seen_version = env!("CARGO_PKG_VERSION").into();
        self.persist();
        cx.notify();
    }

    fn tour_step(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(tour) = &mut self.tour {
            tour.at = at.min(STEPS.len() - 1);
            tour.generation += 1;
        }
        cx.notify();
    }

    fn tour_go(&mut self, go: Go, cx: &mut Context<Self>) {
        self.close_tour(cx);
        match go {
            Go::Editor => {
                if let Err(error) = super::editor::launch(self.light, &self.state.directory) {
                    self.controller.notice(error.to_string());
                }
            }
            Go::Tab(tab) => self.set_tab(tab, cx),
            Go::Section(index) => self.open_section(index, cx),
        }
    }

    pub(super) fn tour_dialog(&mut self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tour = self.tour?;
        let step = &STEPS[tour.at];
        let last = tour.at + 1 == STEPS.len();
        let go = step.go;
        let steps = STEPS.iter().enumerate().map(|(i, other)| {
            let on = i == tour.at;
            let hover = th.hover;
            div()
                .id(("tour-step", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(42.))
                .px(px(12.))
                .rounded(px(12.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(if on { th.text } else { th.muted })
                .when(on, |d| d.bg(th.nav_on).font_weight(FontWeight::SEMIBOLD))
                .when(!on, move |d| d.hover(move |s| s.bg(hover)))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded_full()
                        .bg(if i <= tour.at {
                            th.accent
                        } else {
                            th.ink(0.16)
                        }),
                )
                .child(other.name)
                .on_click(cx.listener(move |this, _, _, cx| this.tour_step(i, cx)))
        });
        let side = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(250.))
            .p(px(24.))
            .border_r_1()
            .border_color(th.line)
            .child(mark(th, 34.))
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child("Lo nuevo en"),
            )
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .gap(px(8.))
                    .text_size(px(28.))
                    .line_height(relative(1.1))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Cut")
                    .child(
                        div()
                            .font_family(theme::mono())
                            .font_weight(FontWeight::MEDIUM)
                            .child(env!("CARGO_PKG_VERSION")),
                    ),
            )
            .child(
                div()
                    .mt(px(24.))
                    .mx(px(-12.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(steps),
            )
            .child(div().flex_1())
            .child({
                let hover = th.text;
                div()
                    .id("tour-all")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(hover))
                    .child("Ver todos los cambios")
                    .child(icon("chevr", 12., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_tour(cx);
                        this.open_news(cx);
                    }))
            });
        let page = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(290.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(px(40.))
                    .rounded(px(20.))
                    .bg(th.field)
                    .border_1()
                    .border_color(th.field_border)
                    .child((step.art)(th)),
            )
            .child(
                div()
                    .mt(px(26.))
                    .text_size(px(25.))
                    .line_height(relative(1.2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(step.title),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(14.))
                    .line_height(relative(1.6))
                    .text_color(th.secondary)
                    .child(step.body),
            )
            .with_animation(
                ("tour-page", tour.generation),
                Animation::new(Duration::from_millis(380)),
                |el, d| {
                    let k = widgets::ease_out(d);
                    el.opacity(k).ml(px(18. * (1. - k)))
                },
            );
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .mt(px(22.))
            .child(
                cta(th, "tour-go")
                    .h(px(46.))
                    .px(px(20.))
                    .rounded(px(14.))
                    .text_size(px(14.))
                    .child(step.action)
                    .on_click(cx.listener(move |this, _, _, cx| this.tour_go(go, cx))),
            )
            .child(div().flex_1())
            .when(tour.at > 0, |d| {
                d.child(
                    ghost(th, "tour-back")
                        .h(px(46.))
                        .px(px(18.))
                        .rounded(px(14.))
                        .text_size(px(14.))
                        .child("Atrás")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tour_step(tour.at.saturating_sub(1), cx);
                        })),
                )
            })
            .child(
                ghost(th, "tour-next")
                    .h(px(46.))
                    .px(px(18.))
                    .rounded(px(14.))
                    .text_size(px(14.))
                    .child(if last { "Terminar" } else { "Siguiente" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if last {
                            this.close_tour(cx);
                        } else {
                            this.tour_step(tour.at + 1, cx);
                        }
                    })),
            );
        let dialog = div()
            .id("tour")
            .occlude()
            .relative()
            .flex()
            .w(px(980.))
            .h(px(620.))
            .rounded(px(28.))
            .overflow_hidden()
            .bg(th.sheet)
            .border_1()
            .border_color(th.ghost_border)
            .shadow_2xl()
            .child(side)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .p(px(28.))
                    .pt(px(62.))
                    .child(page)
                    .child(footer),
            )
            .child(
                ghost(th, "tour-x")
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .size(px(34.))
                    .px(px(0.))
                    .justify_center()
                    .rounded(px(11.))
                    .child(icon("x", 14., th.secondary))
                    .on_click(cx.listener(|this, _, _, cx| this.close_tour(cx))),
            )
            .with_animation(
                "tour-in",
                Animation::new(Duration::from_millis(480)),
                |el, d| {
                    let k = widgets::ease_out(d);
                    el.opacity(k).mt(px(20. * (1. - k)))
                },
            );
        Some(
            div()
                .id("tour-scrim")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .pt(px(40.))
                .bg(th.modal_scrim)
                .child(dialog)
                .into_any_element(),
        )
    }
}
