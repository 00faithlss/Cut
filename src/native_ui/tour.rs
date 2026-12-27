//! Presentación de lo nuevo: se abre una vez después de actualizar y enseña las funciones
//! principales de una en una, con un botón que lleva a cada una. La lista completa sigue
//! en la hoja de Novedades.
use super::{
    Studio, Tab,
    theme::{self, Theme, px},
    widgets::{self, cta, ghost, icon, mark},
};
use crate::lang::{Label, same, text};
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
    name: Label,
    title: Label,
    body: Label,
    action: Label,
    go: Go,
    art: fn(&Theme) -> Div,
}

const STEPS: [Step; 6] = [
    Step {
        name: text("Idioma", "Language"),
        title: text("Cut en inglés", "Cut in English"),
        body: text(
            "Ahora puedes usar Cut en español o en inglés. Cut elige uno según el idioma de Windows, y lo cambias cuando quieras en Ajustes › General.",
            "You can now use Cut in English or Spanish. Cut picks one based on your Windows language, and you can change it anytime in Settings › General.",
        ),
        action: text("Elegir el idioma", "Choose language"),
        go: Go::Show("set-language"),
        art: |th| {
            let english = crate::lang::english();
            let mark = |on| {
                if on {
                    text("En uso", "In use")
                } else {
                    same("")
                }
            };
            rows(
                th,
                &[
                    ("globe", same("Español"), mark(!english), !english),
                    ("globe", same("English"), mark(english), english),
                ],
            )
        },
    },
    Step {
        name: text("Flechas", "Arrows"),
        title: text("De un clip a otro", "From one clip to the next"),
        body: text(
            "Con un clip o un pantallazo abierto, pasa al anterior o al siguiente con las flechas del teclado o los botones de los lados. Para retroceder o avanzar 5 segundos en el video, usa Mayús y las flechas.",
            "With a clip or screenshot open, go to the previous or next one with the arrow keys or the buttons on the sides. To jump back or forward 5 seconds in the video, use Shift and the arrows.",
        ),
        action: text("Ir a la Biblioteca", "Go to Library"),
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    (
                        "chevl",
                        text("Flecha izquierda", "Left arrow"),
                        text("El clip anterior", "The previous clip"),
                        false,
                    ),
                    (
                        "chevr",
                        text("Flecha derecha", "Right arrow"),
                        text("El clip siguiente", "The next clip"),
                        true,
                    ),
                ],
            )
        },
    },
    Step {
        name: text("Sonidos", "Sounds"),
        title: text("Un sonido para cada cosa", "A sound for each type of save"),
        body: text(
            "Los clips, los clips cortos y los pantallazos ahora suenan distinto, para que sepas qué guardaste sin salir del juego. Puedes apagar los sonidos en Ajustes › Grabación.",
            "Clips, short clips, and screenshots now sound different, so you know what you saved without leaving the game. You can turn the sounds off in Settings › Recording.",
        ),
        action: text("Ver la opción", "See the option"),
        go: Go::Show("set-sound"),
        art: |th| {
            rows(
                th,
                &[
                    (
                        "film",
                        same("Clip"),
                        text("El de siempre", "Same as before"),
                        false,
                    ),
                    (
                        "clock",
                        text("Clip corto", "Short clip"),
                        text("Sonido nuevo", "New sound"),
                        true,
                    ),
                    (
                        "camera",
                        text("Pantallazo", "Screenshot"),
                        text("Sonido nuevo", "New sound"),
                        true,
                    ),
                ],
            )
        },
    },
    Step {
        name: text("Biblioteca", "Library"),
        title: text("Sin clics en el fondo", "No clicks in the background"),
        body: text(
            "Corregimos un error de la Biblioteca que dejaba usar los botones de atrás, como Ordenar, mientras veías un clip o un pantallazo.",
            "We fixed a Library bug that let you use the buttons behind, like Sort, while viewing a clip or screenshot.",
        ),
        action: text("Ir a la Biblioteca", "Go to Library"),
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    (
                        "play",
                        text("Ves un clip", "You're watching a clip"),
                        text("Sus controles responden", "Its controls respond"),
                        true,
                    ),
                    (
                        "sliders",
                        text("El fondo", "The background"),
                        text("Espera a que lo cierres", "Waits until you close it"),
                        false,
                    ),
                ],
            )
        },
    },
    Step {
        name: text("Avisos", "Notices"),
        title: text("Avisos más claros", "Clearer notices"),
        body: text(
            "Si un clip está dañado o ya no está en su carpeta, la Biblioteca te lo dice en vez de mostrarlo en negro. Los avisos de abajo se quitan solos después de unos segundos.",
            "If a clip is damaged or no longer in its folder, the Library tells you instead of showing a black screen. The notices at the bottom go away on their own after a few seconds.",
        ),
        action: text("Ir a la Biblioteca", "Go to Library"),
        go: Go::To(Tab::Library),
        art: |th| {
            rows(
                th,
                &[
                    (
                        "alert",
                        text("Un clip dañado", "A damaged clip"),
                        text("Te dice qué pasó", "Tells you what happened"),
                        true,
                    ),
                    (
                        "clock",
                        text("Un aviso", "A notice"),
                        text("Se quita solo", "Goes away on its own"),
                        false,
                    ),
                ],
            )
        },
    },
    Step {
        name: same("Web"),
        title: text("Cut tiene nueva dirección", "Cut has a new address"),
        body: text(
            "La página ahora es cutreplay.cl, y los enlaces de la app te llevan ahí.",
            "The website is now cutreplay.cl, and the links in the app take you there.",
        ),
        action: text("Abrir Más", "Open More"),
        go: Go::More,
        art: |th| {
            rows(
                th,
                &[
                    (
                        "globe",
                        text("Página web", "Website"),
                        same("cutreplay.cl"),
                        true,
                    ),
                    (
                        "flag",
                        text("Reportar un problema", "Report a problem"),
                        text("También ahí", "There too"),
                        false,
                    ),
                ],
            )
        },
    },
];

fn label(text: &'static str, color: Hsla) -> Div {
    widgets::mono_text(text, 12., color).font_weight(FontWeight::MEDIUM)
}

/// Filas con un icono, un nombre y su estado; las marcadas van en el color de Cut.
fn rows(th: &Theme, items: &[(&'static str, Label, Label, bool)]) -> Div {
    let row = |&(name, text, note, on): &(&'static str, Label, Label, bool)| {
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
                    .child(text.get()),
            )
            .child(label(
                note.get(),
                if on { th.accent_text } else { th.muted },
            ))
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
                .child(other.name.get())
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
                    .child(tr!("Lo nuevo en", "What's new in")),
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
                    .child(tr!("Ver todos los cambios", "See all changes"))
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
                    .child(step.title.get()),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(14.))
                    .line_height(relative(1.6))
                    .text_color(th.secondary)
                    .child(step.body.get()),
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
                    .child(step.action.get())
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
                        .child(tr!("Atrás", "Back"))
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
                    .child(if last {
                        tr!("Terminar", "Finish")
                    } else {
                        tr!("Siguiente", "Next")
                    })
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
