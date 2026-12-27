//! La sección Telemetría de Ajustes: cuánto usa Cut en promedio, su pico y con qué juego o
//! programa consume más.
use super::{
    Studio, Tab,
    finder::Section,
    theme::{self, Theme, px},
    widgets::{card, divider, ghost, h2, icon, mono_text},
};
use crate::lang::{Label, text};
use crate::{
    controller::Command as C,
    library::{self, Local},
    telemetry::{Book, KEEP_DAYS, Metric, Order, Peak, Summary, Tally, duration},
};
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

/// Cada período: cuántos días, contando hoy, y cómo se llama.
const RANGES: [(i64, Label); 3] = [
    (1, text("Hoy", "Today")),
    (7, text("7 días", "7 days")),
    (KEEP_DAYS, text("30 días", "30 days")),
];
const METRICS: [(Metric, Label); 3] = [
    (Metric::Processor, text("Procesador", "Processor")),
    (Metric::Graphics, text("Gráfica", "Graphics")),
    (Metric::Memory, text("Memoria", "Memory")),
];
const REFRESH: Duration = Duration::from_secs(2);
/// Lo que espera el segundo clic para borrar.
const CONFIRM: Duration = Duration::from_secs(4);
/// Programas a la vista; los demás gastan menos.
const ROWS: usize = 8;

#[derive(Default)]
pub(super) struct Usage {
    range: usize,
    metric: Metric,
    book: Option<Book>,
    loading: bool,
    read: Option<Instant>,
    /// Se pidió borrar y falta confirmarlo.
    erase: Option<Instant>,
}

/// Un texto de una línea que termina en «…» si no cabe. Con `truncate`, gpui se queda con la
/// primera medida, hecha a veces sin saber el ancho, y lo corta a media letra.
fn one_line(text: impl Into<SharedString>) -> Div {
    div()
        .min_w(px(0.))
        .text_ellipsis()
        .line_clamp(1)
        .child(text.into())
}

/// Cuándo fue el pico, "Hoy · 15:38", y debajo con qué: "Hades · ventana abierta".
fn moment(peak: &Peak, today: Local, recorded: bool) -> [Div; 2] {
    let when = Local::parse(&peak.at).map(|day| library::when_label(day, today));
    let doing = peak.part.doing().map(|doing| {
        if recorded {
            format!(" · {doing}")
        } else {
            doing.to_owned()
        }
    });
    [
        one_line(when.unwrap_or_default()),
        div()
            .flex()
            .when(recorded, |d| d.child(one_line(peak.program.clone())))
            .children(doing.map(|doing| div().flex_none().whitespace_nowrap().child(doing))),
    ]
}

