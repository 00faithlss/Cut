//! Overlays: the "Novedades" side sheet (every change of this version) and the
//! shortcut-conflict dialog.
use super::theme::px;
use super::{
    Conflict, Shortcut, Studio,
    theme::{self, Theme, hex, hexa},
    widgets::{cta, ghost, icon, kbd, mark},
};
use gpui::{prelude::*, *};
use std::time::Duration;

/// Página de Cut, su sección de novedades y el repositorio.
pub(super) const WEBSITE: &str = "https://cutreplay.pages.dev";
const NEWS_PAGE: &str = "https://cutreplay.pages.dev/#novedades";
pub(super) const REPOSITORY: &str = "https://github.com/00faithlss/Cut";
pub(super) const LICENSE_PAGE: &str = "https://cutreplay.pages.dev/licencia/";
/// Formulario para reportar un problema; Cut agrega su versión en `?v=`.
pub(super) const REPORT_PAGE: &str = "https://cutreplay.pages.dev/reportar/";

const ITEMS: [(&str, &str, &str); 17] = [
    (
        "wave",
        "Audio más continuo",
        "Cut compensa pequeñas variaciones de tiempo al mezclar el sonido del juego y las voces para reducir los entrecortes.",
    ),
    (
        "monitor",
        "Captura a 60 FPS",
        "Cut da más tiempo a la pantalla para entregar una imagen nueva antes de repetir la anterior.",
    ),
    (
        "refresh",
        "Menos consumo",
        "En nuestras pruebas, con la ventana cerrada, Cut usa cerca de un 90 % menos de memoria que la 0.6.0. Además, deja de calcular los niveles de audio que no ves si grabas en una sola pista.",
    ),
    (
        "library",
        "Biblioteca aparte",
        "La Biblioteca funciona como una ventana independiente, al igual que el editor. Ábrela desde la barra lateral o desde la bandeja con «Abrir Biblioteca».",
    ),
    (
        "sliders",
        "Ajustes compartidos",
        "La Biblioteca y la ventana principal conservan sus cambios aunque guardes preferencias en ambas a la vez.",
    ),
    (
        "wave",
        "Accesos de la Biblioteca",
        "«Ir a Captura» y el indicador de almacenamiento abren la ventana principal en Captura y Ajustes › Espacio, respectivamente.",
    ),
    (
        "scissors",
        "Recortes en curso",
        "Al cerrar la ventana de la Biblioteca, Cut espera a que termine de guardarse el recorte.",
    ),
    (
        "play",
        "Reproducción más fluida",
        "El reproductor y el Editor aprovechan las pantallas de alta frecuencia al mostrar clips de 90 y 120 FPS.",
    ),
    (
        "frame_next",
        "Fotogramas de captura",
        "En Clips › Video y audio puedes ver cuántas imágenes nuevas recibe Cut por segundo, sin contar las que repite.",
    ),
    (
        "grid",
        "Clips recientes",
        "Captura carga solo los tres últimos clips y la Biblioteca reutiliza las miniaturas al volver a abrirla.",
    ),
    (
        "folder",
        "Historial automático",
        "Con el historial en el disco, un replay de 2 minutos usa cerca de un 60 % menos de RAM. Cut usa el disco cuando el replay pasaría de 500 MB, y puedes fijar Memoria o Disco en Clips › Duración del replay.",
    ),
    (
        "clock",
        "Grabaciones largas",
        "La grabación manual y los clips cortos procesan menos audio al guardar con un historial largo.",
    ),
    (
        "monitor",
        "Inicio más liviano",
        "Al iniciar con Windows, Cut arranca directo en la bandeja sin abrir la ventana.",
    ),
    (
        "film",
        "Indicador de grabación aparte",
        "El indicador sobre el juego se abre solo mientras grabas y no necesita la ventana de Cut abierta.",
    ),
    (
        "pointer",
        "Vista previa opcional",
        "Para recorrer un clip al pasar el mouse por su miniatura, activa la vista previa en Ajustes › Comportamiento.",
    ),
    (
        "check",
        "Protección de favoritos",
        "Al aplicar el límite de espacio, Cut vuelve a consultar los favoritos para tener en cuenta los que acabas de marcar.",
    ),
    (
        "info",
        "Licencia de Cut",
        "Cut es software libre bajo la licencia GPL-3.0. El instalador la muestra antes de instalar y puedes volver a leerla desde Ajustes › Acerca de.",
    ),
];

