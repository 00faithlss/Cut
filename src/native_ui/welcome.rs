//! Tutorial del primer inicio: recorre la ventana real, ilumina la parte de la que habla
//! cada paso y oscurece el resto. Se puede repetir desde Ajustes › Acerca de.
use super::{
    Studio, Tab,
    theme::{self, Theme, hexa, px},
    widgets::{self, cta, ghost, icon, kbd, mark, mono_text},
};
use crate::lang::{Label, text};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

/// Una parte de la ventana que el tutorial señala.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Spot {
    Replay,
    Mixer,
    Clips,
    Library,
    Editor,
    Settings,
}

struct Step {
    /// Lo que se señala y la pestaña donde está; sin nada, la tarjeta va al centro.
    spot: Option<(Spot, Tab)>,
    title: Label,
    /// `{clip}` es lo que dura un clip y `{tecla}`, el atajo para guardarlo.
    body: Label,
}

const STEPS: [Step; 8] = [
    Step {
        spot: None,
        title: text("Te damos la bienvenida a Cut", "Welcome to Cut"),
        body: text(
            "Cut graba mientras juegas y recuerda solo {clip}. Cuando pase algo bueno, lo guardas, aunque ya haya pasado.",
            "Cut records while you play and only remembers {clip}. When something good happens, you save it, even after the fact.",
        ),
    },
    Step {
        spot: Some((Spot::Replay, Tab::Capture)),
        title: text("Guarda lo que acaba de pasar", "Save what just happened"),
        body: text(
            "Pulsa {tecla} sin salir del juego, o usa este botón. Cut guarda {clip} como un video.",
            "Press {tecla} without leaving the game, or use this button. Cut saves {clip} as a video.",
        ),
    },
    Step {
        spot: Some((Spot::Mixer, Tab::Capture)),
        title: text("Elige qué se oye", "Choose what gets recorded"),
        body: text(
            "Aquí ves lo que suena en tu PC y tu micrófono. Apaga lo que no quieras en tus clips y ajusta el volumen del resto.",
            "Here you see what's playing on your PC and your microphone. Turn off what you don't want in your clips and adjust the volume of the rest.",
        ),
    },
    Step {
        spot: Some((Spot::Clips, Tab::Clips)),
        title: text("Decide cómo se graba", "Decide how it records"),
        body: text(
            "En Clips eliges entre la pantalla completa o solo el juego, cuánto dura cada clip, su calidad y la carpeta donde se guarda.",
            "In Clips you choose between the full screen or just the game, how long each clip is, its quality, and the folder where it's saved.",
        ),
    },
    Step {
        spot: Some((Spot::Library, Tab::Capture)),
        title: text("Encuentra tus clips", "Find your clips"),
        body: text(
            "La Biblioteca los reúne en su propia ventana. Míralos, marca tus favoritos y usa «Copiar para Discord» para pegarlos en un chat.",
            "The Library gathers them in its own window. Watch them, mark your favorites, and use “Copy for Discord” to paste them in a chat.",
        ),
    },
    Step {
        spot: Some((Spot::Editor, Tab::Capture)),
        title: text("Edítalos sin salir de Cut", "Edit them without leaving Cut"),
        body: text(
            "En el Editor recortas, unes videos y agregas texto, zoom o cámara lenta. Al exportar se crea un video nuevo y tu clip sigue igual.",
            "In the Editor you trim, join videos, and add text, zoom, or slow motion. Exporting creates a new video and your clip stays the same.",
        ),
    },
    Step {
        spot: Some((Spot::Settings, Tab::Settings)),
        title: text("Ajusta Cut a tu gusto", "Make Cut yours"),
        body: text(
            "Cambia los atajos, configura tu micrófono o muestra tu teclado y mouse en los clips. El buscador te lleva a cada opción.",
            "Change the shortcuts, set up your microphone, or show your keyboard and mouse in your clips. The search box takes you to each option.",
        ),
    },
    Step {
        spot: None,
        title: text("Todo listo para jugar", "Ready to play"),
        body: text(
            "Puedes cerrar esta ventana: Cut sigue grabando y su icono queda junto al reloj de Windows. Para guardar un clip, pulsa {tecla}.",
            "You can close this window: Cut keeps recording and its icon stays next to the Windows clock. To save a clip, press {tecla}.",
        ),
    },
];

/// Dónde quedó cada parte en el último cuadro. Solo se mide con el tutorial abierto.
pub(super) type Spots = Rc<RefCell<HashMap<Spot, Bounds<Pixels>>>>;

pub(super) struct Welcome {
    at: usize,
    /// Cambia con cada paso para repetir la animación.
    generation: usize,
    /// El hueco se desliza desde donde estaba en el paso anterior.
    from: Option<Bounds<Pixels>>,
    hole: Rc<Cell<Option<Bounds<Pixels>>>>,
    moved: Instant,
}

