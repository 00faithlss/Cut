//! Espacio en disco: la barra de Ajustes, su resumen en la Biblioteca y los juegos que
//! enciende "Grabar solo con un juego abierto".
use super::{
    Studio, Tab,
    theme::{self, Theme, px},
    widgets::{card, h2, icon, mono_text},
};
use crate::{
    clip_space::{self, LIMITS, Usage},
    controller::Command as C,
    library,
};
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Space {
    usage: Option<Usage>,
    /// Juegos con carpeta de clips: los que Cut ya reconoció.
    games: Vec<String>,
    loading: bool,
    read: Option<Instant>,
}

fn set_limit(s: &mut Studio, i: usize) {
    s.prefs.limit_gb = LIMITS[i];
    s.persist();
}

fn limit_bytes(gb: u32) -> u64 {
    u64::from(gb) * 1_000_000_000
}

fn size(bytes: u64) -> String {
    if bytes == 0 {
        "0 MB".into()
    } else {
        library::size(bytes)
    }
}

impl Studio {
    /// Relee la carpeta en otro hilo mientras la página muestra el espacio.
    pub(super) fn space_poll(&mut self, cx: &mut Context<Self>) {
        let wanted = self.tab == Tab::Settings || (self.tab == Tab::Library && self.prefs.limit);
        if !self.visible
            || !wanted
            || self.space.loading
            || self.space.read.is_some_and(|at| {
                at.elapsed() < Duration::from_secs(if self.library { 30 } else { 4 })
            })
        {
            return;
        }
        self.space.loading = true;
        // Si cambian los archivos mientras se lee, space_stale deja pendiente otra pasada.
        self.space.read = Some(Instant::now());
        let directory = self.state.directory.clone();
        let library = self.library;
        let work = cx.background_spawn(async move {
            if library {
                return (clip_space::usage(&directory), Vec::new());
            }
            let mut games: Vec<String> = std::fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| !crate::clip_folder::DESKTOP.is(name))
                .collect();
            games.sort_by_key(|name| name.to_lowercase());
            (clip_space::usage(&directory), games)
        });
        cx.spawn(async move |this, cx| {
            let (usage, games) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.space.loading = false;
                if this.space.usage.as_ref() != Some(&usage) || this.space.games != games {
                    this.space.usage = Some(usage);
                    this.space.games = games;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Algo cambió en la carpeta: se vuelve a leer enseguida.
    pub(super) fn space_stale(&mut self) {
        self.space.read = None;
    }

    fn space_bar(&self, th: &Theme, usage: &Usage, gap: f32, radius: f32) -> Div {
        let cap = if self.prefs.limit {
            limit_bytes(self.prefs.limit_gb)
        } else {
            usage.total() + usage.free.unwrap_or(0)
        };
        // Pasado el límite, la barra se llena y los tramos conservan su proporción.
        let cap = cap.max(usage.total()).max(1) as f32;
        let mut bar = div().flex().size_full().gap(px(gap)).overflow_hidden();
        for (bytes, color) in [
            (usage.favorites, th.accent),
            (usage.replays, th.chip_on),
            (usage.cuts, th.muted),
        ] {
            if bytes > 0 {
                bar = bar.child(
                    div()
                        .h_full()
                        .flex_shrink()
                        .w(relative(bytes as f32 / cap))
                        .min_w(px(4.))
                        .rounded(px(radius))
                        .bg(color),
                );
            }
        }
        bar
    }

    /// Resumen junto al título de la Biblioteca; un clic lleva a Ajustes.
    pub(super) fn space_summary(
        &self,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let usage = self.space.usage.as_ref().filter(|_| self.prefs.limit)?;
        let free = limit_bytes(self.prefs.limit_gb).saturating_sub(usage.total());
        let color = if free < clip_space::WARN {
            th.accent_text
        } else {
            th.muted
        };
        Some(
            div()
                .id("lib-space")
                .flex()
                .flex_col()
                .gap(px(7.))
                .w(px(210.))
                .cursor_pointer()
                .child(
                    mono_text(
                        trf!(
                            "{} libres de {} GB",
                            "{} free of {} GB",
                            size(free),
                            self.prefs.limit_gb
                        ),
                        11.,
                        color,
                    )
                    .whitespace_nowrap(),
                )
                .child(
                    div()
                        .h(px(6.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(th.ink(0.06))
                        .child(self.space_bar(th, usage, 2., 1.)),
                )
                .on_click(
                    cx.listener(|this, _, _, _| {
                        this.controller.open_main(crate::link::Page::Space)
                    }),
                ),
        )
    }

    pub(super) fn space_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let on = self.prefs.limit;
        let usage = self.space.usage.clone().unwrap_or_default();
        let limit = limit_bytes(self.prefs.limit_gb);
        let total = usage.total();
        let free = if on {
            limit.saturating_sub(total)
        } else {
            usage.free.unwrap_or(0)
        };
        let index = LIMITS
            .iter()
            .position(|gb| *gb == self.prefs.limit_gb)
            .unwrap_or(2);
        let limits = self.segmented(
            th,
            "seg-limit",
            LIMITS.iter().map(|gb| format!("{gb} GB")).collect(),
            index,
            true,
            34.,
            13.,
            false,
            set_limit,
            cx,
        );
        let drive = self
            .state
            .directory
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        let note = usage.free.map(|free| {
            trf!(
                "Carpeta de clips en {drive} · {} libres",
                "Clips folder on {drive} · {} free",
                size(free)
            )
        });
        let warning = on.then(|| space_warning(&usage, limit)).flatten();
        let free_label = if on {
            tr!("Libre hasta el límite", "Free before the limit")
        } else {
            tr!("Libre en el disco", "Free on disk")
        };
        let entry = |label: &'static str, bytes: u64, color: Hsla| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().size(px(10.)).rounded(px(3.)).bg(color))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(th.body())
                        .child(label),
                )
                .child(mono_text(size(bytes), 12., th.secondary))
        };
        let pair = || div().flex().gap(px(28.));
        card(th)
            .flex_none()
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.))
                    .child(h2(tr!("Espacio en disco", "Disk space")))
                    .when_some(note, |d, note| {
                        d.child(div().text_size(px(12.)).text_color(th.muted).child(note))
                    }),
            )
            .child(
                self.setting_row(
                    th,
                    "set-limit",
                    tr!("Limitar el espacio de los clips", "Limit clip storage"),
                    tr!("Al guardar un clip y pasar el límite, los más antiguos van a la papelera. Los favoritos no se tocan.", "When you save a clip and go over the limit, the oldest ones go to the Recycle Bin. Favorites aren't touched."),
                    on,
                    false,
                )
                .mt(px(8.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.limit = !this.prefs.limit;
                    this.persist();
                    cx.notify();
                })),
            )
            .when(on, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(20.))
                        .mt(px(22.))
                        .child(
                            div()
                                .w(px(112.))
                                .flex_none()
                                .text_size(px(13.))
                                .text_color(th.secondary)
                                .child(tr!("Límite", "Limit")),
                        )
                        .child(div().flex_1().min_w(px(0.)).child(limits)),
                )
            })
            .child(self.lit(th, "space-used", div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .mt(px(26.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child(tr!("Espacio usado", "Space used")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .font_family(theme::mono())
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(size(total)),
                            )
                            .child(div().text_size(px(13.)).text_color(th.muted).child(if on {
                                trf!("de {} GB", "of {} GB", self.prefs.limit_gb)
                            } else {
                                tr!("sin límite", "no limit").to_string()
                            })),
                    ),
            ))
            .child(
                div()
                    .h(px(28.))
                    .mt(px(14.))
                    .p(px(4.))
                    .rounded(px(12.))
                    .bg(th.field)
                    .border_1()
                    .border_color(th.field_border)
                    .child(self.space_bar(th, &usage, 3., 8.)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .mt(px(20.))
                    .child(
                        pair()
                            .child(entry(tr!("Favoritos · protegidos", "Favorites · protected"), usage.favorites, th.accent))
                            .child(entry("Replays", usage.replays, th.chip_on)),
                    )
                    .child(
                        pair()
                            .child(entry(tr!("Recortes", "Trims"), usage.cuts, th.muted))
                            .child(entry(free_label, free, th.ink(0.12))),
                    ),
            )
            .when_some(warning, |d, text| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .mt(px(22.))
                        .py(px(14.))
                        .px(px(16.))
                        .rounded(px(14.))
                        .bg(th.accent_soft)
                        .border_1()
                        .border_color(th.accent_edge)
                        .text_size(px(12.))
                        .line_height(relative(1.55))
                        .text_color(th.warn_text)
                        .child(
                            div()
                                .flex_none()
                                .pt(px(1.))
                                .child(icon("alert", 15., th.warn_text)),
                        )
                        .child(div().flex_1().min_w(px(0.)).child(text)),
                )
            })
            .child(
                div()
                    .mt(px(18.))
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(th.muted)
                    .child(tr!("El replay vive en la memoria RAM y no cuenta para el límite. Tampoco cuentan los videos de la carpeta que no son de Cut.", "The replay lives in RAM and doesn't count toward the limit. Neither do videos in the folder that aren't from Cut.")),
            )
    }

    // ---------- juegos ----------

    /// Los juegos que encienden el replay, debajo de su interruptor.
    fn games_panel(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let chip = |id: ElementId, name: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(34.))
                .px(px(12.))
                .rounded(px(11.))
                .bg(th.ghost_bg)
                .border_1()
                .border_color(th.ink(0.08))
                .text_size(px(12.))
                .text_color(th.body())
                .child(icon("game", 15., th.secondary))
                .child(name)
        };
        let added: Vec<(String, String)> = self
            .prefs
            .games
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    crate::clip_folder::added_name(std::path::Path::new(path)),
                )
            })
            .collect();
        let mut chips = div().flex().flex_wrap().gap(px(8.));
        let seen = self
            .space
            .games
            .iter()
            .filter(|name| !added.iter().any(|(_, other)| other == *name))
            .take(12);
        for (i, name) in seen.enumerate() {
            chips = chips.child(chip(("game-seen", i).into(), name.clone()));
        }
        for (i, (path, name)) in added.into_iter().enumerate() {
            let hover = th.ink(0.08);
            chips = chips.child(
                chip(("game-added", i).into(), name).pr(px(7.)).child(
                    div()
                        .id(("game-remove", i))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(20.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(icon("x", 11., th.muted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.prefs.games.retain(|game| *game != path);
                            crate::clip_folder::set_added(&this.prefs.games);
                            this.controller.games(&this.prefs.games);
                            this.persist();
                            cx.notify();
                        })),
                ),
            );
        }
        let hover = th.ghost_hover;
        chips = chips.child(
            div()
                .id("game-add")
                .flex()
                .items_center()
                .h(px(34.))
                .px(px(12.))
                .rounded(px(11.))
                .border_1()
                .border_color(th.ghost_border)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(th.secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(tr!("Añadir juego…", "Add game…"))
                .on_click(cx.listener(|this, _, _, cx| this.add_game(cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(18.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child(tr!("Juegos reconocidos", "Recognized games")),
            )
            .child(chips)
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(th.muted)
                    .child(tr!("También cuentan los juegos de Steam, Epic, Riot, Xbox y otras tiendas, y los programas que ocupan toda la pantalla. Si capturas una ventana, se graba siempre.", "Games from Steam, Epic, Riot, Xbox, and other stores count too, as do full-screen programs. If you capture a window, it's always recorded.")),
            )
    }

    fn add_game(&mut self, cx: &mut Context<Self>) {
        let owner = self.hwnd;
        // El diálogo de Windows necesita su propio hilo.
        let work = cx.background_spawn(async move {
            std::thread::spawn(move || {
                crate::editor::shell::choose_program(owner).map_err(|error| error.to_string())
            })
            .join()
            .unwrap_or_else(|_| {
                Err(tr!("El selector se interrumpió.", "The picker was interrupted.").into())
            })
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Some(path)) => {
                        let path = path.to_string_lossy().into_owned();
                        if !this
                            .prefs
                            .games
                            .iter()
                            .any(|game| game.eq_ignore_ascii_case(&path))
                        {
                            this.prefs.games.push(path);
                            crate::clip_folder::set_added(&this.prefs.games);
                            this.controller.games(&this.prefs.games);
                            this.persist();
                        }
                    }
                    Ok(None) => {}
                    Err(error) => this.controller.send(C::Error(trf!(
                        "No se pudo añadir el juego. {error}",
                        "Couldn't add the game. {error}"
                    ))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// El replay descansa cuando nadie usa el equipo.
    pub(super) fn pause_away_row(&self, th: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        self.setting_row(
            th,
            "set-pause-away",
            tr!("Pausar si no usas el PC", "Pause when you're away"),
            tr!("El replay se apaga tras 10 minutos sin teclado, mouse, sonido ni un juego abierto, y vuelve solo cuando regresas.", "The replay turns off after 10 minutes with no keyboard, mouse, sound, or open game, and comes back on its own when you return."),
            self.prefs.pause_away,
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.prefs.pause_away = !this.prefs.pause_away;
            this.persist();
            this.controller.send(C::PauseAway(this.prefs.pause_away));
            cx.notify();
        }))
    }

    /// Interruptor con su panel de juegos, en Grabación.
    pub(super) fn game_only_rows(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let on = self.prefs.game_only;
        div()
            .flex()
            .flex_col()
            .child(
                self.setting_row(
                    th,
                    "set-game-only",
                    tr!("Grabar solo con un juego abierto", "Record only with a game open"),
                    tr!("El replay se enciende al abrir un juego reconocido y se apaga dos minutos después de cerrarlo.", "The replay turns on when you open a recognized game and turns off two minutes after you close it."),
                    on,
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.game_only = !this.prefs.game_only;
                    this.persist();
                    this.controller.send(C::GameOnly(this.prefs.game_only));
                    cx.notify();
                })),
            )
            .when(on, |d| d.child(self.games_panel(th, cx)))
    }
}

fn space_warning(usage: &Usage, limit: u64) -> Option<String> {
    let total = usage.total();
    let Some(oldest) = &usage.oldest else {
        return (total > limit).then(|| {
            tr!("Tus favoritos ya ocupan más que el límite. Como están protegidos, Cut no puede liberar espacio.", "Your favorites already take up more than the limit. Since they're protected, Cut can't free up space.").to_string()
        });
    };
    if total > limit {
        Some(trf!(
            "Te pasas por {}. Al guardar el próximo clip, los más antiguos irán a la papelera, empezando por {oldest}.",
            "You're over by {}. When you save the next clip, the oldest ones will go to the Recycle Bin, starting with {oldest}.",
            size(total - limit)
        ))
    } else if limit - total < clip_space::WARN {
        Some(trf!(
            "Quedan {} antes del límite. El primero en ir a la papelera será {oldest}, el más antiguo que no es favorito.",
            "{} left before the limit. The first to go to the Recycle Bin will be {oldest}, the oldest one that isn't a favorite.",
            size(limit - total)
        ))
    } else {
        None
    }
}
