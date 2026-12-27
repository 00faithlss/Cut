//! La sección Registros de Ajustes: lo que Cut fue anotando, por día, con filtros y buscador.
use super::{
    Studio, Tab,
    editor::field::Field,
    finder::{Section, plain},
    motion,
    theme::{self, Theme, px},
    widgets::{card, ghost, h2, icon, mono_text},
};
use crate::{
    controller::Command as C,
    library::{self, Local},
    log_reader::{self, Day, Record, Show},
    logs::{self, Level},
};
use gpui::{prelude::*, *};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_secs(2);
/// Lo que se ve "Copiado".
const COPIED: Duration = Duration::from_millis(1500);
/// Desde qué fila de arriba se ofrece volver al registro más reciente.
const FAR: usize = 5;

/// Lo que se copió hace un momento.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Copied {
    All,
    /// Una línea, por su lugar en el día.
    Line(usize),
}

pub(super) struct Records {
    pub(super) field: Entity<Field>,
    pub(super) focused: bool,
    show: Show,
    /// El día elegido; sin elegir, el último.
    wanted: Option<String>,
    day: Option<Rc<Day>>,
    /// Los registros que pasan el filtro, por su lugar en el día.
    shown: Rc<Vec<usize>>,
    /// Cambió el filtro: se aplica al dibujar, donde se puede leer el buscador.
    stale: bool,
    list: ListState,
    /// El botón para volver al registro más reciente.
    back: motion::Shown<()>,
    loading: bool,
    read: Option<Instant>,
    copied: Option<(Copied, Instant)>,
}

impl Records {
    pub(super) fn new(light: bool, cx: &mut Context<Studio>) -> Self {
        let field = cx.new(|cx| {
            let mut field = Field::new(String::new(), cx);
            field.light = light;
            field.limit = 80;
            field
        });
        cx.observe(&field, |this, _, cx| {
            this.filter_records(cx);
            this.records.list.reset(this.records.shown.len());
            cx.notify();
        })
        .detach();
        Self {
            field,
            focused: false,
            show: Show::default(),
            wanted: None,
            day: None,
            shown: Rc::default(),
            stale: false,
            list: ListState::new(0, ListAlignment::Top, gpui::px(200.)),
            back: motion::Shown::default(),
            loading: false,
            read: None,
            copied: None,
        }
    }

    fn is_copied(&self, what: Copied) -> bool {
        self.copied.is_some_and(|(copied, _)| copied == what)
    }
}

