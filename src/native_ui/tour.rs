//! Presentación de lo nuevo: se abre una vez después de actualizar y enseña las funciones
//! principales de una en una, con un botón que lleva a cada una. La lista completa sigue
//! en la hoja de Novedades.
use super::{
    Studio, Tab,
    theme::{self, Theme, hex, px},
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

/// Lo que abre el botón de un paso.
#[derive(Clone, Copy)]
enum Go {
    Tab(Tab),
    /// Una sección de Ajustes.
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

const STEPS: [Step; 8] = [
    Step {
        name: "Replay",
        title: "De la partida al escritorio",
        body: "Corregimos un fallo que podía reiniciar el historial al abrir o cerrar un juego que cambia la resolución de la pantalla.",
        action: "Ver el replay",
        go: Go::Tab(Tab::Clips),
        art: |th| {
            rows(
                th,
                &[
                    ("game", "Partida", "En el historial", true),
                    ("monitor", "Escritorio", "Continúa el replay", true),
                ],
            )
        },
    },
    Step {
        name: "Juegos",
        title: "Tus juegos vuelven a sonar",
        body: "Corregimos un error que dejaba sin sonido los clips de algunos juegos que se abren desde un launcher. Aunque silencies el launcher en el mezclador, el juego sigue sonando en tus clips.",
        action: "Ver el mezclador",
        go: Go::Tab(Tab::Capture),
        art: game_art,
    },
    Step {
        name: "Pantallazos",
        title: "Saca pantallazos con un atajo",
        body: "Guarda como PNG lo que ves en el juego o en la pantalla. Van a Imágenes › Cut y puedes cambiar la carpeta en Clips. Para empezar, activa el atajo en Ajustes.",
        action: "Activar el atajo",
        go: Go::Section(1),
        art: shot_art,
    },
    Step {
        name: "Biblioteca",
        title: "Recórtalos y cópialos en la Biblioteca",
        body: "Tus pantallazos aparecen junto a los clips, con su propio filtro. Abre uno para recortarlo o copiarlo. El recorte se guarda como una imagen nueva.",
        action: "Abrir la Biblioteca",
        go: Go::Tab(Tab::Library),
        art: crop_art,
    },
    Step {
        name: "Carpetas",
        title: "Elige cómo guardar tus clips",
        body: "En Clips, desactiva «Organizar por juego» para guardar los videos y pantallazos nuevos directamente en las carpetas que elijas. Los archivos anteriores se quedan donde están.",
        action: "Ver las carpetas",
        go: Go::Tab(Tab::Clips),
        art: |th| rows(th, &[("folder", "Organizar por juego", "Opcional", true)]),
    },
    Step {
        name: "Captura",
        title: "Tu partida tiene prioridad",
        body: "Si la captura se retrasa, Cut pausa las animaciones y espacia la carga de miniaturas para mantener la calidad que elegiste. El replay reserva menos memoria sin acortar los clips.",
        action: "Ver la captura",
        go: Go::Tab(Tab::Capture),
        art: capture_art,
    },
    Step {
        name: "Pistas",
        title: "Cada sonido, con su nombre",
        body: "El juego tiene su propia pista y su propio volumen en el mezclador. Al ver un clip, cada pista indica si el audio es del juego, del launcher o de otra aplicación.",
        action: "Ver el mezclador",
        go: Go::Tab(Tab::Capture),
        art: tracks_art,
    },
    Step {
        name: "Rendimiento",
        title: "Una Biblioteca más ágil",
        body: "Las vistas previas y la selección son más ágiles. Al cambiar de ventana se pausan las animaciones de fondo y al minimizar, las miniaturas. La Biblioteca se abre al frente y el filtro de juegos se ajusta a la ventana.",
        action: "Abrir la Biblioteca",
        go: Go::Tab(Tab::Library),
        art: library_art,
    },
];

fn label(text: &'static str, color: Hsla) -> Div {
    widgets::mono_text(text, 12., color).font_weight(FontWeight::MEDIUM)
}

/// Filas con un icono, un nombre y su estado; las marcadas van en el color de Cut.
fn rows(th: &Theme, items: &[(&'static str, &'static str, &'static str, bool)]) -> Div {
    let row = |&(name, text, note, on): &(&'static str, &'static str, &'static str, bool)| {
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
        .children(items.iter().map(row))
}

/// Una imagen de muestra, igual en los dos temas.
fn picture() -> Div {
    div()
        .relative()
        .rounded(px(14.))
        .overflow_hidden()
        .bg(linear_gradient(
            140.,
            linear_color_stop(hex(0x3A3A36), 0.),
            linear_color_stop(hex(0x1A1A18), 1.),
        ))
}

fn shot_art(th: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            picture()
                .h(px(146.))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("camera", 44., hex(0xF2F2EF))),
        )
        .child(rows(
            th,
            &[("check", "Pantallazo guardado", "Imágenes › Cut", true)],
        ))
}

fn crop_art(th: &Theme) -> Div {
    let accent = hex(theme::ACCENT);
    let corner = || div().absolute().size(px(12.)).rounded(px(3.)).bg(accent);
    let chip = |name: &'static str, text: &'static str, on: bool| {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .h(px(44.))
            .rounded(px(13.))
            .border_1()
            .border_color(if on { th.accent } else { th.ink(0.10) })
            .bg(if on { th.accent_soft } else { th.ink(0.03) })
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if on { th.text } else { th.secondary })
            .child(icon(name, 16., if on { th.accent } else { th.muted }))
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            picture().h(px(166.)).child(
                div()
                    .absolute()
                    .top(px(28.))
                    .bottom(px(28.))
                    .left(relative(0.24))
                    .w(relative(0.5))
                    .border_2()
                    .border_color(accent)
                    .bg(theme::hexa(0xFFFFFF, 0.08))
                    .child(corner().top(px(-7.)).left(px(-7.)))
                    .child(corner().top(px(-7.)).right(px(-7.)))
                    .child(corner().bottom(px(-7.)).left(px(-7.)))
                    .child(corner().bottom(px(-7.)).right(px(-7.))),
            ),
        )
        .child(
            div()
                .flex()
                .gap(px(10.))
                .child(chip("scissors", "Recortar", true))
                .child(chip("copy", "Copiar", false))
                .child(chip("save", "Guardar", false)),
        )
}

fn capture_art(th: &Theme) -> Div {
    rows(
        th,
        &[
            ("game", "Captura", "Prioritaria", true),
            ("wave", "Calidad", "Sin cambios", true),
        ],
    )
}

fn library_art(th: &Theme) -> Div {
    rows(
        th,
        &[
            ("library", "Biblioteca", "Al frente", true),
            ("wave", "Animaciones de fondo", "En pausa al salir", false),
        ],
    )
}

fn tracks_art(th: &Theme) -> Div {
    rows(
        th,
        &[
            ("game", "Tu juego", "Juego", true),
            ("sound", "Launcher", "Desactivado", false),
            ("discord", "Discord", "Aplicación", false),
        ],
    )
}

fn game_art(th: &Theme) -> Div {
    rows(
        th,
        &[
            ("game", "Tu juego", "Con sonido", true),
            ("sound", "Launcher", "En otra pista", false),
        ],
    )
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
                .h(px(38.))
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