impl Welcome {
    pub(super) fn new() -> Self {
        Self {
            at: 0,
            generation: 0,
            from: None,
            hole: Rc::default(),
            moved: Instant::now(),
        }
    }

    /// La cinta del replay va sobre la página: solo se deja ver dentro del hueco.
    pub(super) fn shows_tape(&self) -> bool {
        matches!(STEPS[self.at].spot, Some((Spot::Replay, _)))
    }
}

const SLIDE: Duration = Duration::from_millis(360);
const WIDE: f32 = 360.;
const CENTERED: f32 = 480.;
const GAP: f32 = 18.;

/// "los últimos 30 segundos" o "el último minuto".
fn span(seconds: u64) -> String {
    match seconds {
        60 => tr!("el último minuto", "the last minute").into(),
        s if s % 60 == 0 => trf!("los últimos {} minutos", "the last {} minutes", s / 60),
        s => trf!("los últimos {s} segundos", "the last {s} seconds"),
    }
}

/// Un punto entre dos rectángulos.
fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, k: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * k;
    Bounds::from_corners(
        point(mix(from.left(), to.left()), mix(from.top(), to.top())),
        point(
            mix(from.right(), to.right()),
            mix(from.bottom(), to.bottom()),
        ),
    )
}

/// Al lado de lo que se señala, donde haya espacio, sin salirse de `area`.
fn place(
    hole: Bounds<Pixels>,
    card: Size<Pixels>,
    area: Bounds<Pixels>,
    gap: Pixels,
) -> Point<Pixels> {
    let inside = |at: Point<Pixels>| {
        point(
            at.x.min(area.right() - gap - card.width)
                .max(area.left() + gap),
            at.y.min(area.bottom() - gap - card.height)
                .max(area.top() + gap),
        )
    };
    let middle = hole.center() - point(card.width / 2., card.height / 2.);
    let (right, left) = (hole.right() + gap, hole.left() - gap - card.width);
    let (below, above) = (hole.bottom() + gap, hole.top() - gap - card.height);
    inside(if right + card.width + gap <= area.right() {
        point(right, middle.y)
    } else if left >= area.left() + gap {
        point(left, middle.y)
    } else if below + card.height + gap <= area.bottom() {
        point(middle.x, below)
    } else {
        point(middle.x, above)
    })
}

/// El replay en un dibujo: de todo lo que suena, solo lo último queda guardado.
fn story(th: &Theme, seconds: u64, key: String) -> Div {
    const BARS: usize = 56;
    const KEPT: usize = 20;
    let bars = (0..BARS).map(|i| {
        let wave = widgets::rng(i as f64, 7.) as f32;
        let kept = i >= BARS - KEPT;
        div()
            .flex_1()
            .h(px(6. + 34. * wave * wave))
            .rounded(px(2.))
            .bg(if kept { th.accent } else { th.ink(0.16) })
    });
    let kept = KEPT as f32 / BARS as f32;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(20.))
        .rounded(px(18.))
        .bg(th.field)
        .border_1()
        .border_color(th.field_border)
        .child(
            div()
                .flex()
                .items_center()
                .h(px(44.))
                .gap(px(3.))
                .children(bars),
        )
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .w(relative(1. - kept))
                        .text_size(px(12.))
                        .text_color(th.muted)
                        .child(tr!("Se olvida", "Forgotten")),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(mono_text(
                            format!("−{}:{:02}", seconds / 60, seconds % 60),
                            12.,
                            th.accent_text,
                        ))
                        .child(kbd(th, key, false)),
                ),
        )
}

impl Studio {
    pub(super) fn open_welcome(&mut self, cx: &mut Context<Self>) {
        self.welcome = Some(Welcome::new());
        self.set_tab(Tab::Capture, cx);
        cx.notify();
    }

    pub(super) fn close_welcome(&mut self, cx: &mut Context<Self>) {
        self.welcome = None;
        self.spots.borrow_mut().clear();
        self.prefs.tutorial = false;
        self.persist();
        self.set_tab(Tab::Capture, cx);
        cx.notify();
    }

    fn welcome_step(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(welcome) = &mut self.welcome else {
            return;
        };
        if at >= STEPS.len() {
            self.close_welcome(cx);
            return;
        }
        welcome.at = at;
        welcome.generation += 1;
        welcome.from = welcome.hole.get();
        welcome.moved = Instant::now();
        self.set_tab(STEPS[at].spot.map_or(Tab::Capture, |spot| spot.1), cx);
        cx.notify();
    }

