//! Title bar with the clip menu and the shortcuts, and the screen without a clip.
use super::super::{
    theme::{self, hexa, px},
    widgets::{icon, mark},
};
use super::parts::*;
use super::{Editor, Leave, Menu, Open};
use crate::editor::{
    job::Pick,
    model::{self, Doc},
};
use crate::lang::{Label, same, text};
use gpui::{prelude::*, *};
use std::time::SystemTime;
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{SystemInformation::GetLocalTime, Time::SystemTimeToTzSpecificLocalTime},
};

type Keys = &'static [(Label, Label)];

const SHORTCUTS: [(Label, Keys); 3] = [
    (
        text("REPRODUCIR", "PLAYBACK"),
        &[
            (
                text("Reproducir o pausar", "Play or pause"),
                text("Espacio · K", "Space · K"),
            ),
            (
                text("5 s atrás o adelante", "5 s back or forward"),
                same("J · L"),
            ),
            (text("Un fotograma", "One frame"), same("← →")),
            (
                text("Un segundo", "One second"),
                text("Mayús ← →", "Shift ← →"),
            ),
            (
                text("Inicio o final", "Start or end"),
                text("Inicio · Fin", "Home · End"),
            ),
            (text("Pantalla completa", "Full screen"), same("F")),
            (text("Guardar fotograma", "Save frame"), same("P")),
        ],
    ),
    (
        text("EDITAR", "EDIT"),
        &[
            (
                text("Dividir en el cabezal", "Split at the playhead"),
                same("S"),
            ),
            (
                text("Dividir todas las pistas", "Split all tracks"),
                text("Mayús S", "Shift S"),
            ),
            (
                text("Quitar antes o después", "Remove before or after"),
                same("Q · W"),
            ),
            (text("Duplicar", "Duplicate"), same("Ctrl D")),
            (
                text("Mover el fragmento", "Move the segment"),
                same("Ctrl ← →"),
            ),
            (text("Congelar la imagen", "Freeze the image"), same("H")),
            (
                text("Eliminar lo seleccionado", "Delete the selection"),
                text("Supr", "Del"),
            ),
            (
                text("Deshacer o rehacer", "Undo or redo"),
                same("Ctrl Z · Y"),
            ),
            (
                text("Soltar la selección", "Clear the selection"),
                same("Esc"),
            ),
            (text("Exportar", "Export"), same("Ctrl E")),
        ],
    ),
    (
        text("LÍNEA DE TIEMPO", "TIMELINE"),
        &[
            (
                text("Añadir texto o zoom", "Add text or zoom"),
                same("T · Z"),
            ),
            (text("Marcador", "Marker"), same("M")),
            (
                text("Ir a otro marcador", "Go to another marker"),
                same("[ · ]"),
            ),
            (
                text("Seleccionar o tijeras", "Select or scissors"),
                same("V · C"),
            ),
            (text("Imán", "Snap"), same("N")),
            (text("Acercar o alejar", "Zoom in or out"), same("+ · −")),
            (
                text("Marcar inicio y fin", "Mark start and end"),
                same("I · O"),
            ),
            (text("Ver estos atajos", "Show these shortcuts"), same("?")),
        ],
    ),
];