impl Studio {
    /// Decorative band: 3 × 32 tiles that echo the shark mosaic.
    fn news_band(&self, th: &Theme) -> Div {
        let ink = if th.light { 0x1C1C18 } else { 0xEBEBEA };
        let mut band = div().flex().flex_col().gap(px(3.)).mx(px(28.)).mt(px(26.));
        for r in 0..3 {
            let mut row = div().flex().gap(px(3.));
            for c in 0..32 {
                let k = c as f64 / 31.;
                let n = super::widgets::rng(c as f64, (r * 7 + 3) as f64);
                let hot = n > 0.9 - k * 0.25 && r != 1;
                let level = 0.04 + n * 0.16 * (1. - k * 0.6);
                let color = if hot {
                    if k > 0.6 { th.accent } else { hex(0xFF8A4C) }
                } else {
                    hexa(ink, level as f32)
                };
                row = row.child(div().flex_1().h(px(8.)).rounded(px(2.)).bg(color));
            }
            band = band.child(row);
        }
        band
    }

    pub(super) fn news_sheet(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let closing = self.news_closing;
        let generation = self.news_gen;
        let version = env!("CARGO_PKG_VERSION");
        let subtitle = if self.news_from.is_empty() || self.news_from == version {
            "Esto es lo nuevo en esta versión.".to_string()
        } else {
            format!("Actualizado desde {}.", self.news_from)
        };
        let progress = move |d: f32| {
            let k = super::widgets::ease_out(d);
            if closing { 1. - d } else { k }
        };

        let mut list = div()
            .id("news-list")
            .flex_1()
            .min_h(px(0.))
            // Oculto en vez de scroll: la rueda se suaviza con `SmoothScroll`.
            .overflow_hidden()
            .track_scroll(&self.news_scroll.handle)
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, window, cx| {
                let delta = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                this.news_scroll.wheel(delta);
                cx.notify();
            }))
            .px(px(28.))
            .mt(px(24.));
        for (ic, title, body) in ITEMS {
            list = list.child(
                div()
                    .flex()
                    .gap(px(16.))
                    .py(px(18.))
                    .border_t_1()
                    .border_color(th.line)
                    .child(div().pt(px(1.)).child(icon(ic, 20., th.meter_hi)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(relative(1.55))
                                    .text_color(th.secondary)
                                    .child(body),
                            ),
                    ),
            );
        }

        let sheet = div()
            .id("news-sheet")
            .occlude()
            .absolute()
            // Starts below the title bar so the status pill and window buttons stay clear.
            .top(px(58.))
            .bottom(px(12.))
            .right(px(12.))
            .w(px(440.))
            .flex()
            .flex_col()
            .rounded(px(24.))
            .bg(th.sheet)
            .border_1()
            .border_color(th.ghost_border)
            .overflow_hidden()
            .shadow_2xl()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(22.))
                    .pr(px(22.))
                    .pl(px(28.))
                    .child(mark(th, 30.))
                    .child(
                        ghost(th, "news-x")
                            .w(px(36.))
                            .h(px(36.))
                            .justify_center()
                            .rounded(px(12.))
                            .px(px(0.))
                            .child(icon("x", 15., th.secondary))
                            .on_click(cx.listener(|this, _, _, cx| this.close_news(cx))),
                    ),
            )
            .child(self.news_band(th))
            .child(
                div()
                    .px(px(28.))
                    .pt(px(26.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(34.))
                            .line_height(relative(1.))
                            .child("Cut")
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(version),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .text_size(px(13.))
                            .line_height(relative(1.55))
                            .text_color(th.secondary)
                            .child(subtitle),
                    ),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(28.))
                    .pt(px(20.))
                    .pb(px(24.))
                    .border_t_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .id("news-ok")
                            .tab_stop(true)
                            .flex()
                            .items_center()
                            .h(px(44.))
                            .px(px(22.))
                            .rounded(px(14.))
                            .bg(th.chip_on)
                            .text_color(th.chip_on_text)
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .child("Entendido")
                            .on_click(cx.listener(|this, _, _, cx| this.close_news(cx))),
                    )
                    .child({
                        let hover = th.text;
                        div()
                            .id("news-history")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(44.))
                            .px(px(12.))
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(hover))
                            .child("Historial de cambios")
                            .child(icon("chevr", 13., th.secondary))
                            .on_click(|_, _, cx| cx.open_url(NEWS_PAGE))
                    }),
            )
            .with_animation(
                ("news-sheet-anim", generation),
                Animation::new(Duration::from_millis(if closing { 300 } else { 600 })),
                move |el, d| {
                    let k = progress(d);
                    el.opacity(k).right(px(12. - 48. * (1. - k)))
                },
            );

        let scrim = div()
            .id("news-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(th.scrim)
            .on_click(cx.listener(|this, _, _, cx| this.close_news(cx)))
            .with_animation(
                ("news-scrim-anim", generation),
                Animation::new(Duration::from_millis(if closing { 280 } else { 500 })),
                move |el, d| el.opacity(progress(d)),
            );

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(scrim)
            .child(sheet)
    }

    pub(super) fn conflict_modal(
        &mut self,
        th: &Theme,
        c: Conflict,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = c.key.label();
        let title = format!("{key} ya está en uso");
        let body = format!(
            "La usa «{}». Cada tecla solo puede tener un atajo.",
            c.owner.name()
        );
        // Con los nombres completos no caben los dos botones en una fila.
        let swap = self.swap_plan(c).map(|_| {
            format!(
                "Intercambiar con «{}»",
                match c.owner {
                    Shortcut::Save => "Guardar",
                    Shortcut::Short => "Clip corto",
                    Shortcut::Record => "Grabar",
                    Shortcut::Talk => "Hablar",
                }
            )
        });
        let rows = Shortcut::ALL.map(|shortcut| {
            let (note, used) = if shortcut == c.target {
                (Some(("La quieres aquí", th.accent_text)), Some(c.key))
            } else if shortcut == c.owner {
                (Some(("Ya la tiene", th.secondary)), Some(c.key))
            } else {
                (None, self.key_of(shortcut))
            };
            let involved = note.is_some();
            let label = used.map_or("Sin tecla".to_string(), |b| b.label());
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(13.))
                .when(shortcut != Shortcut::Save, |d| {
                    d.border_t_1().border_color(th.line)
                })
                .opacity(if involved { 1. } else { 0.6 })
                .child(icon(
                    shortcut.icon(),
                    18.,
                    if involved { th.text } else { th.muted },
                ))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(13.)).child(shortcut.name()))
                        .when_some(note, |d, (text, color)| {
                            d.child(div().text_size(px(11.)).text_color(color).child(text))
                        }),
                )
                .child(kbd(th, label, false).when(involved, |d| {
                    d.border_color(th.accent)
                        .bg(th.accent_soft)
                        .text_color(th.accent_text)
                }))
        });
        let modal = div()
            .id("conflict-modal")
            .occlude()
            .w(px(500.))
            .p(px(28.))
            .rounded(px(26.))
            .bg(th.sheet)
            .border_1()
            .border_color(th.ghost_border)
            .shadow_2xl()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(46.))
                            .h(px(46.))
                            .rounded(px(14.))
                            .bg(th.accent_soft)
                            .border_1()
                            .border_color(th.accent_edge)
                            .child(icon("alert", 22., th.accent)),
                    )
                    .child(
                        ghost(th, "conflict-x")
                            .w(px(34.))
                            .h(px(34.))
                            .px(px(0.))
                            .justify_center()
                            .rounded(px(11.))
                            .child(icon("x", 15., th.secondary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conflict = None;
                                this.flash = "Los atajos no cambiaron.".into();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(24.))
                    .line_height(relative(1.2))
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
            .child(
                div()
                    .mt(px(22.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(th.card_border)
                    .bg(th.field)
                    .overflow_hidden()
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(22.))
                    .when_some(swap, |d, label| {
                        d.child(
                            ghost(th, "conflict-swap")
                                .flex_1()
                                .justify_center()
                                .h(px(46.))
                                .rounded(px(14.))
                                .text_size(px(13.))
                                .child(icon("swap", 16., th.text))
                                .child(label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.swap_keys();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        cta(th, "conflict-retry")
                            .flex_1()
                            .h(px(46.))
                            .rounded(px(14.))
                            .text_size(px(13.))
                            .child("Elegir otra tecla")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.conflict = None;
                                this.begin_edit(c.target);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .text_center()
                    .child("Esc cancela y deja los atajos como estaban."),
            )
            .with_animation(
                "conflict-pop",
                Animation::new(Duration::from_millis(450)),
                |el, d| {
                    let k = super::widgets::ease_out(d);
                    el.opacity(k).mt(px(16. * (1. - k)))
                },
            );
        div()
            .id("conflict-scrim")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(th.modal_scrim)
            .child(modal)
    }
}