    /// Las flechas mueven el tutorial. Devuelve si la tecla era para él.
    pub(super) fn welcome_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.welcome.as_ref().map(|welcome| welcome.at) else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "right" | "enter" => self.welcome_step(at + 1, cx),
            "left" => self.welcome_step(at.saturating_sub(1), cx),
            _ => {}
        }
        true
    }

    /// Mide la parte que lo contiene, para que el tutorial la encuentre.
    pub(super) fn spot(&self, spot: Spot) -> Option<impl IntoElement + use<>> {
        self.welcome.as_ref()?;
        let spots = self.spots.clone();
        Some(
            canvas(
                move |bounds, _, _| {
                    spots.borrow_mut().insert(spot, bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    fn welcome_card(&self, th: &Theme, welcome: &Welcome, cx: &mut Context<Self>) -> AnyElement {
        let at = welcome.at;
        let step = &STEPS[at];
        let centered = step.spot.is_none();
        let (first, last) = (at == 0, at + 1 == STEPS.len());
        let seconds = self.state.profile.seconds;
        let key = self.state.hotkey.label();
        let body = step
            .body
            .get()
            .replace("{clip}", &span(seconds))
            .replace("{tecla}", &key);
        let dots = (0..STEPS.len()).map(|i| {
            div()
                .h(px(6.))
                .w(px(if i == at { 18. } else { 6. }))
                .rounded_full()
                .bg(if i == at {
                    th.accent
                } else if i < at {
                    th.accent_edge
                } else {
                    th.ink(0.16)
                })
        });
        let hover = th.text;
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(22.))
            .when(!last, |d| {
                d.child(
                    div()
                        .id("welcome-skip")
                        .tab_stop(true)
                        .py(px(8.))
                        .text_size(px(13.))
                        .text_color(th.muted)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .focus(move |s| s.text_color(hover))
                        .child(tr!("Saltar tutorial", "Skip tutorial"))
                        .on_click(cx.listener(|this, _, _, cx| this.close_welcome(cx))),
                )
            })
            .child(div().flex_1())
            .when(!first, |d| {
                d.child(
                    ghost(th, "welcome-back")
                        .h(px(40.))
                        .px(px(14.))
                        .rounded(px(13.))
                        .text_size(px(13.))
                        .child(tr!("Atrás", "Back"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.welcome_step(at.saturating_sub(1), cx);
                        })),
                )
            })
            .child(
                cta(th, "welcome-next")
                    .h(px(40.))
                    .px(px(16.))
                    .rounded(px(13.))
                    .text_size(px(13.))
                    .child(match (first, last) {
                        (true, _) => tr!("Empezar", "Start"),
                        (_, true) => tr!("Terminar", "Finish"),
                        _ => tr!("Siguiente", "Next"),
                    })
                    .when(!last, |d| d.child(icon("arrow", 14., th.on_accent)))
                    .on_click(cx.listener(move |this, _, _, cx| this.welcome_step(at + 1, cx))),
            );
        let title = div()
            .text_size(px(if centered { 25. } else { 19. }))
            .line_height(relative(1.2))
            .font_weight(FontWeight::SEMIBOLD)
            .child(step.title.get());
        let text = div()
            .mt(px(8.))
            .text_size(px(14.))
            .line_height(relative(1.55))
            .text_color(th.secondary)
            .child(body);
        div()
            .id("welcome-card")
            .occlude()
            .flex()
            .flex_col()
            .w(px(if centered { CENTERED } else { WIDE }))
            .p(px(if centered { 30. } else { 22. }))
            .rounded(px(24.))
            .bg(th.sheet)
            .border_1()
            .border_color(th.ghost_border)
            .shadow_2xl()
            .font_family(theme::sans())
            .text_color(th.text)
            .when(centered, |d| d.child(mark(th, 44.).mb(px(18.))))
            .when(!centered, |d| {
                d.child(
                    mono_text(
                        trf!("{at} de {}", "{at} of {}", STEPS.len() - 2),
                        11.,
                        th.muted,
                    )
                    .mb(px(10.)),
                )
            })
            .child(title)
            .child(text)
            .when(first, |d| {
                d.child(div().mt(px(20.)).child(story(th, seconds, key.clone())))
            })
            .when(last, |d| {
                d.child(
                    div()
                        .mt(px(12.))
                        .text_size(px(13.))
                        .line_height(relative(1.5))
                        .text_color(th.muted)
                        .child(tr!(
                            "Puedes repetir este tutorial en Ajustes › Acerca de.",
                            "You can replay this tutorial in Settings › About."
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(5.))
                    .mt(px(if centered { 24. } else { 18. }))
                    .children(dots),
            )
            .child(footer)
            .with_animation(
                ("welcome-card", welcome.generation),
                Animation::new(Duration::from_millis(300)),
                |el, d| el.opacity(widgets::ease_out(d)),
            )
            .into_any_element()
    }

    pub(super) fn welcome_layer(&self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let welcome = self.welcome.as_ref()?;
        let mut card = self.welcome_card(th, welcome, cx);
        let spot = STEPS[welcome.at].spot.map(|spot| spot.0);
        let (spots, shared) = (self.spots.clone(), welcome.hole.clone());
        let (from, moved) = (welcome.from, welcome.moved);
        let scrim = hexa(0x050505, if th.light { 0.36 } else { 0.7 });
        let ring = th.accent;
        // Todo se coloca al medir el cuadro: la página ya se midió, así que el hueco sigue a
        // la parte señalada aunque cambie el tamaño de la ventana.
        let layer = canvas(
            move |view, window, cx| {
                let size = card.layout_as_root(AvailableSpace::min_size(), window, cx);
                let mut area = view;
                area.origin.y += px(46.);
                area.size.height -= px(46.);
                let target = spot
                    .and_then(|spot| spots.borrow().get(&spot).copied())
                    .map(|bounds| bounds.dilate(px(6.)).intersect(&area));
                let k = widgets::ease_out(
                    (moved.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.),
                );
                if k < 1. {
                    window.request_animation_frame();
                }
                let hole = target.map(|to| between(from.unwrap_or(view), to, k));
                shared.set(hole);
                let at = target.map_or_else(
                    || area.center() - point(size.width / 2., size.height / 2.),
                    |hole| place(hole, size, area, px(GAP)),
                );
                card.prepaint_at(at, window, cx);
                (card, hole)
            },
            move |view, (mut card, hole), window, cx| {
                match hole {
                    // Un borde enorme deja libre solo el hueco, con sus esquinas redondas.
                    Some(hole) => {
                        let far = view.size.width + view.size.height;
                        let round = px(22.).min(hole.size.height / 2.);
                        window.paint_quad(quad(
                            hole.dilate(far),
                            far + round,
                            transparent_black(),
                            far,
                            scrim,
                            BorderStyle::default(),
                        ));
                        window.paint_quad(quad(
                            hole,
                            round,
                            transparent_black(),
                            gpui::px(2.),
                            ring,
                            BorderStyle::default(),
                        ));
                    }
                    None => window.paint_quad(fill(view, scrim)),
                }
                card.paint(window, cx);
            },
        )
        .size_full();
        Some(
            div()
                .id("welcome")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    // Enter ya pulsa el botón que tiene el foco.
                    if event.keystroke.key != "enter" {
                        this.welcome_key(event, cx);
                    }
                }))
                .child(layer)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, STEPS, Spot, between, place, span};
    use gpui::{point, px, size};

    #[test]
    fn la_tarjeta_no_tapa_lo_que_señala_ni_se_sale() {
        let card = size(px(324.), px(230.));
        for (wide, high) in [(1000., 680.), (1180., 780.), (1920., 1040.), (2560., 1400.)] {
            let area = Bounds::new(point(px(0.), px(46.)), size(px(wide), px(high - 46.)));
            let holes = [
                // Un botón de la barra, el mezclador y la tarjeta del replay.
                Bounds::new(point(px(20.), px(330.)), size(px(64.), px(62.))),
                Bounds::new(point(px(104.), px(184.)), size(px(536.), px(390.))),
                Bounds::new(point(px(wide - 410.), px(282.)), size(px(376.), px(380.))),
            ];
            for hole in holes {
                let at = Bounds::new(place(hole, card, area, px(16.)), card);
                assert!(at.left() >= area.left() && at.right() <= area.right());
                assert!(at.top() >= area.top() && at.bottom() <= area.bottom());
                assert!(!at.intersects(&hole), "{wide}x{high} {hole:?} {at:?}");
            }
        }
    }

    #[test]
    fn el_hueco_se_desliza_de_un_sitio_a_otro() {
        let from = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let to = Bounds::new(point(px(200.), px(50.)), size(px(20.), px(10.)));
        assert_eq!(between(from, to, 0.), from);
        assert_eq!(between(from, to, 1.), to);
        assert_eq!(between(from, to, 0.5).left(), px(100.));
    }

    #[test]
    fn la_duracion_se_lee_en_una_frase() {
        assert_eq!(span(30), "los últimos 30 segundos");
        assert_eq!(span(60), "el último minuto");
        assert_eq!(span(300), "los últimos 5 minutos");
    }

    #[test]
    fn el_tutorial_empieza_y_termina_al_centro_sin_repetir() {
        assert!(STEPS[0].spot.is_none() && STEPS[STEPS.len() - 1].spot.is_none());
        let spots: Vec<Spot> = STEPS
            .iter()
            .filter_map(|step| step.spot)
            .map(|s| s.0)
            .collect();
        assert_eq!(spots.len(), STEPS.len() - 2);
        for (i, spot) in spots.iter().enumerate() {
            assert!(!spots[..i].contains(spot));
        }
    }
}
