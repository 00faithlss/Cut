actions!(cut_ui, [NextFocus, PreviousFocus, Escape]);
mod assets;
mod capture;
mod chrome;
mod clips;
pub(crate) mod editor;
mod finder;
pub(crate) mod fonts;
mod gallery;
mod keys_preview;
mod motion;
mod overlays;
mod photo;
pub(crate) mod preferences;
pub(crate) mod recorder;
mod records;
mod sea;
mod select;
mod settings;
mod space;
mod tape;
mod telemetry;
mod theme;
mod tour;
pub(crate) mod tray;
mod viewer;
mod welcome;
mod widgets;

use crate::{
    audio,
    controller::Command as C,
    hotkey::Binding,
    lang::{Label, text},
    link::Page,
};
use gpui::{prelude::*, *};
use raw_window_handle::HasWindowHandle;
use select::Select;
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};
use theme::{Theme, px};

// Los avisos llegan escritos: pueden venir de antes de cambiar el idioma.
const SAVED: [Label; 2] = [
    text("Clip guardado", "Clip saved"),
    text("Pantallazo guardado", "Screenshot saved"),
];
const NEW_VERSION: Label = text(
    "Hay una actualización disponible.",
    "There's an update available.",
);
const FAILED: Label = text("No se pudo", "Couldn't");

/// Cuánto queda a la vista un aviso antes de retirarse.
const NOTICE_TIME: Duration = Duration::from_secs(10);

/// Desde cuándo se ve el aviso de abajo.
#[derive(Default)]
struct NoticeClock {
    number: u64,
    since: Option<std::time::Instant>,
    gone: bool,
}