/// "Hoy · 21:05", "Ayer · 09:12" or "24-11-2026 · 18:40".
fn when(modified: SystemTime) -> Option<String> {
    let since = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let local = local(since.as_secs())?;
    let now = unsafe { GetLocalTime() };
    let day = days(&now) - days(&local);
    let label = match day {
        0 => tr!("Hoy", "Today").into(),
        1 => tr!("Ayer", "Yesterday").into(),
        _ if crate::lang::english() => {
            format!("{}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay)
        }
        _ => format!("{:02}-{:02}-{}", local.wDay, local.wMonth, local.wYear),
    };
    Some(format!("{label} · {:02}:{:02}", local.wHour, local.wMinute))
}

fn local(seconds: u64) -> Option<SYSTEMTIME> {
    let ticks = (seconds + 11_644_473_600) * 10_000_000;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        windows::Win32::System::Time::FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

/// Days counted from a fixed date.
fn days(date: &SYSTEMTIME) -> i64 {
    let (y, m, d) = (
        i64::from(date.wYear) - i64::from(date.wMonth <= 2),
        i64::from(date.wMonth),
        i64::from(date.wDay),
    );
    let year_day = (153 * ((m + 9) % 12) + 2) / 5 + d;
    365 * y + y / 4 - y / 100 + y / 400 + year_day
}

impl Editor {
    pub(super) fn header(&mut self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let has = self.open.is_some();
        let dirty = self.open.as_ref().is_some_and(Open::dirty);
        let name = self
            .open
            .as_ref()
            .map_or(tr!("Elegir un clip", "Choose a clip").to_owned(), |o| {
                o.clip.file_name()
            });
        let meta = self.open.as_ref().map(|o| {
            let recorded = o.clip.recorded;
            format!("{}p · {} FPS", recorded.short(), recorded.fps)
        });
        // Lo que se está escribiendo o arrastrando también se puede deshacer.
        let undo = self
            .open
            .as_ref()
            .is_some_and(|o| o.doc.can_undo() || o.gesture.is_some());
        let redo = self.open.as_ref().is_some_and(|o| o.doc.can_redo());
        let total = self
            .open
            .as_ref()
            .map(|o| model::clock(o.doc.edit.total()))
            .unwrap_or_default();
        let history = has.then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .when_some(meta, |d, meta| {
                    d.child(mono(meta, 11., th.muted).whitespace_nowrap().px(px(12.)))
                })
                .child(div().w(px(1.)).h(px(20.)).mr(px(8.)).bg(veil(&th, 0.08)))
                .child(
                    tool(&th, "ed-undo", 32., 10., "undo", 17., undo)
                        .tooltip(hint(&th, tr!("Deshacer (Ctrl+Z)", "Undo (Ctrl+Z)")))
                        .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::undo))),
                )
                .child(
                    tool(&th, "ed-redo", 32., 10., "redo", 17., redo)
                        .tooltip(hint(&th, tr!("Rehacer (Ctrl+Y)", "Redo (Ctrl+Y)")))
                        .on_click(cx.listener(|this, _, _, cx| this.act(cx, Doc::redo))),
                )
        });
        let clips = div()
            .relative()
            .flex_none()
            .child(
                ghost(&th, "ed-clips", 32., 10.)
                    .px(px(10.))
                    .gap(px(10.))
                    .max_w(px(460.))
                    .text_size(px(13.))
                    .child(icon("film", 15., soft(&th)))
                    .child(div().min_w(px(0.)).truncate().child(name))
                    .child(icon("chev", 14., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.menu == Some(Menu::Clips) {
                            this.menu = None;
                        } else {
                            this.rescan();
                            this.menu = Some(Menu::Clips);
                        }
                        cx.notify();
                    })),
            )
            .when(self.menu == Some(Menu::Clips), |d| {
                d.child(deferred(self.clip_menu(cx)).with_priority(2))
            });
        let keys = has.then(|| {
            tool(&th, "ed-keys", 32., 10., "keyboard", 17., true)
                .tooltip(hint(
                    &th,
                    tr!("Atajos de teclado (?)", "Keyboard shortcuts (?)"),
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = Some(Menu::Keys);
                    cx.notify();
                }))
        });
        let drag = |id: &'static str| {
            div()
                .id(id)
                .window_control_area(WindowControlArea::Drag)
                .h_full()
        };
        let caption = |id: &'static str, name: &'static str, side: f32, area, danger: bool| {
            let (hover, text, close) = (th.nav_on, th.text, th.close_hover);
            div()
                .id(id)
                .window_control_area(area)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h(px(45.))
                .hover(move |s| {
                    if danger {
                        s.bg(close).text_color(gpui::white())
                    } else {
                        s.bg(hover).text_color(text)
                    }
                })
                .child(icon(name, side, th.muted))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(46.))
            .border_b_1()
            .border_color(th.line)
            // La zona de arrastre y los botones son hermanos: gana la primera que coincide.
            .child(
                drag("ed-drag-brand")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(9.))
                    .pl(px(20.))
                    .pr(px(18.))
                    .child(mark(&th, 24.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Cut"))
                    .child(div().text_color(th.muted).child("Editor"))
                    .child(div().ml(px(9.)).w(px(1.)).h(px(20.)).bg(veil(&th, 0.08))),
            )
            .child(clips)
            .children(history)
            .child(
                drag("ed-drag")
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .justify_end()
                    .px(px(14.))
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(7.))
                                .h(px(24.))
                                .px(px(9.))
                                .rounded_full()
                                .bg(th.ghost_bg)
                                .border_1()
                                .border_color(veil(&th, 0.08))
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(th.secondary)
                                .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(th.accent))
                                .child(tr!("Sin exportar", "Not exported")),
                        )
                    }),
            )
            .children(keys)
            .when(has, |d| {
                d.child(
                    cta(&th, "ed-export", 32., 10.)
                        .ml(px(14.))
                        .pl(px(14.))
                        .pr(px(8.))
                        .text_size(px(13.))
                        .child(icon("upload", 16., th.on_accent))
                        .child(tr!("Exportar", "Export"))
                        .child(key(&th, total, true))
                        .tooltip(hint(&th, tr!("Exportar (Ctrl+E)", "Export (Ctrl+E)")))
                        .on_click(cx.listener(|this, _, _, cx| this.open_export(cx))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .ml(px(20.))
                    .child(caption(
                        "ed-min",
                        "minus",
                        15.,
                        WindowControlArea::Min,
                        false,
                    ))
                    .child(caption(
                        "ed-max",
                        "square",
                        14.,
                        WindowControlArea::Max,
                        false,
                    ))
                    .child(caption(
                        "ed-close",
                        "x",
                        15.,
                        WindowControlArea::Close,
                        true,
                    )),
            )
    }

    fn clip_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let th = self.th;
        let current = self.open.as_ref().map(|o| o.clip.path.clone());
        let item = |id: &'static str, name: &'static str, text: &'static str| {
            menu_item(&th, id)
                .text_color(pale(&th))
                .child(icon(name, 16., pale(&th)))
                .child(text)
        };
        let rows: Vec<_> = self
            .recents
            .iter()
            .enumerate()
            .map(|(i, recent)| {
                let clip = recent.clip.clone();
                let on = current.as_ref() == Some(&clip.path);
                let sub = [
                    recent.modified.and_then(when),
                    Some(model::clock(clip.dur)[..5].to_owned()),
                    Some(format!("{}p", clip.recorded.short())),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                menu_item(&th, ("ed-recent", i))
                    .child(icon("film", 18., th.secondary))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(clip.file_name()),
                            )
                            .child(mono(sub, 11., th.muted)),
                    )
                    .when(on, |d| d.child(icon("check", 16., th.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        if !on {
                            this.ask_leave(Leave::Switch(clip.clone()), cx);
                        }
                        cx.notify();
                    }))
            })
            .collect();
        popup(&th, 380.)
            .id("ed-clip-menu")
            .top(px(40.))
            .left_0()
            .p(px(6.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss(Menu::Clips, cx)))
            .child(
                div()
                    .px(px(12.))
                    .pt(px(8.))
                    .pb(px(6.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child(tr!("Clips recientes", "Recent clips")),
            )
            .children(rows)
            .child(
                div()
                    .flex_none()
                    .h(px(1.))
                    .mx(px(8.))
                    .my(px(6.))
                    .bg(th.line),
            )
            .child(
                item(
                    "ed-open",
                    "folder",
                    tr!("Abrir otro clip…", "Open another clip…"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose(Pick::Clip, cx))),
            )
            .when(self.open.is_some(), |d| {
                d.child(
                    item(
                        "ed-add-video",
                        "add_video",
                        tr!("Agregar video…", "Add video…"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.choose(Pick::Video, cx))),
                )
                .child(
                    item(
                        "ed-add-audio",
                        "add_audio",
                        tr!("Agregar audio…", "Add audio…"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.choose(Pick::Audio, cx))),
                )
            })
    }

    pub(super) fn keys_dialog(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let th = self.th;
        let close = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
            this.menu = None;
            cx.notify();
        });
        let groups = SHORTCUTS.map(|(title, keys)| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .child(
                    mono(title.get(), 11., th.muted)
                        .font_weight(FontWeight::MEDIUM)
                        .pb(px(10.)),
                )
                .children(keys.iter().map(|(label, keys)| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .py(px(6.))
                        .text_size(px(13.))
                        .text_color(pale(&th))
                        .child(label.get())
                        .child(key(&th, keys.get(), false))
                }))
        });
        self.scrim("ed-keys-scrim").child(
            self.sheet(960.)
                .id("ed-keys-sheet")
                .p(px(32.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr!("Atajos del editor", "Editor shortcuts")),
                        )
                        .child(self.close_button("ed-keys-x").on_click(close)),
                )
                .child(div().flex().gap(px(32.)).mt(px(26.)).children(groups)),
        )
    }

    /// Close a menu after the click that landed outside, unless it was on its own button.
    pub(super) fn dismiss(&mut self, menu: Menu, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(180))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.menu == Some(menu) {
                    this.menu = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn empty(&self, cx: &mut Context<Self>) -> Div {
        let th = self.th;
        let hash = |n: f64| {
            let v = (n * 127.1).sin() * 43758.5453;
            v - v.floor()
        };
        let tiles = (0..3).map(|row| {
            div().flex().gap(px(3.)).children((0..16).map(move |i| {
                let n = hash(f64::from(row * 16 + i) * 3.7 + 1.);
                let hot = row != 1 && n > 0.88 - f64::from(i) / 15. * 0.2;
                div().w(px(10.)).h(px(10.)).rounded(px(2.)).bg(if hot {
                    th.accent
                } else {
                    veil(&th, 0.04 + n as f32 * 0.12)
                })
            }))
        });
        let title = if self.recents.is_empty() {
            tr!("Todavía no hay clips para editar", "No clips to edit yet")
        } else {
            tr!("Elige un clip para editar", "Choose a clip to edit")
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                panel(&th)
                    .w_full()
                    .max_w(px(620.))
                    .rounded(px(24.))
                    .px(px(44.))
                    .py(px(48.))
                    .gap(px(18.))
                    .items_start()
                    .child(div().flex().flex_col().gap(px(3.)).children(tiles))
                    .child(
                        div()
                            .mt(px(12.))
                            .text_size(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .max_w(px(480.))
                            .gap_x(px(5.))
                            .text_size(px(14.))
                            .line_height(relative(1.6))
                            .text_color(th.secondary)
                            .child(tr!("Guarda uno con", "Save one with"))
                            .child(key(&th, "F9", false))
                            .child(tr!(
                                "mientras juegas, o abre cualquier MP4",
                                "while you play, or open any MP4"
                            ))
                            .child(tr!("de tu carpeta de clips.", "from your clips folder.")),
                    )
                    .child(
                        cta(&th, "ed-empty-open", 46., 14.)
                            .mt(px(6.))
                            .px(px(18.))
                            .text_size(px(14.))
                            .child(icon("folder", 17., th.on_accent))
                            .child(tr!("Abrir clip…", "Open clip…"))
                            .on_click(cx.listener(|this, _, _, cx| this.choose(Pick::Clip, cx))),
                    ),
            )
            .bg(hexa(th.bg, 0.))
            .font_family(theme::sans())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn cuenta_los_dias_entre_meses_y_anios() {
        let day = |y, m, d| {
            days(&SYSTEMTIME {
                wYear: y,
                wMonth: m,
                wDay: d,
                ..Default::default()
            })
        };
        assert_eq!(day(2027, 1, 1) - day(2026, 12, 31), 1);
        assert_eq!(day(2028, 3, 1) - day(2028, 2, 28), 2);
        assert_eq!(day(2026, 3, 1) - day(2026, 2, 28), 1);
    }
}
