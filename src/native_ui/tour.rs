//! Presentación de lo nuevo: se abre una vez después de actualizar y enseña las funciones
//! principales de una en una, con un botón que lleva a cada una. La lista completa sigue
//! en la hoja de Novedades.
use super::{
    Studio, Tab,
    theme::{self, Theme, px},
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

/// Adónde lleva el botón de un paso.
#[derive(Clone, Copy)]
enum Go {
    To(Tab),
    /// A una opción de Ajustes, que queda señalada. No todas las versiones tienen un paso así.
    #[allow(dead_code)]
    Show(&'static str),
    /// Abre el menú «Más» del lateral.
    #[allow(dead_code)]
    More,
}

struct Step {
    name: &'static str,
    title: &'static str,
    body: &'static str,
    action: &'static str,
    go: Go,
    art: fn(&Theme) -> Div,
}

const STEPS: [Step; 6] = [
    Step {
        name: "Editor",
        title: "Sonido y video a la par",
        body: "Corregimos un fallo que podía cortar el sonido del Editor y dejarlo atrasado respecto de la imagen, sobre todo al avanzar por la línea de tiempo.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("clock", "Línea de tiempo", "Avanza el clip", false),
                    ("sound", "Sonido", "Junto a la imagen", true),
                ],
            )
        },
    },
    Step {
        name: "Discord",
        title: "Copiar un tramo para Discord",
        body: "En Recorte rápido, elige una parte del clip y cópiala lista para pegar en Discord, sin guardar un clip nuevo en la Biblioteca.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("scissors", "Recorte rápido", "Elige el tramo", false),
                    ("discord", "Copiar para Discord", "Pega con Ctrl V", true),
                ],
            )
        },
    },
    Step {
        name: "Rendimiento",
        title: "Cut descansa si no estás",
        body: "El replay se apaga tras 10 minutos sin teclado, mouse, sonido ni un juego abierto, y vuelve solo cuando regresas. Además, mostrar las teclas en todas partes le quita menos tiempo a la captura mientras juegas.",
        action: "Ver la opción",
        go: Go::Show("set-pause-away"),
        art: |th| {
            rows(
                th,
                &[
                    ("moon", "Nadie usa el PC", "El replay descansa", false),
                    ("play", "Vuelves", "Graba de nuevo solo", true),
                ],
            )
        },
    },
    Step {
        name: "Lateral",
        title: "Un lateral más simple",
        body: "El botón Más reúne las actualizaciones, la web, el repositorio y los reportes. Las pestañas y los menús cambian con más suavidad.",
        action: "Abrir Más",
        go: Go::More,
        art: |th| {
            rows(
                th,
                &[
                    ("refresh", "Actualizaciones", "Búscalas en Más", true),
                    ("globe", "Web, repositorio y reportes", "A un clic", false),
                ],
            )
        },
    },
    Step {
        name: "Telemetría",
        title: "Cuánto consume Cut",
        body: "En Ajustes › Telemetría, mira el promedio y el pico de procesador, gráfica y memoria, y con qué juego o programa Cut consume más. Las mediciones se quedan en tu PC.",
        action: "Ver el consumo",
        go: Go::Show("usage-tiles"),
        art: |th| {
            rows(
                th,
                &[
                    (
                        "chart",
                        "Procesador, gráfica y memoria",
                        "Promedio y pico",
                        true,
                    ),
                    (
                        "game",
                        "Tus juegos y programas",
                        "Con cuál consume más",
                        false,
                    ),
                ],
            )
        },
    },
    Step {
        name: "Registros",
        title: "Registros a la vista",
        body: "En Ajustes › Registros, revisa qué hizo Cut cada día, filtra los avisos y errores, y busca o copia lo que necesites. Ahora anotan más detalles y se entienden mejor.",
        action: "Ver los registros",
        go: Go::Show("records-list"),
        art: |th| {
            rows(
                th,
                &[
                    ("list", "Lo que hizo Cut", "Por día y por hora", false),
                    ("alert", "Avisos y errores", "Fáciles de encontrar", true),
                ],
            )
        },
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
            Go::To(tab) => self.set_tab(tab, cx),
            Go::Show(option) => self.show_option(option, cx),
            Go::More => self.more = true,
        }
    }

    pub(super) fn tour_dialog(&mut self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (tour, shown) = self.fades.tour.step(self.tour, &mut self.beat)?;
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
            .mt(px(20. * (1. - shown)));
        Some(
            div()
                .id("tour-scrim")
                .occlude()
                .opacity(shown)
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