impl NoticeClock {
    /// Con `true`, el aviso acaba de cumplir su tiempo. El tiempo no corre con
    /// `running` en falso.
    fn tick(&mut self, number: u64, running: bool, now: std::time::Instant) -> bool {
        if self.number != number {
            *self = Self {
                number,
                ..Self::default()
            };
        }
        if !running {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if self.gone || now.duration_since(since) < NOTICE_TIME {
            return false;
        }
        self.gone = true;
        true
    }
}

/// Durante la reproducción, avanzar con el refresco de la pantalla. Una espera
/// fija de 15 ms limitaba incluso los clips de 90 y 120 FPS a menos de 67 FPS.
/// En pausa o sin refresco (ventana minimizada) aún hay que atender los trabajos.
fn playback_events<T: 'static>(
    cx: &mut Context<T>,
    last: fn(&T) -> std::time::Instant,
    tick: fn(&mut T, &mut Context<T>),
) {
    cx.spawn(async move |this, cx| {
        let poll = Duration::from_millis(33);
        loop {
            cx.background_executor().timer(poll).await;
            if this
                .update(cx, |this, cx| {
                    if last(this).elapsed() >= poll {
                        tick(this, cx);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Capture,
    Clips,
    Library,
    Settings,
}

/// Controles que convierten la posición del ratón en un valor. Los índices de
/// Track pertenecen al catálogo estable de identidades, no a la lista visible.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slider {
    Track(usize),
    Mic,
}

/// Los atajos globales.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Save,
    Short,
    Record,
    Shot,
    Talk,
}

impl Shortcut {
    const ALL: [Self; 5] = [
        Self::Save,
        Self::Short,
        Self::Record,
        Self::Shot,
        Self::Talk,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Save => tr!("Guardar clip", "Save clip"),
            Self::Short => tr!("Guardar clip corto", "Save short clip"),
            Self::Record => tr!("Grabación manual", "Manual recording"),
            Self::Shot => tr!("Sacar pantallazo", "Take screenshot"),
            Self::Talk => tr!("Pulsar para hablar", "Push to talk"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Short => "clock",
            Self::Record => "film",
            Self::Shot => "camera",
            Self::Talk => "mic",
        }
    }
}

/// A captured key that another shortcut already uses.
#[derive(Clone, Copy)]
struct Conflict {
    target: Shortcut,
    owner: Shortcut,
    key: Binding,
}

/// Desplazamiento suavizado: la rueda fija un destino y cada fotograma recorre
/// parte del camino que falta, en vez de saltar de golpe.
#[derive(Default)]
struct SmoothScroll {
    handle: ScrollHandle,
    target: Option<f32>,
    tick: Option<std::time::Instant>,
}

impl SmoothScroll {
    fn wheel(&mut self, delta: f32) {
        let max = f32::from(self.handle.max_offset().height);
        let from = self
            .target
            .unwrap_or_else(|| f32::from(self.handle.offset().y));
        self.target = Some((from + delta).clamp(-max, 0.));
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Un fotograma del movimiento; pide otro mientras no llegue al destino.
    fn animate(&mut self, window: &mut Window) {
        let Some(target) = self.target else {
            self.tick = None;
            return;
        };
        let now = std::time::Instant::now();
        let dt = self
            .tick
            .map_or(1. / 60., |t| (now - t).as_secs_f32().min(0.05));
        let mut offset = self.handle.offset();
        let current = f32::from(offset.y);
        let mut next = current + (target - current) * (1. - (-dt * 16.).exp());
        if (target - next).abs() < 0.5 {
            next = target;
            self.target = None;
            self.tick = None;
        } else {
            self.tick = Some(now);
            window.request_animation_frame();
        }
        offset.y = gpui::px(next);
        self.handle.set_offset(offset);
    }
}

struct Studio {
    hwnd: isize,
    /// Se pidió cerrar la ventana: guardar lo pendiente y salir de este proceso.
    closing: Rc<std::cell::Cell<bool>>,
    /// Este proceso es solo la Biblioteca; las demás pestañas abren la ventana principal.
    library: bool,
    prefs: preferences::Preferences,
    light: bool,
    tab: Tab,
    /// El paso de una pestaña a otra, con la que se va y su desplazamiento.
    turn: motion::Turn<(Tab, ScrollHandle)>,
    /// Lo corrida que está la página en este cuadro.
    shift: Pixels,
    /// El cuadro que se está dibujando, para todo lo que se mueve.
    beat: motion::Beat,
    /// La marca de la pestaña elegida, en la barra lateral.
    rail_mark: motion::Spring,
    /// El menú «Más» de la barra lateral.
    more: bool,
    /// Ventana ancha: las páginas reparten su contenido en más columnas.
    wide: bool,
    /// Alto a la vista para el contenido de una página, en píxeles de diseño.
    tall: f32,
    /// Secciones y buscador de Ajustes.
    finder: finder::Finder,
    /// Los dibujos de la vista previa del teclado.
    boards: keys_preview::Boards,
    /// Presentación de lo nuevo, en la función que muestra.
    tour: Option<tour::Tour>,
    /// Tutorial del primer inicio y dónde está cada parte que señala.
    welcome: Option<welcome::Welcome>,
    spots: welcome::Spots,
    news: bool,
    news_closing: bool,
    news_gen: usize,
    news_from: String,
    /// Códec que se intentó elegir y este equipo no admite.
    codec_tip: Option<crate::codec::Codec>,
    /// Versión cuyo aviso de actualización se cerró en esta sesión.
    update_hidden: Option<String>,
    focus: FocusHandle,
    /// The shortcut whose key is being captured.
    editing: Option<Shortcut>,
    conflict: Option<Conflict>,
    flash: SharedString,
    last_talk: Option<Binding>,
    menu: bool,
    refreshing: Option<std::time::Instant>,
    test_talk: bool,
    visible: bool,
    frame: u32,
    /// Algún medidor de audio estaba en movimiento en el último tick.
    meters_live: bool,
    /// Estado de pulsar para hablar en el último tick.
    was_talking: bool,
    /// El proceso de fondo que captura; la ventana solo le envía órdenes.
    controller: crate::link::Remote,
    state: crate::controller::State,
    sea: Entity<sea::SeaView>,
    tape: Entity<tape::TapeView>,
    seg: HashMap<&'static str, motion::Spring>,
    /// Última opción disponible de un selector; las siguientes quedan apagadas.
    seg_last: HashMap<&'static str, usize>,
    /// Espacio de los clips y juegos que ya tienen carpeta.
    space: space::Space,
    /// Lo que muestran Telemetría y Registros.
    usage: telemetry::Usage,
    records: records::Records,
    sliders: HashMap<Slider, Rc<RefCell<Bounds<Pixels>>>>,
    track_ids: Vec<String>,
    drag: Option<(Slider, u16)>,
    drag_done: bool,
    scroll: ScrollHandle,
    /// Where a smooth scroll is heading, while it is still moving.
    scroll_target: Option<f32>,
    scroll_tick: Option<std::time::Instant>,
    /// La lista de Novedades, con el mismo desplazamiento suave que la página.
    news_scroll: SmoothScroll,
    /// The dropdown that is open, and where each closed one is drawn.
    select: Option<Select>,
    select_bounds: HashMap<Select, Rc<RefCell<Bounds<Pixels>>>>,
    /// Choices sent to the engine but not confirmed yet.
    pending_profile: Option<(crate::replay::Profile, std::time::Instant)>,
    pending_settings: Option<(audio::Settings, std::time::Instant)>,
    /// Where the replay card leaves room for the tape, which `Shell` draws on top so its
    /// 24 FPS animation never forces the whole page to be rebuilt.
    tape_slot: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Biblioteca: clips, miniaturas, selección y reproductor.
    gallery: gallery::Gallery,
    fades: Fades,
    notice_clock: NoticeClock,
}

/// Lo que se abre sobre la página y sigue dibujado mientras se cierra.
#[derive(Default)]
struct Fades {
    more: motion::Shown<()>,
    source: motion::Shown<()>,
    select: motion::Shown<Select>,
    toast: motion::Shown<String>,
    update: motion::Shown<crate::updates::Update>,
    /// El botón de la barra que recuerda una actualización ya cerrada.
    pending: motion::Shown<()>,
    conflict: motion::Shown<Conflict>,
    tour: motion::Shown<tour::Tour>,
    /// La cinta del replay, que va en su propia capa.
    tape: motion::Shown<()>,
}

fn window_title(library: bool) -> &'static str {
    if library {
        tr!("Cut Biblioteca", "Cut Library")
    } else {
        "Cut"
    }
}

impl Studio {
    fn theme(&self) -> Theme {
        if self.light {
            Theme::light()
        } else {
            Theme::dark()
        }
    }

    /// Lleva el tema actual a todas las vistas a la vez: el fondo animado, la cinta,
    /// el buscador de la Biblioteca y el reproductor. Así cambian en el mismo cuadro
    /// que la página y no por partes.
    fn sync_theme(&mut self, cx: &mut Context<Self>) {
        let light = self.light;
        self.sea.update(cx, |s, cx| {
            if s.light != light {
                s.light = light;
                cx.notify();
            }
        });
        self.tape.update(cx, |t, cx| {
            if t.light != light {
                t.light = light;
                cx.notify();
            }
        });
        for field in [
            &self.gallery.search,
            &self.finder.field,
            &self.records.field,
        ] {
            field.update(cx, |field, cx| {
                if field.light != light {
                    field.light = light;
                    cx.notify();
                }
            });
        }
        if let Some(viewer) = self.gallery.viewer.clone() {
            viewer.update(cx, |v, cx| v.set_light(light, cx));
        }
        if let Some(photo) = self.gallery.photo.clone() {
            photo.update(cx, |v, cx| v.set_light(light, cx));
        }
        cx.notify();
    }

    /// Pone en marcha el idioma elegido. Los textos se escriben al dibujar; solo hay que
    /// rehacer lo que quedó guardado con el otro.
    fn sync_language(&mut self) {
        crate::lang::apply(self.prefs.language);
        self.boards = Default::default();
        tray::rename(self.hwnd, window_title(self.library));
    }

    /// Guarda las preferencias. La ventana principal y la Biblioteca son procesos
    /// distintos con su propia copia: cada una escribe solo lo suyo sobre lo que hay en el
    /// disco, para no deshacer lo que cambió la otra.
    fn persist(&self) {
        if let Err(e) = self.prefs.save(self.library) {
            self.controller.send(C::Error(trf!(
                "No se pudo guardar la apariencia: {e}",
                "Couldn't save the appearance: {e}"
            )));
        }
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        // La Biblioteca vive en su propio proceso: cada ventana abre la otra.
        if !self.library && tab == Tab::Library {
            self.cancel_edit("");
            self.stop_talk_preview();
            self.controller.open_library();
            cx.notify();
            return;
        }
        if self.library {
            if tab == Tab::Capture {
                self.controller.open_main(Page::Capture);
            }
            return;
        }
        if self.tab != tab {
            if self.tab == Tab::Settings {
                self.controller.send(C::MicPreview(false));
            }
            self.cancel_edit("");
            self.stop_talk_preview();
            self.finder.leave = true;
            self.finder.found = None;
            // La que se va conserva su lugar; la nueva empieza arriba.
            let old = ScrollHandle::new();
            old.set_offset(self.scroll.offset());
            self.turn
                .go((self.tab, old), tab as usize > self.tab as usize);
            self.tab = tab;
            self.menu = false;
            self.select = None;
            self.scroll_target = None;
            self.scroll.set_offset(Point::default());
        }
        self.more = false;
        cx.notify();
    }

    /// Head the page smoothly toward a scroll offset (0 is the top, negative is down).
    fn scroll_to(&mut self, offset: f32, cx: &mut Context<Self>) {
        let max = f32::from(self.scroll.max_offset().height);
        self.scroll_target = Some(offset.clamp(-max, 0.));
        cx.notify();
    }

    /// One frame of the smooth scroll: cover part of the remaining distance.
    fn animate_scroll(&mut self, window: &mut Window) {
        let Some(target) = self.scroll_target else {
            self.scroll_tick = None;
            return;
        };
        let now = std::time::Instant::now();
        let dt = self
            .scroll_tick
            .map_or(1. / 60., |t| (now - t).as_secs_f32().min(0.05));
        let mut offset = self.scroll.offset();
        let current = f32::from(offset.y);
        let mut next = current + (target - current) * (1. - (-dt * 16.).exp());
        if (target - next).abs() < 0.5 {
            next = target;
            self.scroll_target = None;
            self.scroll_tick = None;
        } else {
            self.scroll_tick = Some(now);
            window.request_animation_frame();
        }
        offset.y = gpui::px(next);
        self.scroll.set_offset(offset);
    }

    fn open_news(&mut self, cx: &mut Context<Self>) {
        self.news_scroll.reset();
        self.news = true;
        self.news_closing = false;
        self.news_gen += 1;
        cx.notify();
    }

    fn close_news(&mut self, cx: &mut Context<Self>) {
        if !self.news || self.news_closing {
            return;
        }
        self.news_closing = true;
        self.news_gen += 1;
        let closing_generation = self.news_gen;
        self.prefs.seen_version = env!("CARGO_PKG_VERSION").into();
        self.persist();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.news_gen != closing_generation {
                    return;
                }
                s.news = false;
                s.news_closing = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---------- shortcuts ----------

    fn begin_edit(&mut self, shortcut: Shortcut) {
        self.stop_talk_preview();
        self.controller.send(C::MicPreview(false));
        // El proceso de fondo escucha el teclado y envía la tecla elegida.
        self.controller.take_captured();
        self.editing = Some(shortcut);
        self.flash = "".into();
        self.controller.send(C::Editing(true));
    }

    fn cancel_edit(&mut self, message: &str) {
        if self.editing.take().is_some() {
            self.controller.send(C::Editing(false));
            self.controller.take_captured();
        }
        self.flash = message.to_string().into();
    }

    fn stop_talk_preview(&mut self) {
        if std::mem::take(&mut self.test_talk) {
            self.controller.talk_preview(false);
        }
    }

    /// The key a shortcut uses now; `None` when it is turned off.
    fn key_of(&self, shortcut: Shortcut) -> Option<Binding> {
        match shortcut {
            Shortcut::Save => Some(self.state.hotkey),
            Shortcut::Short => self.prefs.short_key,
            Shortcut::Record => self.prefs.record_key,
            Shortcut::Shot => self.prefs.shot_key,
            Shortcut::Talk => self.state.settings.push_to_talk,
        }
    }

    /// Which of the other shortcuts already uses a key.
    fn key_owner(&self, target: Shortcut, key: Binding) -> Option<Shortcut> {
        Shortcut::ALL
            .into_iter()
            .find(|other| *other != target && self.key_of(*other) == Some(key))
    }

    /// Guarda la tecla de un atajo que se puede desactivar y recuerda la última.
    fn set_extra(&mut self, shortcut: Shortcut, key: Option<Binding>) {
        let (current, last) = match shortcut {
            Shortcut::Short => (&mut self.prefs.short_key, &mut self.prefs.short_last),
            Shortcut::Record => (&mut self.prefs.record_key, &mut self.prefs.record_last),
            Shortcut::Shot => (&mut self.prefs.shot_key, &mut self.prefs.shot_last),
            _ => return,
        };
        if let Some(used) = key.or(*current) {
            *last = Some(used);
        }
        *current = key;
        self.persist();
    }

    fn send_extra(&self) {
        self.controller.send(C::ExtraKeys {
            short: self.prefs.short_key,
            record: self.prefs.record_key,
            shot: self.prefs.shot_key,
        });
    }

    /// A key was captured for a shortcut.
    fn captured(&mut self, target: Shortcut, binding: Binding) {
        if let Some(owner) = self.key_owner(target, binding) {
            self.conflict = Some(Conflict {
                target,
                owner,
                key: binding,
            });
            return;
        }
        if !binding.valid() {
            self.flash = tr!(
                "Elige una tecla, un botón del mouse o una combinación válida.",
                "Choose a valid key, mouse button, or combination."
            )
            .into();
            return;
        }
        self.flash = "".into();
        match target {
            Shortcut::Save => self.controller.send(C::Hotkey(binding)),
            Shortcut::Short | Shortcut::Record | Shortcut::Shot => {
                self.set_extra(target, Some(binding));
                self.send_extra();
            }
            Shortcut::Talk => {
                let mut s = self.state.settings.clone();
                s.push_to_talk = Some(binding);
                self.send_audio(s);
                self.last_talk = Some(binding);
            }
        }
    }

    /// The key the owner gets with "Intercambiar": the one the target had.
    fn swap_plan(&self, c: Conflict) -> Option<Binding> {
        self.key_of(c.target)
            .filter(|old| old.valid() && *old != c.key)
    }

    fn swap_keys(&mut self) {
        let Some(c) = self.conflict.take() else {
            return;
        };
        let Some(old) = self.swap_plan(c) else {
            return;
        };
        let key = |shortcut: Shortcut| {
            if shortcut == c.target {
                Some(c.key)
            } else if shortcut == c.owner {
                Some(old)
            } else {
                self.key_of(shortcut)
            }
        };
        let keys = crate::hotkey::Keys {
            save: key(Shortcut::Save).unwrap_or(self.state.hotkey),
            short: key(Shortcut::Short),
            record: key(Shortcut::Record),
            shot: key(Shortcut::Shot),
        };
        let talk = key(Shortcut::Talk);
        for (shortcut, next) in [
            (Shortcut::Short, keys.short),
            (Shortcut::Record, keys.record),
            (Shortcut::Shot, keys.shot),
        ] {
            if next != self.key_of(shortcut) {
                self.set_extra(shortcut, next);
            }
        }
        if talk.is_some() {
            self.last_talk = talk;
        }
        self.controller.send(C::Shortcuts {
            keys: Box::new(keys),
            talk,
        });
        self.flash = "".into();
    }

    /// Interruptor del clip corto, de la grabación manual o del pantallazo.
    fn toggle_extra(&mut self, shortcut: Shortcut) {
        if self.key_of(shortcut).is_some() {
            self.set_extra(shortcut, None);
            self.send_extra();
            self.flash = trf!(
                "Atajo de {} desactivado.",
                "Turned off the {} shortcut.",
                shortcut.name().to_lowercase()
            )
            .into();
            return;
        }
        let key = match shortcut {
            Shortcut::Record => self.prefs.record_last.unwrap_or(Binding::RECORD_DEFAULT),
            Shortcut::Shot => self.prefs.shot_last.unwrap_or(Binding::SHOT_DEFAULT),
            _ => self.prefs.short_last.unwrap_or(Binding::SHORT_DEFAULT),
        };
        if key.valid() && self.key_owner(shortcut, key).is_none() {
            self.captured(shortcut, key);
        } else {
            self.begin_edit(shortcut);
        }
    }

    fn toggle_talk(&mut self) {
        let mut s = self.state.settings.clone();
        if let Some(current) = s.push_to_talk {
            self.last_talk = Some(current);
            s.push_to_talk = None;
            self.send_audio(s);
            self.flash = tr!(
                "Pulsar para hablar desactivado.",
                "Push to talk turned off."
            )
            .into();
        } else if let Some(key) = self
            .last_talk
            .filter(|k| self.key_owner(Shortcut::Talk, *k).is_none() && k.valid_talk())
        {
            s.push_to_talk = Some(key);
            self.send_audio(s);
        } else {
            self.begin_edit(Shortcut::Talk);
        }
    }

    // ---------- audio helpers ----------

    /// Tracks shown in the mixer; the microphone is always present.
    fn sources(&self) -> Vec<audio::Source> {
        let mut sources = self.state.tracks.clone();
        if !sources.iter().any(|s| s.id == "mic") {
            sources.push(audio::Source {
                id: "mic".into(),
                label: tr!("Micrófono", "Microphone").into(),
            });
        }
        sources
    }

    fn gain(&self, id: &str) -> audio::Gain {
        self.state.settings.gain(id)
    }

    fn set_gain(&mut self, id: &str, f: impl FnOnce(&mut audio::Gain)) {
        let initial = self.gain(id);
        let mut settings = self.state.settings.clone();
        let g = settings.tracks.entry(id.to_string()).or_insert(initial);
        f(g);
        self.send_audio(settings);
    }

    fn set_audio(&mut self, f: impl FnOnce(&mut audio::Settings)) {
        let mut settings = self.state.settings.clone();
        f(&mut settings);
        self.send_audio(settings);
    }

    fn set_profile(&mut self, f: impl FnOnce(&mut crate::replay::Profile)) {
        let mut p = self.state.profile.clone();
        f(&mut p);
        // Show the choice at once; the engine confirms it a moment later.
        self.state.profile = p.clone();
        self.pending_profile = Some((p.clone(), std::time::Instant::now()));
        self.controller.send(C::Profile(p));
    }

    /// Send audio settings, showing them right away (see `set_profile`).
    fn send_audio(&mut self, settings: audio::Settings) {
        self.state.settings = settings.clone();
        self.pending_settings = Some((settings.clone(), std::time::Instant::now()));
        self.controller.send(C::Audio(settings));
    }

    /// Take the engine's state, keeping a choice the engine has not applied yet so the
    /// control does not jump back for a moment.
    fn sync_state(&mut self) -> bool {
        fn keep<T: Clone + PartialEq>(
            pending: &mut Option<(T, std::time::Instant)>,
            fresh: &mut T,
        ) {
            if let Some((value, at)) = pending {
                if *fresh == *value || at.elapsed() > Duration::from_millis(1500) {
                    *pending = None;
                } else {
                    *fresh = value.clone();
                }
            }
        }
        // Copiar todo el estado (ventanas, dispositivos, medidores) cada tick sobra si
        // el motor no cambió nada y no hay una elección esperando confirmación.
        if self.pending_profile.is_none()
            && self.pending_settings.is_none()
            && self.controller.revision() == self.state.revision
        {
            return false;
        }
        let mut fresh = self.controller.snapshot();
        keep(&mut self.pending_profile, &mut fresh.profile);
        keep(&mut self.pending_settings, &mut fresh.settings);
        let old = &self.state;
        if self.library {
            // La cinta vacía actualiza su propio dibujo. Cambiar el contador
            // del replay no requiere reconstruir la cuadrícula de clips.
            let changed = old.directory != fresh.directory
                || old.photos != fresh.photos
                || old.active != fresh.active
                || old.paused != fresh.paused
                || old.waiting != fresh.waiting
                || old.away != fresh.away
                || old.game != fresh.game
                || old.recording.map(|r| r.seconds) != fresh.recording.map(|r| r.seconds)
                || old.profile.monitor != fresh.profile.monitor
                || old.profile.id != fresh.profile.id
                || old.monitors != fresh.monitors
                || old.windows != fresh.windows
                || old.hotkey != fresh.hotkey
                || old.notice != fresh.notice
                || old.noticed != fresh.noticed
                || old.update != fresh.update
                || old.progress != fresh.progress
                || old.update_ready != fresh.update_ready;
            self.state = fresh;
            return changed;
        }
        // Everything drawn outside the live meters.
        let changed = old.profile != fresh.profile
            || old.settings != fresh.settings
            || old.monitors != fresh.monitors
            || old.windows != fresh.windows
            || old.devices != fresh.devices
            || old.tracks != fresh.tracks
            || old.notice != fresh.notice
            || old.noticed != fresh.noticed
            || old.active != fresh.active
            || old.paused != fresh.paused
            || old.waiting != fresh.waiting
            || old.away != fresh.away
            || old.forced != fresh.forced
            || old.recording != fresh.recording
            || old.recorded != fresh.recorded
            || old.game != fresh.game
            || old.hotkey != fresh.hotkey
            || old.startup != fresh.startup
            || old.update != fresh.update
            || old.check != fresh.check
            || old.progress != fresh.progress
            || old.mic_preview != fresh.mic_preview
            || old.mic_preview_ready != fresh.mic_preview_ready
            || (old.mic_preview_level * 40.).round() != (fresh.mic_preview_level * 40.).round()
            || old.directory != fresh.directory
            || old.photos != fresh.photos;
        let changed = changed
            || old.seconds != fresh.seconds
            || (self.tab == Tab::Clips && old.fresh_fps != fresh.fresh_fps)
            || old.display_hz != fresh.display_hz
            || old.update_ready != fresh.update_ready
            || old.notices != fresh.notices
            || old.software_encoding != fresh.software_encoding;
        self.state = fresh;
        changed
    }

    /// Whether the replay tape layer should be drawn over the page.
    fn tape_visible(&self) -> bool {
        // La biblioteca vacía muestra la misma cinta en su tarjeta.
        let library_empty = self.tab == Tab::Library
            && self.gallery.loaded_empty()
            && self.gallery.confirm.is_none();
        (self.tab == Tab::Capture || library_empty)
            && !self.news
            && self.tour.is_none()
            && self
                .welcome
                .as_ref()
                .is_none_or(welcome::Welcome::shows_tape)
            && self.conflict.is_none()
    }

    /// Cuánto se ve la cinta en este cuadro, según su página y lo que haya encima.
    fn tape_alpha(&self) -> f32 {
        let (page, _) = self.turn.place();
        let tab = self.turn.leaving().map_or(self.tab, |(tab, _)| *tab);
        let here = matches!(tab, Tab::Capture | Tab::Library);
        if here {
            page * self.fades.tape.alpha()
        } else {
            0.
        }
    }

    /// Whether the microphone is currently open to the clip.
    fn talking(&self) -> bool {
        let mic = self.gain("mic");
        self.state.active
            && mic.include
            && mic.volume > 0
            && (self.test_talk || (self.state.settings.push_to_talk.is_some() && self.state.talk))
    }

    // ---------- sliders ----------

    fn slider_bounds(&mut self, key: Slider) -> Rc<RefCell<Bounds<Pixels>>> {
        self.sliders.entry(key).or_default().clone()
    }

    fn track_slider(&mut self, id: &str) -> Slider {
        let index = self
            .track_ids
            .iter()
            .position(|known| known == id)
            .unwrap_or_else(|| {
                self.track_ids.push(id.to_string());
                self.track_ids.len() - 1
            });
        Slider::Track(index)
    }

    fn slider_value(&self, key: Slider) -> u16 {
        if let Some((k, v)) = self.drag
            && k == key
        {
            return v;
        }
        match key {
            Slider::Track(i) => self.track_ids.get(i).map_or(100, |id| self.gain(id).volume),
            Slider::Mic => self.gain("mic").volume,
        }
    }

    fn drag_to(&mut self, key: Slider, position: Point<Pixels>) {
        let Some(bounds) = self.sliders.get(&key).map(|b| *b.borrow()) else {
            return;
        };
        let width: f32 = bounds.size.width.into();
        if width <= 0. {
            return;
        }
        let x: f32 = (position.x - bounds.origin.x).into();
        let frac = (x / width).clamp(0., 1.);
        let value = match key {
            Slider::Track(_) => (frac * 100.).round() as u16,
            Slider::Mic => ((frac * 200. / 5.).round() * 5.) as u16,
        };
        if self.drag.map(|d| d.1) == Some(value) && self.drag.map(|d| d.0) == Some(key) {
            return;
        }
        self.drag = Some((key, value));
        match key {
            Slider::Track(i) => {
                if let Some(id) = self.track_ids.get(i).cloned() {
                    self.set_gain(&id, |g| g.volume = value);
                }
            }
            Slider::Mic => self.set_gain("mic", |g| g.volume = value),
        }
    }

    /// Horizontal slider with a 4px track and a 16px thumb.
    fn slider(
        &mut self,
        th: &Theme,
        key: Slider,
        max: f32,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let value = self.slider_value(key) as f32;
        let frac = (value / max).clamp(0., 1.);
        let cell = self.slider_bounds(key);
        let id = match key {
            Slider::Track(i) => ElementId::from(("track-slider", i)),
            Slider::Mic => ElementId::from("mic-slider"),
        };
        div()
            .id(id)
            .tab_stop(true)
            .relative()
            .flex_none()
            .w(px(150.))
            .h(px(22.))
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, _| *cell.borrow_mut() = bounds,
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(9.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(th.switch_off),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(9.))
                    .h(px(4.))
                    .w(relative(frac))
                    .rounded(px(2.))
                    .bg(if enabled { th.chip_on } else { th.faint }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .top(px(3.))
                    .h(px(16.))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(relative(frac))
                            .ml(px(-8.))
                            .w(px(16.))
                            .h(px(16.))
                            .rounded_full()
                            .bg(th.text),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.drag_done = false;
                    this.drag_to(key, ev.position);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let delta: i32 = match ev.keystroke.key.as_str() {
                    "left" | "down" => -5,
                    "right" | "up" => 5,
                    "home" => -200,
                    "end" => 200,
                    _ => return,
                };
                let limit = if key == Slider::Mic { 200 } else { 100 };
                let value = (i32::from(this.slider_value(key)) + delta).clamp(0, limit) as u16;
                match key {
                    Slider::Mic => this.set_gain("mic", |g| g.volume = value),
                    Slider::Track(i) => {
                        if let Some(id) = this.track_ids.get(i).cloned() {
                            this.set_gain(&id, |g| g.volume = value);
                        }
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// Segmented control with a sliding indicator.
    #[allow(clippy::too_many_arguments)]
    fn segmented(
        &mut self,
        th: &Theme,
        id: &'static str,
        labels: Vec<String>,
        selected: usize,
        mono: bool,
        height: f32,
        radius: f32,
        accent: bool,
        apply: fn(&mut Studio, usize),
        cx: &mut Context<Self>,
    ) -> Div {
        let n = labels.len().max(1) as f32;
        let mark = self
            .seg
            .entry(id)
            .or_insert_with(|| motion::Spring::new(selected as f32));
        let at = mark.toward(selected as f32, &mut self.beat);
        let last = self.seg_last.get(id).copied().unwrap_or(usize::MAX);
        let indicator = div()
            .absolute()
            .top_0()
            .h_full()
            .w(relative(1. / n))
            .left(relative(at / n))
            .rounded(px(radius - 3.))
            .bg(if accent { th.accent } else { th.chip_on });
        let mut row = div().relative().flex().w_full();
        for (i, label) in labels.into_iter().enumerate() {
            let on = i == selected;
            let off = i > last;
            let color = if off && !on {
                th.faint
            } else {
                // El texto cambia de color a medida que la marca pasa por debajo.
                widgets::tint(
                    th.secondary,
                    if accent {
                        th.on_accent
                    } else {
                        th.chip_on_text
                    },
                    motion::near(at, i),
                )
            };
            let hover = th.text;
            row = row.child(
                div()
                    .id((id, i))
                    .tab_stop(true)
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(height))
                    .rounded(px(radius - 3.))
                    .when(!off, |d| d.cursor_pointer())
                    .text_size(px(12.))
                    .font_family(if mono { theme::mono() } else { theme::sans() })
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(color)
                    .when(!on && !off, move |d| d.hover(move |s| s.text_color(hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if off {
                            return;
                        }
                        apply(this, i);
                        this.sync_theme(cx);
                    })),
            );
        }
        div()
            .relative()
            .w_full()
            .p(px(4.))
            .rounded(px(radius + 2.))
            .bg(th.field)
            .border_1()
            .border_color(th.field_border)
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .bottom(px(4.))
                    .left(px(4.))
                    .right(px(4.))
                    .child(indicator),
            )
            .child(row)
    }

    /// Retira el aviso cuando ya se vio un rato. Uno que llegó con Cut minimizado
    /// espera, y también lo que sigue pasando: un trabajo en curso, que termina en
    /// «…», o una captura que no logra grabar.
    fn retire_notice(&mut self, visible: bool) {
        let s = &self.state;
        let stuck = !s.active && !s.paused && !s.waiting;
        let running = visible && !stuck && !s.notice.is_empty() && !s.notice.ends_with('…');
        if self
            .notice_clock
            .tick(s.noticed, running, std::time::Instant::now())
        {
            self.controller.send(C::NoticeSeen(s.noticed));
        }
    }

    /// Quiet status note (errors and hints from the engine). Success is never shown.
    /// It floats at the bottom of the page so appearing never pushes the layout around.
    fn notice_toast(&mut self, th: &Theme) -> Option<AnyElement> {
        let text = &self.state.notice;
        let quiet = text.is_empty()
            || SAVED.iter().any(|saved| saved.starts(text))
            // La tarjeta de arriba a la derecha ya lo anuncia.
            || NEW_VERSION.is(text);
        let wanted = (!quiet).then(|| text.clone());
        let (text, shown) = self.fades.toast.step(wanted, &mut self.beat)?;
        let bad = FAILED.starts(&text)
            || [
                "nválid",
                "nvalid",
                "Elige un atajo",
                "shortcut that's different",
            ]
            .iter()
            .any(|part| text.contains(part));
        Some(
            div()
                .id("notice-toast")
                .absolute()
                .left(px(112.))
                .bottom(px(18. - 10. * (1. - shown)))
                .opacity(shown)
                .max_w(px(560.))
                .px(px(14.))
                .py(px(9.))
                .rounded(px(12.))
                .bg(th.menu)
                .border_1()
                .border_color(th.ghost_border)
                .shadow_lg()
                .text_size(px(12.))
                .line_height(relative(1.5))
                .text_color(if bad { th.warn_text } else { th.secondary })
                .child(text)
                .into_any_element(),
        )
    }

    /// Aviso de versión nueva, arriba a la derecha y en el color de acento: el aviso
    /// discreto de abajo pasaba desapercibido.
    fn update_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let wanted = self.state.update.clone().filter(|_| !self.update_folded());
        let (update, shown) = self.fades.update.step(wanted, &mut self.beat)?;
        let progress = self.state.progress;
        let ready = self.state.update_ready;
        let detail = match progress {
            Some(p) => trf!("Descargando… {p} %", "Downloading… {p}%"),
            None if ready => {
                tr!("Ya está descargada. Se instalará cuando dejes de usar el equipo unos minutos.", "Already downloaded. It will install when you've been away from your PC for a few minutes.")
                    .to_string()
            }
            None => tr!("Incluye arreglos y mejoras. Cut se cierra un momento y vuelve a abrirse.", "Includes fixes and improvements. Cut closes for a moment and reopens.")
                .to_string(),
        };
        let action = if ready {
            tr!("Instalar ahora", "Install now")
        } else {
            tr!("Actualizar", "Update")
        };
        let accent = th.accent;
        Some(
            div()
                .id("update-card")
                .absolute()
                .top(px(58. - 10. * (1. - shown)))
                .opacity(shown)
                .right(px(24.))
                .w(px(316.))
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .rounded(px(16.))
                .bg(th.menu)
                .border_1()
                .border_color(accent)
                .shadow_lg()
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .w(px(34.))
                                .h(px(34.))
                                .rounded(px(10.))
                                .bg(accent)
                                .child(widgets::icon("upload", 18., th.on_accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(trf!(
                                            "Cut {} disponible",
                                            "Cut {} available",
                                            update.version
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(relative(1.45))
                                        .text_color(th.secondary)
                                        .child(detail),
                                ),
                        )
                        .child(
                            div()
                                .id("update-hide")
                                .flex_none()
                                .p(px(4.))
                                .rounded(px(8.))
                                .cursor_pointer()
                                .hover({
                                    let hover = th.ghost_hover;
                                    move |s| s.bg(hover)
                                })
                                .child(widgets::icon("x", 13., th.muted))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_hidden =
                                        this.state.update.as_ref().map(|u| u.version.clone());
                                    cx.notify();
                                })),
                        ),
                )
                .when(progress.is_none(), |d| {
                    d.child(
                        widgets::cta(th, "update-install")
                            .h(px(36.))
                            .rounded(px(11.))
                            .text_size(px(13.))
                            .child(action)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.controller.send(C::InstallUpdate);
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    /// Hay una versión nueva y su tarjeta ya se cerró: queda un botón en la barra.
    fn update_folded(&self) -> bool {
        let update = self.state.update.as_ref();
        update.is_some_and(|u| self.update_hidden.as_deref() == Some(u.version.as_str()))
    }

    fn source_label(&self) -> String {
        let p = &self.state.profile;
        let list = if p.monitor {
            &self.state.monitors
        } else {
            &self.state.windows
        };
        list.iter()
            .find(|s| s.id == p.id)
            .map(|s| s.label.clone())
            .unwrap_or_else(|| {
                if p.monitor {
                    tr!("Pantalla completa", "Full screen").into()
                } else {
                    tr!("Ventana del juego", "Game window").into()
                }
            })
    }
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.beat = motion::Beat::new(std::time::Instant::now());
        self.turn.step(&mut self.beat);
        let (alpha, side) = self.turn.place();
        self.shift = motion::snap(14. * side * theme::scale(), window);
        self.animate_scroll(window);
        let view = window.viewport_size();
        self.wide = f32::from(view.width) / theme::scale() >= 1500.;
        // Sin la barra de título ni los márgenes de la página.
        self.tall = (f32::from(view.height) / theme::scale() - 46. - 22. - 56.).floor();
        if self.news {
            self.news_scroll.animate(window);
        }
        for image in self.gallery.trash.drain(..) {
            let _ = window.drop_image(image);
        }
        self.finder.focused = self.finder.field.read(cx).focused(window);
        self.records.focused = self.records.field.read(cx).focused(window);
        self.gallery.search_focused = self.gallery.search.read(cx).focused(window);
        let th = self.theme();
        // Mientras una pestaña se va, sigue siendo la que se dibuja.
        let (tab, scroll) = self
            .turn
            .leaving()
            .cloned()
            .unwrap_or_else(|| (self.tab, self.scroll.clone()));
        if tab != Tab::Capture {
            self.fades.source = Default::default();
        }
        let tape = self.tape_visible().then_some(());
        self.fades.tape.step(tape, &mut self.beat);
        let page_children: Vec<AnyElement> = match tab {
            Tab::Capture => self.capture(&th, cx),
            Tab::Clips => self.clips(&th, cx),
            Tab::Library => self.library(&th, cx),
            Tab::Settings => self.settings(&th, window, cx),
        };
        let page = div()
            .id(("page", tab as usize))
            .relative()
            .top(self.shift)
            .opacity(alpha)
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(if tab == Tab::Settings { 24. } else { 0. }))
            .pt(px(22.))
            .pr(px(40.))
            .pb(px(56.))
            // Sin la barra de pestañas, la Biblioteca deja el mismo margen a ambos lados.
            .pl(px(if self.library { 40. } else { 14. }))
            // Hidden rather than scroll: the wheel is eased by `scroll_by` instead.
            .overflow_hidden()
            .track_scroll(&scroll)
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, window, cx| {
                if this.turn.leaving().is_some() {
                    return;
                }
                let delta = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                let from = this
                    .scroll_target
                    .unwrap_or_else(|| f32::from(this.scroll.offset().y));
                this.scroll_to(from + delta, cx);
            }))
            .children(page_children);
        // La ventana de la Biblioteca es solo la Biblioteca: sin barra de pestañas.
        let rail = (!self.library).then(|| self.rail(&th, cx));
        let news = self.news.then(|| self.news_sheet(&th, cx));
        let tour = self.tour_dialog(&th, cx);
        let welcome = self.welcome_layer(&th, cx);
        let share = self.share_card(&th, cx);
        let conflict = self.conflict_modal(&th, cx);
        let select = self.select_overlay(&th, window, cx);
        let toast = self.notice_toast(&th);
        let update_card = self.update_card(&th, cx);
        let more = self.more_menu(&th, cx);
        let library_layers = self.gallery_overlays(&th, cx);
        if self.beat.moving {
            window.request_animation_frame();
        }
        div()
            .id("cut-root")
            .on_action(cx.listener(|_, _: &NextFocus, window, _| window.focus_next()))
            .on_action(cx.listener(|_, _: &PreviousFocus, window, _| window.focus_prev()))
            .on_action(cx.listener(|s, _: &Escape, window, cx| {
                if s.gallery.rename.take().is_some() {
                    // El campo tenía el foco: sin devolverlo, los atajos de la página no responden.
                    window.focus(&s.focus);
                    cx.notify();
                    return;
                }
                if !s.library && s.state.mic_preview {
                    s.controller.send(C::MicPreview(false));
                }
                if s.select.take().is_some()
                    || s.gallery.confirm.take().is_some()
                    || s.gallery.menu.take().is_some()
                {
                } else if s.conflict.take().is_some() {
                    s.flash =
                        tr!("Los atajos no cambiaron.", "Your shortcuts didn't change.").into();
                } else if s.editing.is_some() {
                    s.cancel_edit(tr!("Edición cancelada.", "Edit canceled."));
                } else if s.news {
                    s.close_news(cx);
                } else if s.tour.is_some() {
                    s.close_tour(cx);
                } else if s.welcome.is_some() {
                    s.close_welcome(cx);
                } else if s.menu || s.more {
                    s.menu = false;
                    s.more = false;
                } else if s.tab == Tab::Settings {
                    s.close_search(window, cx);
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some((key, _)) = this.drag {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.drag_to(key, ev.position);
                        cx.notify();
                    } else {
                        this.drag_done = true;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if this.drag.is_some() {
                        this.drag_done = true;
                    }
                }),
            )
            .relative()
            .size_full()
            .overflow_hidden()
            .text_color(th.text)
            .font_family(theme::sans())
            .text_size(px(16.))
            .flex()
            .flex_col()
            // Room for the title bar, which `Shell` draws (see there).
            .child(div().flex_none().h(px(46.)))
            // Focus lives here, not on the root: a focusable element under the title bar
            // would claim every press there and Windows would never move the window.
            .child(
                div()
                    .id("content")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::gallery_key))
                    .flex_1()
                    .flex()
                    .min_h(px(0.))
                    .children(rail)
                    .child(page),
            )
            .children(toast)
            .children(library_layers)
            .children(share)
            .children(update_card)
            .children(more)
            .children(select)
            .children(news)
            .children(tour)
            .children(welcome)
            .children(conflict)
    }
}

/// La ventana de Cut, en su propio proceso. `returning` dice si Cut ya estaba
/// instalado antes de esta sesión; `has_tray`, si cerrar la ventana deja a Cut en la
/// bandeja o lo cierra del todo.
///
/// Con `library`, la ventana es solo la Biblioteca, en otro proceso que la ventana
/// principal: sus miniaturas y su reproductor no ocupan memoria en ninguna otra parte.
pub fn run(returning: bool, has_tray: bool, library: bool) -> crate::replay::Result<()> {
    let controller = crate::link::Remote::connect()?;
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            fonts::register(cx);
            editor::field::bind(cx);
            cx.bind_keys([
                KeyBinding::new("tab", NextFocus, None),
                KeyBinding::new("shift-tab", PreviousFocus, None),
                KeyBinding::new("escape", Escape, None),
            ]);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1000.), px(680.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(window_title(library).into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let hwnd = match window.window_handle().unwrap().as_raw() {
                        raw_window_handle::RawWindowHandle::Win32(h) => h.hwnd.get(),
                        _ => 0,
                    };
                    let close_controller = controller.clone();
                    let closing = Rc::new(std::cell::Cell::new(false));
                    let close_flag = closing.clone();
                    window.on_window_should_close(cx, move |_, _| {
                        if !library {
                            close_controller.send(C::Editing(false));
                        }
                        if preferences::Preferences::load().minimize_on_close {
                            tray::minimize(hwnd);
                        } else {
                            // Cerrar la ventana termina este proceso y devuelve su memoria;
                            // la captura sigue en el proceso de fondo.
                            tray::hide(hwnd);
                            if has_tray || library {
                                close_flag.set(true);
                            } else {
                                close_controller.send(C::Exit);
                            }
                        }
                        false
                    });
                    let studio = cx.new(move |cx: &mut Context<Studio>| {
                        let focus = cx.focus_handle();
                        window.focus(&focus);
                        let state = controller.snapshot();
                        let mut prefs = preferences::Preferences::load();
                        let light = prefs.is_light();
                        // Una actualización mantiene las novedades pendientes hasta cerrarlas.
                        // Una instalación nueva empieza con el tutorial.
                        let current = env!("CARGO_PKG_VERSION");
                        let news_from = prefs.seen_version.clone();
                        // Las novedades se presentan en la ventana principal.
                        let updated = !library && prefs.needs_news(returning, current);
                        if !library && !updated && prefs.seen_version != current {
                            // Queda pendiente hasta terminarlo o saltarlo.
                            prefs.tutorial = prefs.seen_version.is_empty();
                            prefs.seen_version = current.into();
                            let _ = prefs.save(false);
                        }
                        let paused = prefs.paused;
                        let tutorial = !library && !updated && prefs.tutorial;
                        let gallery = gallery::Gallery::new(light, cx);
                        let finder = finder::Finder::new(light, cx);
                        let records = records::Records::new(light, cx);
                        let sea = cx.new(|_| sea::SeaView::new(paused, light));
                        let tape = cx.new(|_| tape::TapeView::new(light));
                        // Biblioteca: miniaturas y el cuadro bajo el mouse llegan rápido
                        // sin acelerar el resto de la página.
                        // Sin miniaturas a la vista, revisa solo cuatro veces por segundo.
                        cx.spawn(async move |this, cx| {
                            let mut shown = true;
                            loop {
                                cx.background_executor()
                                    .timer(Duration::from_millis(if shown { 33 } else { 250 }))
                                    .await;
                                let alive = this.update(cx, |this, cx| {
                                    shown = this.gallery_shown() && this.visible;
                                    if shown && this.gallery_poll() {
                                        this.refresh_near(cx);
                                        cx.notify();
                                    }
                                });
                                if alive.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        cx.spawn(async move |this, cx| {
                            loop {
                                cx.background_executor()
                                    .timer(Duration::from_millis(120))
                                    .await;
                                if this
                                    .update(cx, |this, cx| {
                                        // Al abrirse desde la bandeja, al frente y sin minimizar.
                                        let page = this.controller.take_show();
                                        if page.is_some()
                                            || (this.frame == 0 && !this.closing.get())
                                        {
                                            this.closing.set(false);
                                            tray::show(this.hwnd);
                                            match page {
                                                Some(Page::Capture) => {
                                                    this.set_tab(Tab::Capture, cx)
                                                }
                                                Some(Page::Space) => {
                                                    this.open_section(finder::Section::Space, cx)
                                                }
                                                _ => {}
                                            }
                                        }
                                        if this.library && this.frame == 0 {
                                            this.gallery_enter();
                                        }
                                        // Al cerrar la ventana, esperar los trabajos pendientes.
                                        if this.controller.quit()
                                            || (this.closing.get() && !this.gallery_busy(cx))
                                        {
                                            this.gallery_flush_now();
                                            if !this.library {
                                                this.controller.send(C::Visible(false));
                                            }
                                            crate::logs::flush();
                                            cx.quit();
                                            return;
                                        }
                                        let visible = tray::visible(this.hwnd);
                                        let active = tray::active(this.hwnd);
                                        if !active {
                                            this.stop_talk_preview();
                                            if this.state.mic_preview && !this.library {
                                                this.controller.send(C::MicPreview(false));
                                            }
                                        }
                                        if !visible {
                                            this.select = None;
                                            this.more = false;
                                            this.cancel_edit("");
                                            this.stop_talk_preview();
                                            this.drag = None;
                                        }
                                        let restored = visible && !this.visible;
                                        if this.visible != visible {
                                            this.visible = visible;
                                            if !visible {
                                                this.suspend_posters();
                                            }
                                            if this.closing.get()
                                                && let Some(viewer) = &this.gallery.viewer
                                            {
                                                viewer.update(cx, |v, cx| v.pause(cx));
                                            }
                                            // Los medidores y dispositivos son de la ventana
                                            // principal; la Biblioteca no los necesita.
                                            if !this.library {
                                                this.controller.send(C::Visible(visible));
                                            }
                                        }
                                        let mut redraw = this.sync_state() || restored;
                                        this.retire_notice(visible);
                                        redraw |= this.discord_poll();
                                        this.space_poll(cx);
                                        this.usage_poll(cx);
                                        this.records_poll(cx);
                                        if let Some(target) = this.editing {
                                            redraw = true;
                                            if let Some(binding) = this.controller.take_captured() {
                                                this.editing = None;
                                                this.controller.send(C::Editing(false));
                                                if binding.is_escape() {
                                                    this.flash =
                                                        tr!("Edición cancelada.", "Edit canceled.")
                                                            .into();
                                                } else {
                                                    this.captured(target, binding);
                                                }
                                            }
                                        }
                                        if this.drag_done {
                                            this.drag = None;
                                            this.drag_done = false;
                                            redraw = true;
                                        }
                                        if this.refreshing.is_some() {
                                            redraw = true;
                                            if this.refreshing.is_some_and(|t| {
                                                t.elapsed() > Duration::from_millis(1100)
                                            }) {
                                                this.refreshing = None;
                                            }
                                        }
                                        this.frame = this.frame.wrapping_add(1);
                                        // La Biblioteca sigue los Ajustes que se cambian en la
                                        // ventana principal (tema, vista previa) sin reabrirse.
                                        let refresh_prefs =
                                            visible && (restored || this.frame % 13 == 0);
                                        if refresh_prefs && this.library {
                                            let disk = preferences::Preferences::load();
                                            let language = disk.language;
                                            redraw |= disk.hover_preview
                                                != this.prefs.hover_preview
                                                || disk.limit != this.prefs.limit
                                                || disk.limit_gb != this.prefs.limit_gb;
                                            this.prefs = preferences::Preferences {
                                                library_seen: this.prefs.library_seen,
                                                library_list: this.prefs.library_list,
                                                ..disk
                                            };
                                            if language.is_english() != crate::lang::english() {
                                                redraw = true;
                                                this.sync_language();
                                                this.sync_theme(cx);
                                            }
                                        }
                                        if refresh_prefs && (this.prefs.system || this.library) {
                                            let light = this.prefs.is_light();
                                            if light != this.light {
                                                this.light = light;
                                                this.sync_theme(cx);
                                            }
                                        }
                                        let (paused, light) = (this.prefs.paused, this.light);
                                        this.sea.update(cx, |s, cx| {
                                            if s.light != light {
                                                cx.notify();
                                            }
                                            s.paused = paused;
                                            s.visible = visible
                                                && active
                                                && !crate::link::capture_pressure();
                                            s.light = light;
                                        });
                                        this.tape.update(cx, |t, cx| {
                                            if t.light != light {
                                                cx.notify();
                                            }
                                            t.light = light;
                                            if t.observe(
                                                this.state.seconds,
                                                this.state.profile.seconds,
                                                &this.state.tape,
                                                visible && this.tape_visible(),
                                            ) {
                                                cx.notify();
                                            }
                                        });
                                        // The page is rebuilt only when something on it changed.
                                        // The meters on Captura animate while there is sound,
                                        // plus one more tick to settle back to silence.
                                        let sounding =
                                            this.state.waves.values().flatten().any(|v| *v > 0);
                                        let talking = this.talking();
                                        let meters = this.tab == Tab::Capture
                                            && (sounding
                                                || this.meters_live
                                                || talking != this.was_talking);
                                        this.meters_live = sounding;
                                        this.was_talking = talking;
                                        if visible && (redraw || meters) {
                                            cx.notify();
                                        }
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        })
                        .detach();
                        Studio {
                            hwnd,
                            closing,
                            library,
                            prefs,
                            light,
                            tab: if library { Tab::Library } else { Tab::Capture },
                            turn: motion::Turn::entering(),
                            shift: Pixels::ZERO,
                            beat: motion::Beat::new(std::time::Instant::now()),
                            rail_mark: motion::Spring::new(0.),
                            more: false,
                            wide: false,
                            tall: 0.,
                            finder,
                            boards: Default::default(),
                            tour: updated.then(tour::Tour::default),
                            welcome: tutorial.then(welcome::Welcome::new),
                            spots: Default::default(),
                            news: false,
                            news_closing: false,
                            news_gen: 0,
                            news_from,

                            codec_tip: None,
                            update_hidden: None,
                            focus,
                            editing: None,
                            conflict: None,
                            flash: "".into(),
                            last_talk: None,
                            menu: false,
                            refreshing: None,
                            test_talk: false,
                            visible: true,
                            frame: 0,
                            meters_live: false,
                            was_talking: false,
                            controller,
                            state,
                            sea,
                            tape,
                            seg: HashMap::new(),
                            seg_last: HashMap::new(),
                            space: space::Space::default(),
                            usage: telemetry::Usage::default(),
                            records,
                            sliders: HashMap::new(),
                            track_ids: Vec::new(),
                            drag: None,
                            drag_done: false,
                            scroll: ScrollHandle::new(),
                            scroll_target: None,
                            scroll_tick: None,
                            news_scroll: SmoothScroll::default(),
                            select: None,
                            select_bounds: HashMap::new(),
                            pending_profile: None,
                            pending_settings: None,
                            tape_slot: Rc::default(),
                            gallery,
                            fades: Fades::default(),
                            notice_clock: NoticeClock::default(),
                        }
                    });
                    cx.new(|cx| Shell::new(studio, cx))
                },
            )
            .unwrap();
            cx.activate(true);
        });
    Ok(())
}

/// Window root. Three layers, each redrawn on its own: the sea (24 FPS), the page
/// (only when something on it changes) and the replay tape (when its audio advances).
struct Shell {
    studio: Entity<Studio>,
    sea: Entity<sea::SeaView>,
    tape: Entity<tape::TapeView>,
    slot: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Cuánto se vio la cinta en el cuadro anterior.
    tape_alpha: f32,
}

impl Shell {
    fn new(studio: Entity<Studio>, cx: &mut Context<Self>) -> Self {
        let (sea, tape, slot) = {
            let s = studio.read(cx);
            (s.sea.clone(), s.tape.clone(), s.tape_slot.clone())
        };
        cx.observe(&studio, |_, _, cx| cx.notify()).detach();
        cx.spawn(async move |this, cx| {
            let mut prev = std::time::Instant::now();
            let mut idle = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(if idle { 250 } else { 41 }))
                    .await;
                let now = std::time::Instant::now();
                let dt = (now - prev).as_secs_f64();
                prev = now;
                let alive = this.update(cx, |shell, cx| {
                    let mut running = false;
                    shell.sea.update(cx, |s, cx| {
                        if s.advance(dt.min(0.1)) {
                            running = true;
                            cx.notify();
                        }
                    });
                    !running
                });
                match alive {
                    Ok(sleep) => idle = sleep,
                    Err(_) => break,
                }
            }
        })
        .detach();
        Self {
            studio,
            sea,
            tape,
            slot,
            tape_alpha: 0.,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = window.viewport_size();
        theme::fit(f32::from(view.width), f32::from(view.height));
        let studio = self.studio.read(cx);
        // La cinta acompaña a su página: aparece, se corre y se va con ella.
        let shown = studio.tape_alpha();
        let tape = self.slot.get().filter(|_| shown > 0.);
        let shift = studio.shift;
        // El reproductor va en su propia capa: sus 60 cuadros por segundo no redibujan
        // la página de la biblioteca que queda debajo.
        let viewer = match (&studio.gallery.viewer, &studio.gallery.photo) {
            (Some(viewer), _) => Some(AnyView::from(viewer.clone())),
            (None, photo) => photo.clone().map(AnyView::from),
        };
        // GPUI repite el dibujo guardado aunque cambie su opacidad: mientras la cinta
        // aparece o se va, se dibuja de nuevo en cada cuadro.
        let shown = if studio.state.waiting {
            0.32 * shown
        } else {
            shown
        };
        let still = std::mem::replace(&mut self.tape_alpha, shown) == shown;
        // The title bar is drawn here, outside the cached page: GPUI does not carry the
        // drag and caption areas over when it reuses a cached view, so inside the page
        // they would vanish on every frame the sea alone redraws.
        let th = studio.theme();
        let titlebar = studio
            .titlebar(&th)
            .text_color(th.text)
            .font_family(theme::sans())
            .text_size(px(16.));
        div()
            .size_full()
            .relative()
            .child(div().absolute().top_0().left_0().size_full().child(
                AnyView::from(self.sea.clone()).cached(StyleRefinement::default().size_full()),
            ))
            .child(
                AnyView::from(self.studio.clone()).cached(StyleRefinement::default().size_full()),
            )
            .when_some(tape, |d, b| {
                d.child(
                    div()
                        .absolute()
                        .opacity(shown)
                        .left(b.origin.x)
                        .top(b.origin.y + shift)
                        .w(b.size.width)
                        .h(b.size.height)
                        .child(if still {
                            AnyView::from(self.tape.clone())
                                .cached(StyleRefinement::default().size_full())
                        } else {
                            self.tape.clone().into()
                        }),
                )
            })
            // Encima de la cinta: desde Captura también se abren clips.
            .when_some(viewer, |d, v| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .child(v.cached(StyleRefinement::default().size_full())),
                )
            })
            .child(div().absolute().top_0().left_0().w_full().child(titlebar))
    }
}

#[cfg(test)]
mod tests {
    use super::{NOTICE_TIME, NoticeClock};
    use std::time::Instant;

    #[test]
    fn a_notice_leaves_after_a_while_in_sight() {
        let start = Instant::now();
        let mut clock = NoticeClock::default();
        assert!(!clock.tick(1, true, start));
        assert!(!clock.tick(1, true, start + NOTICE_TIME / 2));
        assert!(clock.tick(1, true, start + NOTICE_TIME));
        assert!(clock.gone);
        // Ya se retiró: no hay nada más que redibujar.
        assert!(!clock.tick(1, true, start + NOTICE_TIME * 2));
    }

    #[test]
    fn the_same_notice_again_is_shown_again() {
        let start = Instant::now();
        let mut clock = NoticeClock::default();
        clock.tick(1, true, start);
        clock.tick(1, true, start + NOTICE_TIME);
        assert!(!clock.tick(2, true, start + NOTICE_TIME));
        assert!(!clock.gone);
    }

    #[test]
    fn a_notice_waits_while_the_clock_is_stopped() {
        let start = Instant::now();
        let mut clock = NoticeClock::default();
        clock.tick(1, false, start);
        assert!(!clock.tick(1, false, start + NOTICE_TIME * 3));
        assert!(!clock.tick(1, true, start + NOTICE_TIME * 3));
        assert!(clock.tick(1, true, start + NOTICE_TIME * 4));
    }
}