impl Studio {
    /// Relee lo guardado mientras se muestra la sección, y pide que se guarde al día.
    pub(super) fn usage_poll(&mut self, cx: &mut Context<Self>) {
        if self
            .usage
            .erase
            .is_some_and(|asked| asked.elapsed() >= CONFIRM)
        {
            self.usage.erase = None;
            cx.notify();
        }
        let wanted =
            self.visible && self.tab == Tab::Settings && self.finder.section == Section::Usage;
        if !wanted || self.usage.loading || self.usage.read.is_some_and(|at| at.elapsed() < REFRESH)
        {
            return;
        }
        self.usage.loading = true;
        self.controller.send(C::Telemetry(Order::Watch));
        let executor = cx.background_executor().clone();
        let work = cx.background_spawn(async move {
            // El proceso de fondo guarda lo que tenía pendiente antes de leerlo.
            executor.timer(Duration::from_millis(120)).await;
            Book::load()
        });
        cx.spawn(async move |this, cx| {
            let book = work.await;
            let _ = this.update(cx, |this, cx| {
                this.usage.loading = false;
                this.usage.read = Some(Instant::now());
                if this.usage.book.as_ref() != Some(&book) {
                    this.usage.book = Some(book);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn erase_usage(&mut self) {
        if self.usage.erase.take().is_none() {
            self.usage.erase = Some(Instant::now());
            return;
        }
        self.controller.send(C::Telemetry(Order::Clear));
        self.usage.book = Some(Book::default());
        self.usage.read = Some(Instant::now());
    }

    pub(super) fn usage_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let on = self.prefs.telemetry;
        let ranges = self.segmented(
            th,
            "seg-usage",
            RANGES
                .iter()
                .map(|(_, name)| name.get().to_string())
                .collect(),
            self.usage.range,
            false,
            30.,
            12.,
            false,
            |this, i| this.usage.range = i,
            cx,
        );
        let summary = self
            .usage
            .book
            .as_ref()
            .map(|book| book.summary(RANGES[self.usage.range].0))
            .unwrap_or_default();
        let empty = summary.recording.seconds + summary.idle.seconds <= 0.;
        let card = card(th)
            .flex_none()
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.))
                    .child(h2(tr!("Consumo de Cut", "Cut's resource usage")))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(th.muted)
                            .child(trf!("Se guarda {KEEP_DAYS} días, solo en tu PC", "Kept for {KEEP_DAYS} days, only on your PC")),
                    ),
            )
            .child(
                self.setting_row(
                    th,
                    "set-telemetry",
                    tr!("Medir el consumo", "Measure usage"),
                    tr!("Mira cada 5 segundos cuánto usa Cut y con qué juego o programa. No se envía nada.", "Checks every 5 seconds how much Cut uses and with which game or program. Nothing is sent."),
                    on,
                    true,
                )
                .mt(px(8.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.telemetry = !this.prefs.telemetry;
                    this.persist();
                    let order = Order::Enable(this.prefs.telemetry);
                    this.controller.send(C::Telemetry(order));
                    this.usage.read = None;
                    cx.notify();
                })),
            )
            .child(divider(th))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(20.))
                    .mt(px(22.))
                    .child(title(tr!("Promedio y pico", "Average and peak")))
                    .child(div().w(px(280.)).flex_none().child(ranges)),
            );
        if empty {
            return card.child(
                div()
                    .mt(px(18.))
                    .p(px(22.))
                    .rounded(px(16.))
                    .bg(th.field)
                    .border_1()
                    .border_color(th.field_border)
                    .text_size(px(13.))
                    .text_color(th.muted)
                    .child(match (&self.usage.book, on) {
                        (None, _) => tr!("Leyendo las mediciones…", "Reading the measurements…"),
                        (_, true) => {
                            tr!(
                                "Todavía no hay mediciones. La primera llega en unos segundos.",
                                "No measurements yet. The first one arrives in a few seconds."
                            )
                        }
                        (_, false) => tr!(
                            "No hay mediciones de este período.",
                            "There are no measurements for this period."
                        ),
                    }),
            );
        }
        let tiles =
            METRICS.map(|(metric, name)| self.usage_tile(th, metric, name.get(), &summary, cx));
        card.child(
            self.lit(
                th,
                "usage-tiles",
                div().flex().gap(px(14.)).mt(px(18.)).children(tiles),
            ),
        )
        .child(
            div()
                .mt(px(12.))
                .text_size(px(12.))
                .text_color(th.muted)
                .child(tr!("El procesador y la gráfica se miden sobre el total del equipo, como en el Administrador de tareas.", "Processor and graphics are measured against your whole PC, as in Task Manager.")),
        )
        .child(self.lit(th, "usage-programs", self.usage_programs(th, &summary)))
        .child(self.usage_footer(th, &summary, cx))
    }

    /// Una medida con su promedio, su pico y lo que usa ahora. Elegirla ordena la lista.
    fn usage_tile(
        &self,
        th: &Theme,
        metric: Metric,
        name: &'static str,
        summary: &Summary,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.usage.metric == metric;
        // Antes de la primera grabación, lo único medido es Cut en espera.
        let recorded = summary.recording.seconds > 0.;
        let tally = if recorded {
            &summary.recording
        } else {
            &summary.idle
        };
        let text = |value: Option<f64>| value.map_or_else(|| "—".into(), |v| metric.text(v));
        let line = |label: &'static str, value: String| {
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(th.secondary)
                        .child(label),
                )
                .child(mono_text(value, 12., th.text).whitespace_nowrap())
        };
        let now = summary.now.as_ref();
        let peak = tally.peak(metric);
        let hover = th.ghost_hover;
        let focus = th.accent;
        div()
            .id(("usage-tile", metric as usize))
            .tab_stop(true)
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .p(px(18.))
            .rounded(px(18.))
            .bg(if selected { th.accent_soft } else { th.field })
            .border_1()
            .border_color(if selected {
                th.accent_edge
            } else {
                th.field_border
            })
            .cursor_pointer()
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .focus(move |s| s.border_color(focus))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .mt(px(12.))
                    .font_family(theme::mono())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(26.))
                    .line_height(relative(1.1))
                    .whitespace_nowrap()
                    .child(text(tally.average(metric))),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child(if recorded {
                        tr!("Promedio mientras graba", "Average while recording")
                    } else {
                        tr!("Promedio sin grabar", "Average when not recording")
                    }),
            )
            .child(div().my(px(14.)).child(divider(th)))
            .child(line(tr!("Pico", "Peak"), text(peak.map(|peak| peak.value))))
            .child(
                div()
                    .mt(px(3.))
                    .mb(px(10.))
                    .h(px(34.))
                    .text_size(px(11.))
                    .line_height(px(17.))
                    .text_color(th.muted)
                    .children(
                        peak.into_iter()
                            .flat_map(|peak| moment(peak, Local::now(), recorded)),
                    ),
            )
            .child(line(
                tr!("Ahora", "Now"),
                text(now.and_then(|now| now.values[metric as usize])),
            ))
            .when(metric == Metric::Graphics, |d| {
                let encoder = tally.encoder();
                d.child(
                    line(
                        tr!("Codificador, promedio", "Encoder, average"),
                        text(encoder),
                    )
                    .mt(px(8.)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.usage.metric = metric;
                cx.notify();
            }))
    }

    /// Los juegos y programas con los que Cut gasta más mientras graba.
    fn usage_programs(&self, th: &Theme, summary: &Summary) -> Div {
        let metric = self.usage.metric;
        let list = summary.ranking(metric);
        let most = list.first().map_or(1., |(.., value)| value.max(0.01));
        let row = |(name, tally, value): &(&str, &Tally, f64)| {
            let peak = tally
                .peak(metric)
                .map(|peak| trf!("Pico {}", "Peak {}", metric.text(peak.value)));
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .py(px(11.))
                .border_t_1()
                .border_color(th.line)
                .child(
                    div()
                        .w(px(210.))
                        .flex_none()
                        .child(
                            one_line(name.to_string())
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            div()
                                .mt(px(3.))
                                .text_size(px(11.))
                                .text_color(th.muted)
                                .child(trf!("{} medidos", "{} measured", duration(tally.seconds))),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(8.))
                        .rounded(px(4.))
                        .bg(th.ink(0.06))
                        .child(
                            div()
                                .h_full()
                                .w(relative((value / most) as f32))
                                .min_w(px(4.))
                                .rounded(px(4.))
                                .bg(th.accent),
                        ),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(mono_text(metric.text(*value), 13., th.text).whitespace_nowrap())
                        .child(
                            div()
                                .mt(px(3.))
                                .text_size(px(11.))
                                .text_color(th.muted)
                                .whitespace_nowrap()
                                .children(peak),
                        ),
                )
        };
        let by = match metric {
            Metric::Processor => tr!(
                "Promedio de procesador mientras graba",
                "Average processor use while recording"
            ),
            Metric::Graphics => tr!(
                "Promedio de gráfica mientras graba",
                "Average graphics use while recording"
            ),
            Metric::Memory => tr!(
                "Promedio de memoria mientras graba",
                "Average memory use while recording"
            ),
        };
        let more = list.len().saturating_sub(ROWS);
        div()
            .mt(px(28.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.))
                    .mb(px(12.))
                    .child(title(tr!("Con qué consume más", "What uses the most")))
                    .child(div().text_size(px(12.)).text_color(th.muted).child(by)),
            )
            .when(list.is_empty(), |d| {
                d.child(div().text_size(px(13.)).text_color(th.muted).child(tr!(
                    "Aparece tras grabar al menos un minuto con un juego o programa.",
                    "Shows up after recording for at least a minute with a game or program."
                )))
            })
            .children(list.iter().take(ROWS).map(row))
            .when(more > 0, |d| {
                d.child(
                    div()
                        .pt(px(10.))
                        .border_t_1()
                        .border_color(th.line)
                        .text_size(px(12.))
                        .text_color(th.muted)
                        .child(if more == 1 {
                            tr!("Y 1 más con menos consumo.", "And 1 more with lower usage.")
                                .to_string()
                        } else {
                            trf!(
                                "Y {more} más con menos consumo.",
                                "And {more} more with lower usage."
                            )
                        }),
                )
            })
    }

    fn usage_footer(&self, th: &Theme, summary: &Summary, cx: &mut Context<Self>) -> Div {
        let idle = &summary.idle;
        let note = (summary.recording.seconds > 0. && idle.seconds >= 60.)
            .then(|| {
                Some(trf!(
                    "Sin grabar, Cut usa en promedio {} de procesador y {} de memoria.",
                    "When not recording, Cut uses {} of the processor and {} of memory on average.",
                    Metric::Processor.text(idle.average(Metric::Processor)?),
                    Metric::Memory.text(idle.average(Metric::Memory)?)
                ))
            })
            .flatten();
        let asked = self.usage.erase.is_some();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .mt(px(22.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .children(note),
            )
            .child(
                ghost(th, "usage-erase")
                    .when(asked, |d| d.border_color(th.accent_edge))
                    .child(icon("trash", 14., th.text))
                    .child(if asked {
                        tr!("Haz clic otra vez para borrar", "Click again to delete")
                    } else {
                        tr!("Borrar mediciones", "Delete measurements")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.erase_usage();
                        cx.notify();
                    })),
            )
    }
}

fn title(text: &'static str) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