/// Los registros que se muestran: los del filtro que tienen todas las palabras buscadas.
fn matching(records: &[Record], show: Show, query: &str) -> Vec<usize> {
    let query = plain(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    records
        .iter()
        .enumerate()
        .filter(|(_, record)| show.has(record.level))
        .filter(|(_, record)| {
            if words.is_empty() {
                return true;
            }
            let text = plain(&format!(
                "{} {} {}",
                record.time(),
                record.area,
                record.text
            ));
            words.iter().all(|word| text.contains(word))
        })
        .map(|(i, _)| i)
        .collect()
}

impl Studio {
    fn filter_records(&mut self, cx: &App) {
        let query = self.records.field.read(cx).text().to_owned();
        let shown = self
            .records
            .day
            .as_ref()
            .map(|day| matching(&day.records, self.records.show, &query))
            .unwrap_or_default();
        self.records.shown = Rc::new(shown);
    }

    /// Relee los archivos en otro hilo mientras se ve la sección.
    pub(super) fn records_poll(&mut self, cx: &mut Context<Self>) {
        let wanted =
            self.visible && self.tab == Tab::Settings && self.finder.section == Section::Records;
        let r = &mut self.records;
        if r.copied.is_some_and(|(_, at)| at.elapsed() >= COPIED) {
            r.copied = None;
            cx.notify();
        }
        if !wanted {
            // Un día puede ocupar varios megas y casi nunca se está mirando.
            if r.day.is_some() && !r.loading {
                r.day = None;
                r.read = None;
                r.shown = Rc::default();
                r.list.reset(0);
            }
            return;
        }
        if r.loading || r.read.is_some_and(|at| at.elapsed() < REFRESH) {
            return;
        }
        r.loading = true;
        let day = r.wanted.clone();
        let known = r.day.as_ref().map(|day| (day.date.clone(), day.bytes));
        let work = cx.background_spawn({
            let day = day.clone();
            async move {
                let known = known.as_ref().map(|(day, bytes)| (day.as_str(), *bytes));
                log_reader::read(&logs::directory(), day.as_deref(), known)
            }
        });
        cx.spawn(async move |this, cx| {
            let fresh = work.await;
            let _ = this.update(cx, |this, cx| {
                this.records.loading = false;
                // Se eligió otro día mientras tanto.
                if this.records.wanted != day {
                    this.records.read = None;
                    return;
                }
                this.records.read = Some(Instant::now());
                if let Some(fresh) = fresh {
                    this.take_records(fresh, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Cambia lo que se muestra sin mover lo que se estaba leyendo.
    fn take_records(&mut self, fresh: Day, cx: &App) {
        let old = self.records.day.replace(Rc::new(fresh));
        let before = self.records.shown.len();
        self.filter_records(cx);
        let after = self.records.shown.len();
        let (list, day) = (&self.records.list, self.records.day.as_ref());
        let grew = old.zip(day).is_some_and(|(old, day)| {
            old.date == day.date && day.records.ends_with(&old.records) && after >= before
        });
        if !grew {
            list.reset(after);
            return;
        }
        let top = list.logical_scroll_top();
        list.splice(0..0, after - before);
        if top.item_ix == 0 && top.offset_in_item <= gpui::px(1.) {
            // Quien mira lo más reciente lo sigue viendo.
            list.scroll_to(ListOffset::default());
        }
    }

    pub(super) fn open_records(&mut self, cx: &mut Context<Self>) {
        self.open_section(Section::Records, cx);
    }

    /// Pasa a un día más reciente (-1) o más antiguo (+1).
    fn move_day(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(day) = self.records.day.clone() else {
            return;
        };
        let at = day.days.iter().position(|other| *other == day.date);
        let Some(to) = at.and_then(|at| at.checked_add_signed(step)) else {
            return;
        };
        if let Some(date) = day.days.get(to) {
            // El último no se fija: al cambiar de día sigue siendo el último.
            self.records.wanted = (to > 0).then(|| date.clone());
            self.records.read = None;
            cx.notify();
        }
    }

    fn copy_records(&mut self, what: Copied, cx: &mut Context<Self>) {
        let Some(day) = self.records.day.clone() else {
            return;
        };
        let text = match what {
            Copied::Line(at) => day.records.get(at).map(Record::line).unwrap_or_default(),
            // En el orden del archivo, del más antiguo al más reciente.
            Copied::All => {
                let lines = self.records.shown.iter().rev();
                lines
                    .map(|at| day.records[*at].line())
                    .collect::<Vec<_>>()
                    .join("\r\n")
            }
        };
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.records.copied = Some((what, Instant::now()));
            cx.notify();
        }
    }

    pub(super) fn records_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let show = self.records.show;
        let index = Show::ALL
            .iter()
            .position(|(other, _)| *other == show)
            .unwrap_or(0);
        let filter = self.segmented(
            th,
            "seg-records",
            Show::ALL
                .iter()
                .map(|(_, name)| name.get().to_string())
                .collect(),
            index,
            false,
            34.,
            13.,
            false,
            |this, i| {
                this.records.show = Show::ALL[i].0;
                this.records.stale = true;
            },
            cx,
        );
        if std::mem::take(&mut self.records.stale) {
            self.filter_records(cx);
            self.records.list.reset(self.records.shown.len());
        }
        let far = self.records.list.logical_scroll_top().item_ix >= FAR;
        let back = self
            .records
            .back
            .step(far.then_some(()), &mut self.beat)
            .map(|(_, shown)| self.latest_button(th, shown, cx));
        let field = self.records.field.clone();
        let search = self.search_box(
            th,
            "records-search",
            &field,
            self.records.focused,
            tr!("Buscar en los registros", "Search logs"),
            cx,
        );
        let copied = self.records.is_copied(Copied::All);
        // La lista ocupa lo que queda de la ventana: así la página no se desplaza también.
        let room = f32::from(self.scroll.bounds().size.height) / theme::scale();
        let height = (room - 400.).clamp(260., 1200.);
        card(th)
            .flex_none()
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.))
                    .child(h2(tr!("Registros de Cut", "Cut logs")))
                    .child(div().text_size(px(12.)).text_color(th.muted).child(trf!(
                        "Se guardan {} días, solo en tu PC",
                        "Kept for {} days, only on your PC",
                        logs::KEEP_DAYS
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(20.))
                    .child(self.day_picker(th, cx))
                    .child(div().flex_1())
                    .child(
                        ghost(th, "records-copy")
                            .child(icon(if copied { "check" } else { "copy" }, 14., th.text))
                            .child(if copied {
                                tr!("Copiado", "Copied")
                            } else {
                                tr!("Copiar", "Copy")
                            })
                            .on_click(
                                cx.listener(|this, _, _, cx| this.copy_records(Copied::All, cx)),
                            ),
                    )
                    .child(
                        self.lit(
                            th,
                            "open-logs",
                            ghost(th, "open-logs")
                                .child(icon("folder", 14., th.text))
                                .child(tr!("Abrir la carpeta de registros", "Open logs folder")),
                        )
                        .on_click(cx.listener(|this, _, _, _| this.controller.send(C::Logs))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .mt(px(14.))
                    .child(div().w(px(340.)).flex_none().child(filter))
                    .child(search.flex_1().min_w(px(0.))),
            )
            .child(
                self.lit(
                    th,
                    "records-list",
                    div()
                        .mt(px(14.))
                        .relative()
                        .h(px(height))
                        .child(self.records_list(th, cx))
                        .children(back),
                ),
            )
    }

    /// Va arriba de la lista: ahí nunca tapa los últimos renglones, que no se pueden subir más.
    fn latest_button(&self, th: &Theme, shown: f32, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .top(px(12. - 8. * (1. - shown)))
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .opacity(shown)
            .child(
                // El fondo va aparte: el del botón es translúcido y dejaría ver las filas.
                div()
                    .rounded(px(11.))
                    .bg(th.menu)
                    .shadow_lg()
                    // Un clic aquí no copia la fila de abajo; la rueda sigue moviendo la lista.
                    .block_mouse_except_scroll()
                    .child(
                        ghost(th, "records-latest")
                            .child(
                                icon("chev", 14., th.text)
                                    .with_transformation(Transformation::rotate(percentage(0.5))),
                            )
                            .child(tr!("Ir al más reciente", "Go to the latest"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.records.list.scroll_to(ListOffset::default());
                                cx.notify();
                            })),
                    ),
            )
    }

    fn day_picker(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let day = self.records.day.as_deref();
        let at = day.and_then(|day| day.days.iter().position(|other| *other == day.date));
        let last = day.map_or(0, |day| day.days.len().saturating_sub(1));
        let arrow = |id: &'static str, flip: bool, on: bool| {
            ghost(th, id)
                .w(px(34.))
                .px(px(0.))
                .justify_center()
                .when(!on, |d| d.opacity(0.35).cursor_default())
                .child(icon("chevr", 14., th.text).when(flip, |i| {
                    i.with_transformation(Transformation::rotate(percentage(0.5)))
                }))
        };
        let (title, detail) = day
            .and_then(|day| Local::parse(&day.date))
            .map(|day| library::day_title(day, Local::now()))
            .unwrap_or_default();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                arrow("records-older", true, at.is_some_and(|at| at < last))
                    .on_click(cx.listener(|this, _, _, cx| this.move_day(1, cx))),
            )
            .child(
                arrow("records-newer", false, at.is_some_and(|at| at > 0))
                    .on_click(cx.listener(|this, _, _, cx| this.move_day(-1, cx))),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(th.muted)
                            .whitespace_nowrap()
                            .child(detail),
                    ),
            )
    }

    fn records_list(&self, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let r = &self.records;
        let frame = div()
            .size_full()
            .overflow_hidden()
            .rounded(px(16.))
            .bg(th.field)
            .border_1()
            .border_color(th.field_border);
        let Some(day) = r.day.clone().filter(|_| !r.shown.is_empty()) else {
            let searching = !r.field.read(cx).text().is_empty();
            let text = match (&r.day, r.show) {
                (None, _) => tr!("Leyendo los registros…", "Reading the logs…"),
                _ if searching => tr!(
                    "Nada coincide con lo que buscas.",
                    "Nothing matches your search."
                ),
                (_, Show::Errors) => tr!("Sin errores este día.", "No errors this day."),
                (_, Show::Problems) => tr!(
                    "Sin avisos ni errores este día.",
                    "No warnings or errors this day."
                ),
                _ => tr!(
                    "No hay registros de este día.",
                    "There are no logs for this day."
                ),
            };
            return frame
                .p(px(22.))
                .text_size(px(13.))
                .text_color(th.muted)
                .child(text)
                .into_any_element();
        };
        let (shown, th, view) = (r.shown.clone(), *th, cx.entity().downgrade());
        let copied = r.copied.map(|(what, _)| what);
        frame
            .id("records-frame")
            // La rueda mueve la lista, no la página.
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                list(r.list.clone(), move |ix, _, _| {
                    let Some((at, record)) = shown
                        .get(ix)
                        .and_then(|at| Some((*at, day.records.get(*at)?)))
                    else {
                        return div().into_any_element();
                    };
                    let view = view.clone();
                    line(&th, ix, record, copied == Some(Copied::Line(at)))
                        .on_click(move |_, _, cx| {
                            let _ =
                                view.update(cx, |this, cx| this.copy_records(Copied::Line(at), cx));
                        })
                        .into_any_element()
                })
                .size_full(),
            )
            .into_any_element()
    }
}

/// Una fila: la hora, si es un problema, la parte de Cut y lo que pasó.
fn line(th: &Theme, ix: usize, record: &Record, copied: bool) -> Stateful<Div> {
    let (label, color) = match record.level {
        Level::Detail => (tr!("dato", "detail"), th.muted),
        Level::Info => ("", th.muted),
        Level::Warn => (tr!("aviso", "warning"), th.warn_text),
        Level::Error => ("error", th.on_accent),
    };
    let error = record.level == Level::Error;
    let start = record.start();
    let hover = th.hover;
    div()
        .id(("record", ix))
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.))
        .px(px(16.))
        .py(px(7.))
        .text_size(px(12.))
        .line_height(relative(1.45))
        .cursor_pointer()
        .when(ix > 0, |d| d.border_t_1().border_color(th.line))
        .when(start, |d| d.bg(th.nav_on))
        .hover(move |s| s.bg(hover))
        .child(
            mono_text(record.time().to_owned(), 11., th.muted)
                .w(px(70.))
                .flex_none(),
        )
        .child(
            div().w(px(46.)).flex_none().flex().child(
                div()
                    .text_size(px(11.))
                    .text_color(color)
                    .when(error, |d| {
                        d.px(px(6.))
                            .rounded(px(6.))
                            .bg(th.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(label),
            ),
        )
        .child(
            div()
                .w(px(92.))
                .flex_none()
                .text_color(th.secondary)
                .truncate()
                .child(record.area.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_color(if record.level == Level::Detail {
                    th.secondary
                } else {
                    th.text
                })
                .when(start || error, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(record.text.clone()),
        )
        .child(
            div()
                .w(px(14.))
                .flex_none()
                .pt(px(2.))
                .when(copied, |d| d.child(icon("check", 13., th.accent_text))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn el_buscador_mira_la_hora_la_parte_y_el_texto() {
        let record = |level, area: &str, text: &str| Record {
            stamp: "2026-12-24 15:38:18.704".into(),
            level,
            area: area.into(),
            text: text.into(),
        };
        let records = [
            record(Level::Info, "captura", "La captura está recibiendo video."),
            record(Level::Warn, "audio", "Se desconectó: Micrófono (USB)."),
            record(Level::Detail, "consumo", "Últimos 10 min con Hades."),
        ];
        assert_eq!(matching(&records, Show::Events, ""), [0, 1]);
        assert_eq!(matching(&records, Show::All, "ultimos hades"), [2]);
        assert_eq!(matching(&records, Show::Events, "MICROFONO"), [1]);
        assert_eq!(matching(&records, Show::All, "15:38 captura"), [0]);
        assert!(matching(&records, Show::Errors, "").is_empty());
        assert!(matching(&records, Show::All, "nada").is_empty());
    }
}
