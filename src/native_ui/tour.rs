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
    /// A una opción de Ajustes, que queda señalada.
    Show(&'static str),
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
        name: "Discord",
        title: "Tu clip, nítido en 20 MB",
        body: "«Copiar para Discord» y la opción Liviano del Editor aprovechan mejor el espacio: un clip de 30 segundos suele conservar 1080p y 60 FPS. La copia tarda un poco más en prepararse.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("film", "Clip de 30 segundos", "1080p · 60 FPS", false),
                    ("discord", "Copiar para Discord", "Hasta 20 MB", true),
                ],
            )
        },
    },
    Step {
        name: "Guardado",
        title: "Edita sin miedo a perderlo",
        body: "El Editor guarda tu trabajo mientras editas. Al volver a abrir el clip, sigues donde lo dejaste.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("pencil", "Cierras el Editor", "Se guarda solo", false),
                    ("save", "Vuelves a abrir el clip", "Sigues igual", true),
                ],
            )
        },
    },
    Step {
        name: "Teclado y mouse",
        title: "Que se vea cómo lo hiciste",
        body: "Muestra las teclas y los clics de la partida en el video, y se ven en cualquier programa. Actívalo en Ajustes › Grabación, donde eliges su forma, tamaño y lugar con una vista previa, o que se vean solo en Cut para poder quitarlos después.",
        action: "Ir a Ajustes",
        go: Go::Show("set-keys"),
        art: |th| {
            rows(
                th,
                &[
                    ("keyboard", "Mostrar teclado y mouse", "Activado", true),
                    ("play", "Dónde se ven", "En todas partes", true),
                ],
            )
        },
    },
    Step {
        name: "Fragmentos",
        title: "Ordena, repite y congela",
        body: "Cambia el orden de los fragmentos con Ctrl y las flechas, o repite uno con Ctrl+D. El audio, los textos y los zooms se mueven con ellos. Con la tecla H detienes la imagen en el mejor momento.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("swap", "Mover", "Ctrl ← →", false),
                    ("copy", "Duplicar", "Ctrl D", false),
                    ("freeze", "Congelar la imagen", "H", true),
                ],
            )
        },
    },
    Step {
        name: "Color y texto",
        title: "Dale tu estilo",
        body: "Ajusta la luz, el contraste y el color, o empieza con los estilos Vivo, Cine y B/N. Elige también si el texto aparece, sube o salta al entrar, y usa el nuevo tamaño XL.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("sun", "Color del video", "Vivo, Cine o B/N", true),
                    ("text", "Textos con entrada", "Hasta XL", true),
                ],
            )
        },
    },
    Step {
        name: "Ajustes",
        title: "Encuentra cada cosa",
        body: "Los ajustes se dividen en secciones y tienen un buscador: escribe lo que quieres cambiar y Cut te lleva a la opción. En Acerca de está también el nuevo tutorial, un recorrido corto que muestra cómo guardar un clip y dónde está cada cosa.",
        action: "Ir a Ajustes",
        go: Go::To(Tab::Settings),
        art: |th| {
            rows(
                th,
                &[
                    ("search", "Buscar un ajuste", "Ctrl F", true),
                    ("sliders", "Secciones", "Todo más cerca", false),
                    ("play", "Tutorial", "Acerca de", false),
                ],
            )
        },
    },
    Step {
        name: "Ondas",
        title: "Ves lo que suena",
        body: "Las ondas de Captura y del Editor siguen el sonido real de tu clip, con sus golpes y sus pausas. Al abrir Cut, ves también el audio que ya estaba en el replay.",
        action: "Ir a Captura",
        go: Go::To(Tab::Capture),
        art: |th| {
            rows(
                th,
                &[
                    ("wave", "Audio del replay", "Completo", true),
                    ("mic", "Cada fuente", "En vivo", false),
                ],
            )
        },
    },
    Step {
        name: "Precisión",
        title: "Cortes más fluidos y precisos",
        body: "La vista previa pasa de un fragmento a otro sin la pausa que se notaba en los cortes. Acerca la línea de tiempo hasta 32×, usa las velocidades 0,75× y 4×, y oye al instante si mantienes el tono.",
        action: "Ir a la Biblioteca",
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    ("zoom_in", "Línea de tiempo", "Hasta 32×", true),
                    ("clock", "Velocidad", "De 0,25× a 4×", false),
                    ("sound", "Mantener el tono", "Al instante", false),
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
