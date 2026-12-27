//! Window chrome: custom title bar (drag area + caption buttons) and the left rail.
use super::theme::px;
use super::{
    Studio, Tab, motion,
    overlays::{REPORT_PAGE, REPOSITORY, WEBSITE},
    theme::{self, Theme, hexa},
    welcome::Spot,
    widgets::{self, icon, mark},
};
use crate::{controller::Command as C, updates::Check};
use gpui::{prelude::*, *};

/// Ancho y alto de cada botón de la barra, y la separación entre dos.
const ITEM: (f32, f32) = (70., 68.);
const RAIL_GAP: f32 = 8.;

/// El lugar de una pestaña en la barra, contando los botones que abren otra ventana.
fn rail_place(tab: Tab) -> usize {
    match tab {
        Tab::Capture => 0,
        Tab::Clips => 1,
        Tab::Library => 2,
        Tab::Settings => 4,
    }
}

/// Fondo del botón elegido.
fn rail_on(th: &Theme) -> Hsla {
    theme::hex(if th.light { 0xE1E1DD } else { 0x19191A })
}

impl Studio {
    pub(super) fn titlebar(&self, th: &Theme) -> Div {
        let waiting = self.state.waiting && !self.state.paused;
        let recording = self.state.recording;
        let (status, live) = if let Some(now) = recording {
            let time = crate::library::clock_long(now.seconds);
            (trf!("Grabando · {time}", "Recording · {time}"), true)
        } else if self.state.paused {
            (tr!("Captura en pausa", "Capture paused").to_string(), false)
        } else if waiting && self.state.away {
            (
                tr!("El replay descansa", "Replay is resting").to_string(),
                false,
            )
        } else if waiting {
            (
                tr!("Esperando un juego", "Waiting for a game").to_string(),
                false,
            )
        } else if self.state.active {
            let source = self
                .state
                .game
                .clone()
                .unwrap_or_else(|| self.source_label());
            (
                trf!("Captura activa · {source}", "Capture on · {source}"),
                true,
            )
        } else {
            (
                tr!("Preparando replay…", "Preparing replay…").to_string(),
                false,
            )
        };
        let close_hover = th.close_hover;
        let hover = th.nav_on;
        let muted = th.muted;
        let text = th.text;
        let caption = move |id: &'static str,
                            name: &'static str,
                            size: f32,
                            area: WindowControlArea,
                            danger: bool| {
            div()
                .id(id)
                .window_control_area(area)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h(px(46.))
                .text_color(muted)
                .hover(move |s| {
                    if danger {
                        s.bg(close_hover).text_color(gpui::white())
                    } else {
                        s.bg(hover).text_color(text)
                    }
                })
                .child(icon(name, size, muted))
        };
        // The drag area and the caption buttons are siblings: Windows asks GPUI which
        // area is under the cursor and the first match wins, so a drag area wrapping the
        // buttons would swallow minimise, maximise and close.
        let drag = div()
            .id("titlebar-drag")
            .window_control_area(WindowControlArea::Drag)
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .items_center()
            .gap(px(14.))
            .pl(px(30.))
            .pr(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(mark(th, 26.))
                    .px(px(8.))
                    .py(px(4.))
                    .ml(px(-8.))
                    .rounded(px(10.))
                    .bg(hexa(th.bg, 0.85))
                    .child(
                        div()
                            .font_family(theme::sans())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(19.))
                            .line_height(relative(1.))
                            .child("Cut"),
                    ),
            )
            .child(
                widgets::mono_text(env!("CARGO_PKG_VERSION"), 11., th.muted)
                    .px(px(6.))
                    .rounded(px(8.))
                    .bg(hexa(th.bg, 0.85)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_shrink()
                    .min_w(px(0.))
                    .max_w(px(420.))
                    .items_center()
                    .gap(px(9.))
                    .h(px(28.))
                    .pl(px(11.))
                    .pr(px(12.))
                    .rounded_full()
                    .bg(hexa(th.bg, 0.92))
                    .border_1()
                    .border_color(th.ghost_border)
                    .text_size(px(12.))
                    .text_color(th.secondary)
                    .when(recording.is_some(), |d| {
                        let mut edge = th.record();
                        edge.a = 0.45;
                        d.border_color(edge).text_color(th.record())
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(7.))
                            .h(px(7.))
                            .rounded_full()
                            .when(waiting, |d| d.border(gpui::px(1.5)).border_color(th.muted))
                            .when(!waiting, |d| {
                                d.bg(if recording.is_some() {
                                    th.record()
                                } else if live {
                                    th.accent
                                } else {
                                    th.faint
                                })
                            }),
                    )
                    .child(div().min_w(px(0.)).truncate().child(status)),
            );
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(46.))
            .child(drag)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .bg(hexa(th.bg, 0.85))
                    .child(caption(
                        "win-min",
                        "minus",
                        15.,
                        WindowControlArea::Min,
                        false,
                    ))
                    .child(caption(
                        "win-max",
                        "square",
                        14.,
                        WindowControlArea::Max,
                        false,
                    ))
                    .child(caption(
                        "win-close",
                        "x",
                        15.,
                        WindowControlArea::Close,
                        true,
                    )),
            )
    }

    /// Un botón de la barra: icono y nombre, que se aclaran juntos con el mouse encima.
    fn rail_item(
        &self,
        th: &Theme,
        id: &'static str,
        ic: &'static str,
        label: impl IntoElement,
        color: Hsla,
        over: Hsla,
    ) -> Stateful<Div> {
        let text = th.text;
        div()
            .id(id)
            .group(id)
            .tab_stop(true)
            .relative()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .w(px(ITEM.0))
            .h(px(ITEM.1))
            .rounded(px(16.))
            .cursor_pointer()
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .hover(move |s| s.bg(over).text_color(text))
            .child(icon(ic, 22., color).group_hover(id, move |s| s.text_color(text)))
            .child(label)
    }

    fn nav_item(
        &self,
        th: &Theme,
        nav: (&'static str, Tab, &'static str, &'static str),
        mark: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (id, tab, label, ic) = nav;
        // Se enciende a medida que la marca llega.
        let color = widgets::tint(th.muted, th.text, motion::near(mark, rail_place(tab)));
        self.rail_item(th, id, ic, label, color, th.hover)
            .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
    }

    /// Botón de la barra que abre otra ventana: lleva la flecha y nunca queda marcado.
    fn window_item(
        &self,
        th: &Theme,
        id: &'static str,
        ic: &'static str,
        label: &'static str,
    ) -> Stateful<Div> {
        let text = th.text;
        self.rail_item(th, id, ic, label, th.muted, th.hover).child(
            div().absolute().top(px(10.)).right(px(12.)).child(
                icon("external", 10., th.faint).group_hover(id, move |s| s.text_color(text)),
            ),
        )
    }

    pub(super) fn rail(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let light = th.light;
        let on = rail_place(self.tab) as f32;
        let mark = self.rail_mark.toward(on, &mut self.beat);
        // Un solo fondo por grupo, para que un tiburón que pasa no compita con los nombres.
        let group = || {
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(RAIL_GAP))
                .rounded(px(16.))
                .bg(hexa(th.bg, 0.85))
        };
        let pages = group()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(mark * (ITEM.1 + RAIL_GAP)))
                    .w(px(ITEM.0))
                    .h(px(ITEM.1))
                    .rounded(px(16.))
                    .bg(rail_on(th)),
            )
            .child(self.nav_item(
                th,
                (
                    "nav-capture",
                    Tab::Capture,
                    tr!("Captura", "Capture"),
                    "wave",
                ),
                mark,
                cx,
            ))
            .child(
                self.nav_item(th, ("nav-clips", Tab::Clips, "Clips", "film"), mark, cx)
                    .children(self.spot(Spot::Clips)),
            )
            // La Biblioteca y el Editor se abren en su propia ventana.
            .child(
                self.window_item(th, "nav-library", "library", tr!("Biblioteca", "Library"))
                    .children(self.spot(Spot::Library))
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Library, cx))),
            )
            .child(
                self.window_item(th, "nav-editor", "scissors", "Editor")
                    .children(self.spot(Spot::Editor))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.more = false;
                        if let Err(error) = super::editor::launch(light, &this.state.directory) {
                            this.controller.notice(error.to_string());
                        }
                        cx.notify();
                    })),
            )
            .child(
                self.nav_item(
                    th,
                    (
                        "nav-settings",
                        Tab::Settings,
                        tr!("Ajustes", "Settings"),
                        "sliders",
                    ),
                    mark,
                    cx,
                )
                .children(self.spot(Spot::Settings)),
            );
        let folded = self.update_folded().then_some(());
        let pending = self
            .fades
            .pending
            .step(folded, &mut self.beat)
            .map(|(_, shown)| self.update_item(th, cx).opacity(shown));
        let more = self.more;
        let (color, over) = if more {
            (th.text, rail_on(th))
        } else {
            (th.muted, th.hover)
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(98.))
            .py(px(22.))
            .child(pages)
            // El menú no tapa la barra: tocar el espacio libre también lo cierra.
            .child(
                div()
                    .id("rail-space")
                    .flex_1()
                    .w_full()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.more = false;
                        cx.notify();
                    })),
            )
            .child(
                group().children(pending).child(
                    self.rail_item(th, "nav-more", "dots", tr!("Más", "More"), color, over)
                        .when(more, |d| d.bg(over))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.more = !this.more;
                            cx.notify();
                        })),
                ),
            )
    }

    /// La actualización que se dejó para después: vuelve a abrir su tarjeta.
    fn update_item(&self, th: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = match self.state.progress {
            Some(done) => trf!("{done} %", "{done}%"),
            None if self.state.update_ready => tr!("Instalar", "Install").into(),
            None => tr!("Actualizar", "Update").into(),
        };
        let mut over = th.accent;
        over.a = 0.18;
        self.rail_item(th, "nav-update", "upload", label, th.accent_text, over)
            .bg(th.accent_soft)
            .on_click(cx.listener(|this, _, _, cx| {
                this.update_hidden = None;
                this.more = false;
                cx.notify();
            }))
    }

    /// Lo que no es una pestaña: actualizaciones, enlaces y el fondo animado.
    pub(super) fn more_menu(&mut self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.more.then_some(());
        let (_, shown) = self.fades.more.step(open, &mut self.beat)?;
        let hover = th.nav_on;
        let row = |id: &'static str, ic: AnyElement| {
            div()
                .id(id)
                .tab_stop(true)
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(40.))
                .px(px(12.))
                .rounded(px(11.))
                .text_size(px(13.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(ic)
        };
        let link = |id: &'static str, ic: &'static str, label: &'static str, url: String| {
            row(id, icon(ic, 17., th.secondary).into_any_element())
                .child(div().flex_1().child(label))
                .child(icon("external", 12., th.muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.more = false;
                    cx.open_url(&url);
                    cx.notify();
                }))
        };
        let version = env!("CARGO_PKG_VERSION");
        let line = || div().mx(px(12.)).my(px(6.)).child(widgets::divider(th));
        let (title, note, tone) = self.update_words(th);
        let searching = self.state.check == Check::Searching;
        let update = match &self.state.update {
            Some(_) => icon("upload", 17., th.accent).into_any_element(),
            None => widgets::spinner(th.secondary, 17., searching),
        };
        let menu = div()
            .id("more-menu")
            .occlude()
            .absolute()
            .left(px(94. - 8. * (1. - shown)))
            .bottom(px(22.))
            .w(px(290.))
            .p(px(6.))
            .opacity(shown)
            .rounded(px(18.))
            .bg(th.menu)
            .border_1()
            .border_color(th.ghost_border)
            .shadow_lg()
            .child(
                row("more-update", update)
                    .py(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().text_size(px(12.)).text_color(tone).child(note)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.update.is_some() {
                            // La tarjeta explica qué pasa al instalar.
                            this.update_hidden = None;
                            this.more = false;
                        } else if this.state.check != Check::Searching {
                            this.controller.send(C::CheckUpdates);
                        }
                        cx.notify();
                    })),
            )
            .child(line())
            .child(link(
                "more-website",
                "globe",
                tr!("Página web", "Website"),
                WEBSITE.into(),
            ))
            .child(link(
                "more-repository",
                "github",
                tr!("Repositorio", "Repository"),
                REPOSITORY.into(),
            ))
            // Abre el formulario de la web con la versión instalada.
            .child(link(
                "more-report",
                "flag",
                tr!("Reportar un problema", "Report a problem"),
                format!("{REPORT_PAGE}?v={version}"),
            ))
            .child(line())
            .child(
                row(
                    "more-sharks",
                    icon("mark_body", 17., th.secondary).into_any_element(),
                )
                .child(
                    div()
                        .flex_1()
                        .child(tr!("Tiburones animados", "Animated sharks")),
                )
                .child(widgets::switch(
                    th,
                    "more-sharks-switch",
                    !self.prefs.paused,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.paused = !this.prefs.paused;
                    this.persist();
                    cx.notify();
                })),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                // Todo menos la barra: desde ahí se cambia de pestaña con un solo clic.
                .when(self.more, |d| {
                    d.child(
                        div()
                            .id("more-backdrop")
                            .occlude()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(98.))
                            .right_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.more = false;
                                cx.notify();
                            })),
                    )
                })
                .child(menu)
                .into_any_element(),
        )
    }

    /// En qué están las actualizaciones: título, detalle y color del detalle.
    fn update_words(&self, th: &Theme) -> (String, String, Hsla) {
        let version = env!("CARGO_PKG_VERSION");
        if let Some(update) = &self.state.update {
            let note = match self.state.progress {
                Some(done) => trf!("Descargando… {done} %", "Downloading… {done}%"),
                None if self.state.update_ready => tr!(
                    "Descargada y lista para instalar",
                    "Downloaded and ready to install"
                )
                .into(),
                None => tr!("Ver la actualización", "View the update").into(),
            };
            return (
                trf!("Cut {} disponible", "Cut {} available", update.version),
                note,
                th.accent_text,
            );
        }
        let (title, note, tone) = match self.state.check {
            Check::Searching => (
                tr!("Buscando actualizaciones…", "Checking for updates…"),
                trf!("Tienes Cut {version}", "You have Cut {version}"),
                th.muted,
            ),
            Check::Current => (
                tr!("Buscar actualizaciones", "Check for updates"),
                trf!(
                    "Cut {version} es la última versión",
                    "Cut {version} is the latest version"
                ),
                th.muted,
            ),
            Check::Failed => (
                tr!("Buscar actualizaciones", "Check for updates"),
                tr!(
                    "No se pudo. Revisa tu conexión",
                    "Couldn't check. Check your connection"
                )
                .into(),
                th.warn_text,
            ),
            Check::Idle => (
                tr!("Buscar actualizaciones", "Check for updates"),
                trf!("Tienes Cut {version}", "You have Cut {version}"),
                th.muted,
            ),
        };
        (title.into(), note, tone)
    }

    /// Used by the tray-less path and by the CTA: ask the engine to save.
    pub(super) fn save_clip(&self) {
        self.controller.send(C::Save);
    }
}
