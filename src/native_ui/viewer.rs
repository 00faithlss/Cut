//! Reproductor de la biblioteca: una ventana flotante sobre la página que puede llenar
//! la ventana de Cut, con recorte rápido que guarda un clip nuevo junto al original.
use super::{
    Escape,
    theme::{self, Theme, hex, hexa, px},
    widgets::{self, cta, ghost, icon},
};
use crate::{
    discord,
    editor::{
        clip::{Clip, Kind as TrackKind},
        compose::View,
        draft,
        export::Request,
        job::{self, Event},
        model::{Edit, Framing, Seg, Settings},
        overlay::{Overlay, Show},
        player::{Play, Screen, Shot, Sound, Thumbs},
    },
    lang::{Label, text},
    library::{self, Entry, Local},
};
use gpui::{prelude::*, *};
use raw_window_handle::HasWindowHandle;
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Última carpeta elegida con «Guardar en…» mientras Cut está abierto.
static LAST_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Cuadros de la tira del recorte.
const STRIP: usize = 8;
const STRIP_SIZE: (u32, u32) = (192, 108);

const MISSING: Label = text(
    "El archivo ya no está en su carpeta.",
    "The file is no longer in its folder.",
);
const DAMAGED: Label = text(
    "Puede estar dañado o incompleto.",
    "It may be damaged or incomplete.",
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Play,
    Trim,
}

pub(super) enum ViewerEvent {
    Close,
    Editor(PathBuf),
    /// El recorte nuevo y si se guardó con alguna pista silenciada.
    Saved(PathBuf, bool),
    /// Copiar el tramo elegido para Discord, sin guardarlo.
    Discord(PathBuf, Box<Edit>),
    /// Pasar al clip anterior o, con `true`, al siguiente.
    Step(bool),
}

/// Si en la Biblioteca hay algo antes y después de lo que se está viendo.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Near {
    pub back: bool,
    pub ahead: bool,
}

/// Lo que un visor le deja al siguiente al cambiar de clip, para que el cambio no parpadee.
#[derive(Clone, Default)]
pub(super) struct Handoff {
    pub full: bool,
    pub stage: Bounds<Pixels>,
    /// La miniatura, mientras llega la imagen de verdad.
    pub poster: Option<Arc<RenderImage>>,
}

impl EventEmitter<ViewerEvent> for Viewer {}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Seek,
    Strip,
    A,
    B,
    /// Mueve el tramo completo; `from` es el instante donde se tomó.
    Range {
        from: f64,
        a: f64,
        b: f64,
    },
}

pub(super) type Area = Rc<Cell<Bounds<Pixels>>>;

/// Distancia, a cada lado de la línea blanca, desde la que se puede tomar.
const PLAYHEAD_REACH: f32 = 6.;

pub(super) struct Viewer {
    entry: Arc<Entry>,
    source: Arc<Clip>,
    near: Near,
    /// Se llegó desde otro clip: el diálogo ya estaba en pantalla y no vuelve a entrar.
    stepped: bool,
    poster: Option<Arc<RenderImage>>,
    /// El mismo clip con sus paquetes de audio, que la Biblioteca no guarda.
    clip: Option<Arc<Clip>>,
    light: bool,
    pub(super) focus: FocusHandle,
    t: f64,
    playing: bool,
    frame_pending: bool,
    full: bool,
    trimming: bool,
    a: f64,
    b: f64,
    muted: Vec<bool>,
    /// Cómo se ven las teclas, según lo elegido en el Editor.
    keys: Overlay,
    tracks_open: bool,
    screen: Screen,
    thumbs: Thumbs,
    sound: Sound,
    plan: Option<Play>,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    asked: Option<Shot>,
    shown: Option<(Shot, Arc<RenderImage>)>,
    strip: Vec<Option<Arc<RenderImage>>>,
    strip_asked: bool,
    trash: Vec<Arc<RenderImage>>,
    video: Area,
    stage: Area,
    bar: Area,
    rail: Area,
    grab: Option<Grab>,
    saving: Option<f64>,
    cancel: Option<Arc<AtomicBool>>,
    /// El selector de «Guardar en…» está abierto.
    picking: Arc<AtomicBool>,
    error: Option<String>,
    /// Por qué no se ve el video, para decirlo en su lugar.
    failed: Option<Label>,
    scale: f32,
    last: Instant,
    /// Dónde quedó la reproducción en el último refresco.
    left_at: f64,
    today: Local,
}

fn picture(image: crate::editor::player::Image) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// Interruptor de pista: 42 × 24, naranja encendido.
fn track_switch(th: &Theme, id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let edge = th.ink(0.3);
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(42.))
        .h(px(24.))
        .rounded_full()
        .border_1()
        .border_color(if on { th.accent } else { th.ink(0.14) })
        .bg(if on { th.accent } else { th.ink(0.06) })
        .cursor_pointer()
        .when(!on, move |d| d.hover(move |s| s.border_color(edge)))
        .child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(if on { 20. } else { 3. }))
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(if on { hex(0x0A0A0B) } else { th.muted }),
        )
}

pub(super) fn measure(area: &Area) -> impl IntoElement {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| ())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// Espacio a cada lado del diálogo, donde van las flechas.
pub(super) const STEP_SIDE: f32 = 68.;

/// Ancho útil del diálogo. Se calcula en vez de medirse: al pasar a un clip de otra forma,
/// la medida anterior haría saltar el tamaño durante un cuadro.
pub(super) fn inner_width(dialog: Pixels, view: Pixels, side: Pixels) -> f32 {
    f32::from(dialog.min(view - side * 2.) - px(44.)) - 2.
}

/// Flecha para pasar al clip de al lado; apagada si no hay otro. Va pegada al borde de la
/// ventana y no al diálogo, que cambia de ancho con cada video: así se puede pulsar
/// varias veces seguidas sin caer en otro botón.
pub(super) fn step_button(
    th: &Theme,
    id: &'static str,
    name: &'static str,
    on: bool,
) -> Stateful<Div> {
    ghost(th, id)
        // En pantalla completa queda sobre el video, que también recibe clics.
        .occlude()
        .w(px(40.))
        .h(px(40.))
        .px(px(0.))
        .justify_center()
        .rounded(px(14.))
        .bg(th.menu)
        .when(!on, |d| d.opacity(0.35).cursor_default())
        .child(icon(name, 18., th.text))
}

/// Pone una flecha en su costado, a media altura de la ventana.
pub(super) fn step_side(ahead: bool, button: Stateful<Div>) -> Div {
    div()
        .absolute()
        .top(px(46.))
        .bottom_0()
        .w(px(STEP_SIDE))
        .map(|d| if ahead { d.right_0() } else { d.left_0() })
        .flex()
        .items_center()
        .justify_center()
        .child(button)
}

pub(super) fn keycap(th: &Theme, key: &'static str) -> Div {
    div()
        .font_family(theme::mono())
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(6.))
        .py(px(2.))
        .rounded(px(6.))
        .border_1()
        .border_color(th.ink(0.14))
        .text_color(th.secondary)
        .child(key)
}

impl Viewer {
    pub(super) fn new(
        entry: Arc<Entry>,
        source: Arc<Clip>,
        mode: Mode,
        light: bool,
        _directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let shown = tx.clone();
        let thumb = tx.clone();
        let dur = entry.dur();
        let trim = mode == Mode::Trim;
        let a = (dur * 0.18 * 10.).round() / 10.;
        let b = ((dur * 0.53 * 10.).round() / 10.).max(a + 1.).min(dur);
        super::playback_events(cx, |this| this.last, Self::tick);
        job::open(source.path.clone(), tx.clone());
        Self {
            clip: None,
            muted: vec![false; source.tracks.len()],
            light,
            focus: cx.focus_handle(),
            t: if trim { a } else { 0. },
            playing: !trim,
            frame_pending: false,
            full: false,
            trimming: trim,
            a,
            b,
            keys: draft::keys(&source.path),
            tracks_open: false,
            screen: Screen::playback(move |shot, image| {
                let _ = shown.send(Event::Shown(shot, image.map_err(|e| e.to_string())));
            }),
            thumbs: Thumbs::new(move |shot, image| {
                let _ = thumb.send(Event::Thumb(shot, image.ok()));
            }),
            sound: Sound::new(),
            plan: None,
            tx,
            rx,
            asked: None,
            shown: None,
            strip: vec![None; STRIP],
            strip_asked: false,
            trash: Vec::new(),
            video: Area::default(),
            stage: Area::default(),
            bar: Area::default(),
            rail: Area::default(),
            grab: None,
            saving: None,
            cancel: None,
            picking: Arc::default(),
            error: None,
            failed: None,
            scale: window.scale_factor(),
            last: Instant::now(),
            left_at: 0.,
            today: Local::now(),
            near: Near::default(),
            stepped: false,
            poster: None,
            entry,
            source,
        }
    }

    pub(super) fn path(&self) -> &PathBuf {
        &self.entry.path
    }

    pub(super) fn set_near(&mut self, near: Near, cx: &mut Context<Self>) {
        if self.near != near {
            self.near = near;
            cx.notify();
        }
    }

    /// Lo que recibe el visor que reemplaza a este.
    pub(super) fn handoff(&self) -> Handoff {
        Handoff {
            full: self.full,
            stage: self.stage.get(),
            poster: None,
        }
    }

    /// Sigue donde estaba el visor anterior, sin volver a entrar.
    pub(super) fn take_over(&mut self, from: Handoff) {
        self.stepped = true;
        self.full = from.full;
        self.stage.set(from.stage);
        self.poster = from.poster;
    }

    /// Cambiar de clip a mitad de un recorte lo perdería.
    fn can_step(&self) -> bool {
        !self.trimming && self.saving.is_none() && !self.picking.load(Ordering::Acquire)
    }

    fn step(&mut self, ahead: bool, cx: &mut Context<Self>) {
        let there = if ahead {
            self.near.ahead
        } else {
            self.near.back
        };
        if there && self.can_step() {
            cx.emit(ViewerEvent::Step(ahead));
        }
    }

    pub(super) fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        if self.light != light {
            self.light = light;
            cx.notify();
        }
    }

    fn th(&self) -> Theme {
        if self.light {
            Theme::light()
        } else {
            Theme::dark()
        }
    }

    fn dur(&self) -> f64 {
        self.entry.dur()
    }

    /// Las imágenes que siguen en la memoria de la ventana: GPUI no las suelta solas.
    pub(super) fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut images = std::mem::take(&mut self.trash);
        images.extend(self.shown.take().map(|(_, image)| image));
        images.extend(self.strip.iter_mut().filter_map(Option::take));
        images
    }

    pub(super) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    pub(super) fn pause(&mut self, cx: &mut Context<Self>) {
        if self.playing {
            self.playing = false;
            self.sync_sound();
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.sound.play(None);
        cx.emit(ViewerEvent::Close);
    }

    // ---------- reproducción ----------

    /// Consultar el reloj en cada refresco, pero redibujar solo al recibir
    /// otra imagen. Un monitor rápido puede refrescar varias veces por cuadro.
    fn next_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playing && !self.frame_pending {
            self.frame_pending = true;
            cx.on_next_frame(window, |this, window, cx| {
                this.frame_pending = false;
                this.tick(cx);
                this.next_frame(window, cx);
            });
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        let mut redraw = false;
        while let Ok(event) = self.rx.try_recv() {
            redraw = true;
            self.receive(event, cx);
        }
        if self.t != self.left_at && self.plan.take().is_some() {
            // Se saltó a otra parte: el sonido empieza de nuevo ahí.
            self.sound.play(None);
        }
        if self.playing && !self.behind() {
            // El sonido marca el paso: si la ventana se demoró, la imagen lo alcanza.
            let mut t = match &self.plan {
                Some(plan) => plan.now().max(self.t),
                None => self.t + dt,
            };
            if self.trimming {
                if t >= self.b || t < self.a {
                    t = self.a;
                }
            } else if t >= self.dur() {
                t = self.dur();
                self.playing = false;
                redraw = true;
            }
            self.t = t;
        }
        self.request_picture();
        if self.trimming && !self.strip_asked {
            self.strip_asked = true;
            let r = self.source.recorded;
            let shots = (0..STRIP)
                .map(|i| Shot {
                    path: self.source.path.clone(),
                    time: (i as f64 + 0.5) / STRIP as f64 * self.dur(),
                    view: View::on_canvas(&Framing::default(), (r.w, r.h), STRIP_SIZE),
                    size: STRIP_SIZE,
                    texts: Vec::new(),
                    keys: None,
                    soon: None,
                })
                .collect();
            self.thumbs.want(shots);
        }
        self.sync_sound();
        self.left_at = self.t;
        if redraw {
            cx.notify();
        }
    }

    fn receive(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Shown(shot, Ok(image)) => {
                if let Some(image) = picture(image) {
                    self.poster = None;
                    self.recover();
                    if let Some((_, old)) = self.shown.replace((shot, image)) {
                        self.trash.push(old);
                    }
                }
            }
            Event::Shown(_, Err(error)) => {
                // Cada salto en la línea de tiempo vuelve a pedir la imagen: anotarlo una vez.
                if self.failed.is_none() {
                    crate::log_warn!("Reproductor: {error}");
                }
                self.playing = false;
                self.failed = Some(if self.source.path.exists() {
                    DAMAGED
                } else {
                    MISSING
                });
                self.error = Some(trf!(
                    "No se pudo reproducir el video. {error}",
                    "Couldn't play the video. {error}"
                ));
            }
            Event::Thumb(shot, image) => {
                let i = ((shot.time / self.dur()) * STRIP as f64 - 0.5).round();
                if let (Some(image), Ok(i)) = (image.and_then(picture), usize::try_from(i as i64))
                    && i < STRIP
                    && let Some(old) = self.strip[i].replace(image)
                {
                    self.trash.push(old);
                }
            }
            Event::Progress(value) => self.saving = Some(value),
            Event::Exported(result) => {
                self.saving = None;
                self.cancel = None;
                match result {
                    Ok(done) => {
                        self.sound.play(None);
                        cx.emit(ViewerEvent::Saved(done.path, self.muted.contains(&true)));
                    }
                    Err(error) => {
                        self.error = Some(trf!(
                            "No se pudo guardar. {error}",
                            "Couldn't save. {error}"
                        ))
                    }
                }
            }
            Event::Directory(directory) => {
                if let Ok(mut last) = LAST_FOLDER.lock() {
                    *last = Some(directory.clone());
                }
                self.save_in(directory);
            }
            Event::Open(clip) => self.clip = Some(Arc::new(clip)),
            Event::Error(error) => {
                crate::log_warn!("Reproductor: {error}");
                self.error = Some(error);
            }
            _ => {}
        }
    }

    fn wanted(&self) -> Option<Shot> {
        let b = self.video.get();
        let r = self.source.recorded;
        let w = (f32::from(b.size.width) * self.scale).round() as u32;
        let h = (f32::from(b.size.height) * self.scale).round() as u32;
        if w < 16 || h < 16 {
            return None;
        }
        // Nunca más grande que el video, y en pasos de 16 para no redibujar por un píxel. El
        // alto sale del ancho: redondeado por su cuenta, dejaba barras a los lados.
        let k = (f64::from(r.w) / f64::from(w))
            .min(f64::from(r.h) / f64::from(h))
            .min(1.);
        let width = (((f64::from(w) * k) as u32) / 16 * 16).max(16);
        let height = f64::from(width) * f64::from(r.h) / f64::from(r.w);
        let size = (width, (height.round() as u32).max(16));
        let last = self.dur() - 0.5 / f64::from(r.fps.max(1));
        let time = self.t.min(last).max(0.);
        // En una pantalla de 165 Hz puede tocar varias veces la misma imagen.
        // Usa sus tiempos de presentación reales, también con cadencia variable.
        let time = self
            .clip
            .as_ref()
            .map_or(time, |clip| clip.frame_time(time));
        Some(Shot {
            path: self.source.path.clone(),
            time,
            view: View::on_canvas(&Framing::default(), (r.w, r.h), size),
            size,
            texts: Vec::new(),
            keys: self.clip.as_ref().and_then(|clip| self.keys.at(clip, time)),
            soon: None,
        })
    }

    fn behind(&self) -> bool {
        let Some(wanted) = self.asked.as_ref() else {
            return true;
        };
        self.shown
            .as_ref()
            .is_none_or(|(shot, _)| (shot.time - wanted.time).abs() > 0.3)
    }

    fn request_picture(&mut self) {
        let wanted = self.wanted();
        if wanted != self.asked {
            if let Some(shot) = &wanted {
                self.screen.show(shot.clone());
            }
            self.asked = wanted;
        }
    }

    fn edit(&self) -> Edit {
        let mut edit = Edit::fresh(self.dur(), self.muted.len());
        for (track, muted) in edit.tracks.iter_mut().zip(&self.muted) {
            track.on = !muted;
        }
        edit
    }

    fn sync_sound(&mut self) {
        let Some(clip) = self.clip.clone() else {
            return;
        };
        let silent = self.muted.iter().all(|m| *m);
        if !self.playing || silent || self.behind() {
            if self.plan.take().is_some() {
                self.sound.play(None);
            }
            return;
        }
        let current = self.plan.as_ref().is_some_and(|p| {
            (p.now() - self.t).abs() < 0.18
                && p.edit
                    .tracks
                    .iter()
                    .map(|track| !track.on)
                    .eq(self.muted.iter().copied())
        });
        if !current {
            let plan = Play {
                clip,
                sources: Vec::new(),
                edit: self.edit(),
                solo: None,
                at: self.t,
                speed: 1.,
                since: Instant::now(),
            };
            self.sound.play(Some(plan.clone()));
            self.plan = Some(plan);
        }
    }

    /// Después de un fallo, vuelve a pedir lo que falta: el archivo puede haber regresado.
    fn recover(&mut self) {
        if self.failed.take().is_none() {
            return;
        }
        self.error = None;
        self.strip_asked = false;
        if self.clip.is_none() {
            job::open(self.source.path.clone(), self.tx.clone());
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.failed.is_some() {
            self.recover();
            self.asked = None;
        }
        if !self.playing {
            if self.trimming && (self.t < self.a || self.t >= self.b - 0.05) {
                self.t = self.a;
            } else if !self.trimming && self.t >= self.dur() - 0.05 {
                self.t = 0.;
            }
        }
        self.playing = !self.playing;
        self.last = Instant::now();
        cx.notify();
    }

    fn toggle_trim(&mut self, cx: &mut Context<Self>) {
        self.tracks_open = false;
        if self.trimming {
            self.trimming = false;
        } else {
            self.trimming = true;
            self.playing = false;
            self.t = self.t.clamp(self.a, self.b);
        }
        cx.notify();
    }

    /// Pantalla completa de verdad: la ventana de Cut ocupa todo el monitor.
    fn toggle_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.full = !self.full;
        if window.is_fullscreen() != self.full {
            window.toggle_fullscreen();
        }
        self.tracks_open = false;
        cx.notify();
    }

    fn set_a(&mut self, v: f64) {
        self.error = None;
        self.a = v.min(self.b - 1.).max(0.);
        self.t = self.a;
        self.playing = false;
    }

    fn set_b(&mut self, v: f64) {
        self.error = None;
        self.b = v.max(self.a + 1.).min(self.dur());
        self.t = (self.b - 1.5).max(self.a);
        self.playing = false;
    }

    fn mark_a(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.a = ((self.t * 10.).round() / 10.).min(self.b - 1.).max(0.);
        cx.notify();
    }

    fn mark_b(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.b = ((self.t * 10.).round() / 10.)
            .max(self.a + 1.)
            .min(self.dur());
        cx.notify();
    }

    fn original_folder(&self) -> PathBuf {
        self.entry
            .path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default()
    }

    /// Guarda junto al original.
    fn save(&mut self) {
        let directory = self.original_folder();
        self.save_in(directory);
    }

    /// Abre el selector de Windows y guarda en la carpeta elegida; empieza en la última
    /// usada en esta sesión o, si no hay, en la del original.
    fn save_elsewhere(&mut self, window: &Window) {
        if self.saving.is_some() || self.picking.swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(raw_window_handle::RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        let current = LAST_FOLDER
            .lock()
            .ok()
            .and_then(|last| last.clone())
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| self.original_folder());
        let tx = self.tx.clone();
        let picking = self.picking.clone();
        self.error = None;
        self.playing = false;
        std::thread::spawn(move || {
            let event = match crate::export_folder::choose(
                owner,
                &current,
                tr!("Guardar recorte en", "Save trim to"),
            ) {
                Ok(Some(path)) => Some(Event::Directory(path)),
                Ok(None) => None,
                Err(error) => Some(Event::Error(trf!(
                    "No se pudo abrir el selector de carpetas. {error}",
                    "Couldn't open the folder picker. {error}"
                ))),
            };
            picking.store(false, Ordering::Release);
            if let Some(event) = event {
                let _ = tx.send(event);
            }
        });
    }

    /// Solo el tramo elegido, con las pistas que siguen encendidas.
    fn trimmed(&self) -> Edit {
        let seg = Seg {
            at: 0.,
            start: self.a,
            end: self.b,
            ..Seg::whole(0.)
        };
        let mut edit = self.edit();
        edit.video = vec![seg];
        for track in &mut edit.tracks {
            track.segs = vec![seg];
        }
        edit
    }

    /// Deja el tramo en el portapapeles, listo para Discord. La Biblioteca prepara la copia
    /// y muestra el avance, así que el reproductor se cierra.
    fn copy_for_discord(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        if discord::too_long(&self.source, self.b - self.a) {
            self.error = Some(trf!(
                "Para que quepa en 20 MB, el tramo puede durar hasta {}.",
                "To fit in 20 MB, the selection can be up to {} long.",
                library::clock(discord::MAX_SECONDS)
            ));
            cx.notify();
            return;
        }
        self.sound.play(None);
        cx.emit(ViewerEvent::Discord(
            self.entry.path.clone(),
            Box::new(self.trimmed()),
        ));
    }

    fn save_in(&mut self, directory: PathBuf) {
        if self.saving.is_some() {
            return;
        }
        let mut edit = self.trimmed();
        // El recorte se copia sin perder calidad y lleva las teclas aparte, como el original.
        edit.keys = Overlay {
            show: if self.keys.show == Show::Off {
                Show::Off
            } else {
                Show::Apart
            },
            ..self.keys
        };
        let request = Request {
            edit,
            framing: Framing::default(),
            settings: Settings::default(),
            name: self.source.trimmed_stem(),
        };
        self.error = None;
        self.playing = false;
        self.saving = Some(0.);
        self.cancel = Some(job::export(
            self.source.clone(),
            Vec::new(),
            request,
            directory,
            self.tx.clone(),
        ));
    }

    // ---------- mouse ----------

    fn time_on(&self, area: &Area, x: Pixels, inset: f32) -> f64 {
        let b = area.get();
        let width = f32::from(b.size.width) - 2. * inset;
        if width <= 0. {
            return self.t;
        }
        let at = ((f32::from(x - b.left()) - inset) / width).clamp(0., 1.);
        f64::from(at) * self.dur()
    }

    fn drag_to(&mut self, grab: Grab, x: Pixels) {
        match grab {
            Grab::Seek => {
                let t = self.time_on(&self.bar, x, 0.);
                self.t = if self.trimming {
                    t.clamp(self.a, self.b)
                } else {
                    t
                };
            }
            Grab::Strip => {
                let t = self.time_on(&self.rail, x, 7. * theme::scale());
                self.t = t.clamp(self.a, self.b);
                self.playing = false;
            }
            Grab::A => {
                let t = self.time_on(&self.rail, x, 7. * theme::scale());
                self.set_a((t * 10.).round() / 10.);
            }
            Grab::B => {
                let t = self.time_on(&self.rail, x, 7. * theme::scale());
                self.set_b((t * 10.).round() / 10.);
            }
            Grab::Range { from, a, b } => {
                let t = self.time_on(&self.rail, x, 7. * theme::scale());
                // El tramo conserva su duración y no sale del clip.
                let shift = (((t - from) * 10.).round() / 10.).clamp(-a, self.dur() - b);
                self.a = a + shift;
                self.b = b + shift;
                self.t = self.a;
                self.playing = false;
            }
        }
    }

    fn drag_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(grab) = self.grab else {
            return;
        };
        if ev.pressed_button == Some(MouseButton::Left) {
            self.drag_to(grab, ev.position.x);
            cx.notify();
        } else {
            self.grab = None;
        }
    }

    fn drag_end(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Un clic dentro del tramo, sin arrastrar, sigue colocando el cabezal.
        if let Some(Grab::Range { from, a, b }) = self.grab
            && self.a == a
        {
            self.t = from.clamp(a, b);
            self.playing = false;
            cx.notify();
        }
        self.grab = None;
    }

    /// Qué tirador toma un clic en la tira: el más cercano si está a mano.
    fn strip_grab(&self, x: Pixels) -> Grab {
        let b = self.rail.get();
        let inset = 7. * theme::scale();
        let width = (f32::from(b.size.width) - 2. * inset).max(1.);
        let at = |t: f64| f32::from(b.left()) + inset + width * (t / self.dur()) as f32;
        let x = f32::from(x);
        let (da, db) = ((x - at(self.a)).abs(), (x - at(self.b)).abs());
        let reach = 16. * theme::scale();
        if da <= reach && da <= db {
            Grab::A
        } else if db <= reach {
            Grab::B
        } else if (x - at(self.t)).abs() <= PLAYHEAD_REACH * theme::scale() {
            // La línea blanca recorre el clip, aunque esté dentro del tramo.
            Grab::Strip
        } else if (at(self.a)..=at(self.b)).contains(&x) {
            Grab::Range {
                from: f64::from((x - f32::from(b.left()) - inset) / width) * self.dur(),
                a: self.a,
                b: self.b,
            }
        } else {
            Grab::Strip
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "space" => self.toggle_play(cx),
            "f" => self.toggle_full(window, cx),
            "r" => self.toggle_trim(cx),
            "e" => {
                self.sound.play(None);
                cx.emit(ViewerEvent::Editor(self.entry.path.clone()));
            }
            "i" if self.trimming => self.mark_a(cx),
            "o" if self.trimming => self.mark_b(cx),
            // En el recorte las flechas recorren el video; fuera de él, hace falta Mayús.
            "left" if self.trimming || mods.shift => {
                self.t = (self.t - 5.).max(0.);
                cx.notify();
            }
            "right" if self.trimming || mods.shift => {
                self.t = (self.t + 5.).min(self.dur());
                cx.notify();
            }
            // Con la tecla sostenida se abriría un video tras otro.
            key @ ("left" | "right") => {
                if !event.is_held {
                    self.step(key == "right", cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tracks_open {
            self.tracks_open = false;
        } else if self.full {
            self.toggle_full(window, cx);
            return;
        } else if self.trimming {
            self.trimming = false;
        } else {
            self.close(cx);
            return;
        }
        cx.notify();
    }

    // ---------- dibujo ----------

    fn track_rows(&self, th: &Theme, compact: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let clip = &self.source;
        let mix = clip.tracks.len() == 1 && clip.tracks[0].is_mix;
        clip.tracks
            .iter()
            .enumerate()
            .map(|(i, track)| {
                let on = !self.muted[i];
                let (ic, name, sub) = if mix || track.is_mix {
                    (
                        "wave",
                        tr!("Mezcla", "Mix").to_string(),
                        tr!(
                            "Juego, Discord y micrófono juntos",
                            "Game, Discord, and microphone together"
                        ),
                    )
                } else {
                    match track.kind {
                        TrackKind::Game => {
                            let name = track_name(track, &self.entry.game);
                            let (icon, sub) = if crate::clip_folder::is_launcher(&name) {
                                ("sound", tr!("Audio del launcher", "Launcher audio"))
                            } else if crate::clip_folder::is_desktop_app(&name) {
                                ("sound", tr!("Audio de la aplicación", "App audio"))
                            } else {
                                ("game", tr!("Audio del juego", "Game audio"))
                            };
                            (icon, name, sub)
                        }
                        TrackKind::Discord => (
                            "discord",
                            "Discord".into(),
                            tr!("Chat de voz", "Voice chat"),
                        ),
                        TrackKind::Spotify => ("spotify", "Spotify".into(), tr!("Música", "Music")),
                        TrackKind::Mic => (
                            "mic",
                            tr!("Micrófono", "Microphone").into(),
                            tr!("Tu voz", "Your voice"),
                        ),
                    }
                };
                let label = div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(if compact {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::SEMIBOLD
                            })
                            .text_color(if on { th.text } else { th.muted })
                            .child(name),
                    )
                    .when(!compact, |d| {
                        d.child(div().text_size(px(11.)).text_color(th.muted).child(sub))
                    });
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(if compact { 8. } else { 10. }))
                    .px(px(if compact { 0. } else { 4. }))
                    .child(icon(
                        ic,
                        if compact { 17. } else { 18. },
                        if on { th.secondary } else { th.faint },
                    ))
                    .child(label)
                    .child(
                        track_switch(th, ("viewer-track", i + usize::from(compact) * 100), on)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.muted[i] = !this.muted[i];
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn controls(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let dur = self.dur();
        let played = (self.t / dur).clamp(0., 1.) as f32;
        let (pa, pb) = ((self.a / dur) as f32, (self.b / dur) as f32);
        let bar = div()
            .id("viewer-bar")
            .relative()
            .flex_1()
            .min_w(px(120.))
            .h(px(28.))
            .cursor_pointer()
            .child(measure(&self.bar))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(12.))
                    .h(px(4.))
                    .rounded(px(4.))
                    .bg(th.ink(0.10)),
            )
            .when(self.trimming, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .h(px(8.))
                        .rounded(px(4.))
                        .left(relative(pa))
                        .w(relative(pb - pa))
                        .bg(hexa(theme::ACCENT, 0.45)),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.))
                    .h(px(4.))
                    .rounded(px(4.))
                    .w(relative(played))
                    .bg(th.text),
            )
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left(relative(played))
                    .ml(px(-8.))
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(th.text),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.grab = Some(Grab::Seek);
                    this.drag_to(Grab::Seek, ev.position.x);
                    cx.notify();
                }),
            );
        let tracks = &self.source.tracks;
        let live = self.muted.iter().filter(|m| !**m).count();
        let mix = tracks.len() == 1 && tracks[0].is_mix;
        let tracks_label = if tracks.is_empty() {
            tr!("Sin audio", "No audio").to_string()
        } else if mix {
            if live > 0 {
                tr!("Mezcla", "Mix")
            } else {
                tr!("Silenciado", "Muted")
            }
            .to_string()
        } else {
            trf!("{live} de {} pistas", "{live} of {} tracks", tracks.len())
        };
        let tracks_open = self.tracks_open && !self.trimming;
        let mut tracks_button = div().relative().flex_none().child(
            ghost(th, "viewer-tracks")
                .h(px(40.))
                .px(px(12.))
                .rounded(px(12.))
                .child(icon(
                    if live == 0 { "mute" } else { "sound" },
                    16.,
                    th.secondary,
                ))
                .child(tracks_label)
                .when(!tracks.is_empty(), |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.tracks_open = !this.tracks_open;
                        cx.notify();
                    }))
                }),
        );
        if tracks_open {
            let rows = self.track_rows(th, false, cx);
            tracks_button = tracks_button.child(
                deferred(
                    div()
                        .id("viewer-tracks-pop")
                        .occlude()
                        .absolute()
                        .right_0()
                        .bottom(px(52.))
                        .w(px(320.))
                        .p(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .rounded(px(18.))
                        .bg(th.menu)
                        .border_1()
                        .border_color(th.ghost_border)
                        .shadow_lg()
                        .child(
                            widgets::mono_text(tr!("PISTAS DE AUDIO", "AUDIO TRACKS"), 11., th.muted)
                                .font_weight(FontWeight::MEDIUM)
                                .px(px(4.))
                                .pb(px(8.)),
                        )
                        .children(rows)
                        .when(mix, |d| {
                            d.child(
                                div()
                                    .mt(px(6.))
                                    .mx(px(4.))
                                    .pt(px(14.))
                                    .border_t_1()
                                    .border_color(th.line)
                                    .text_size(px(12.))
                                    .line_height(relative(1.5))
                                    .text_color(th.muted)
                                    .child(tr!("Este clip se grabó en una sola pista. Para silenciar el juego, Discord o el micrófono por separado, graba con Varias pistas en Clips.", "This clip was recorded on a single track. To mute the game, Discord, or your microphone separately, record with Multiple tracks in Clips.")),
                            )
                        })
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.tracks_open = false;
                            cx.notify();
                        })),
                )
                .with_priority(3),
            );
        }
        let trim_on = self.trimming;
        let accent_text = th.accent_text;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("viewer-play")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(px(40.))
                    .h(px(40.))
                    .rounded(px(12.))
                    .bg(th.chip_on)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .child(icon(
                        if self.playing { "pause" } else { "play" },
                        17.,
                        th.chip_on_text,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .min_w(px(128.))
                    .font_family(theme::mono())
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_color(th.text)
                            .child(library::clock_tenths(self.t)),
                    )
                    .child(
                        div()
                            .text_color(th.secondary)
                            .child(format!(" / {}", library::clock(dur))),
                    ),
            )
            .child(bar)
            .child(tracks_button)
            .child(
                ghost(th, "viewer-trim")
                    .h(px(40.))
                    .pl(px(12.))
                    .pr(px(14.))
                    .rounded(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(trim_on, |d| {
                        d.border_color(th.accent)
                            .bg(hexa(theme::ACCENT, 0.12))
                            .text_color(accent_text)
                    })
                    .child(icon(
                        "scissors",
                        16.,
                        if trim_on {
                            th.accent_text
                        } else {
                            th.secondary
                        },
                    ))
                    .child(tr!("Recorte rápido", "Quick trim"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_trim(cx))),
            )
            .child(
                ghost(th, "viewer-full")
                    .w(px(40.))
                    .h(px(40.))
                    .px(px(0.))
                    .justify_center()
                    .rounded(px(12.))
                    .child(icon(
                        if self.full { "full_off" } else { "full_on" },
                        17.,
                        th.secondary,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_full(window, cx))),
            )
    }

    fn trim_panel(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let dur = self.dur();
        let rail = self.rail.get();
        let inset = 7. * theme::scale();
        let width = (f32::from(rail.size.width) - 2. * inset).max(0.);
        let at = |t: f64| gpui::px(inset + width * (t / dur) as f32);
        let (xa, xb, xt) = (at(self.a), at(self.b), at(self.t));
        let mut frames = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .gap(gpui::px(2.));
        for image in &self.strip {
            frames = frames.child(div().relative().flex_1().h_full().bg(hex(0x0D0D0D)).child({
                let image = image.clone();
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Some(image) = image {
                            let _ = window.paint_image(bounds, Corners::default(), image, 0, false);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            }));
        }
        let dim = hexa(0x050505, 0.72);
        let handle = |x: Pixels| {
            div()
                .absolute()
                .top_0()
                .left(x - gpui::px(inset))
                .w(px(14.))
                .h_full()
                .rounded(px(5.))
                .cursor(CursorStyle::ResizeLeftRight)
                .bg(th.accent)
                .border(gpui::px(2.))
                .border_color(hexa(0x0A0A0A, 0.55))
        };
        let strip = div()
            .id("viewer-strip")
            .relative()
            .h(px(64.))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(hex(0x050505))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(measure(&self.rail))
            .child(frames)
            .child(div().absolute().top_0().bottom_0().left_0().w(xa).bg(dim))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .left(xb)
                    .bg(dim),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(xa)
                    .w((xb - xa).max(gpui::px(0.)))
                    // En Windows, gpui solo trae la mano de enlace; las de agarre salen como flecha.
                    .cursor(CursorStyle::PointingHand)
                    .border_t(gpui::px(2.))
                    .border_b(gpui::px(2.))
                    .border_color(th.accent),
            )
            .child(
                // Zona de agarre más ancha que la línea: se toma sin apuntar al píxel.
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(xt)
                    .ml(px(-PLAYHEAD_REACH))
                    .w(px(2. * PLAYHEAD_REACH))
                    .flex()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .child(div().h_full().w(gpui::px(2.)).bg(hex(0xF2F2EF))),
            )
            .child(handle(xa))
            .child(handle(xb))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    let grab = this.strip_grab(ev.position.x);
                    this.grab = Some(grab);
                    this.drag_to(grab, ev.position.x);
                    cx.notify();
                }),
            );
        let mark = |id: &'static str, label: &'static str, time: String, key: &'static str| {
            ghost(th, id)
                .h(px(36.))
                .pl(px(12.))
                .pr(px(8.))
                .gap(px(10.))
                .rounded(px(11.))
                .font_weight(FontWeight::NORMAL)
                .child(label)
                .child(widgets::mono_text(time, 12., th.text))
                .child(keycap(th, key))
        };
        let names: Vec<String> = self
            .source
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| self.muted[*i])
            .map(|(_, t)| match t.kind {
                _ if t.is_mix => "audio".to_string(),
                TrackKind::Game => track_name(t, &self.entry.game),
                TrackKind::Discord => "Discord".into(),
                TrackKind::Spotify => "Spotify".into(),
                TrackKind::Mic => tr!("Micrófono", "Microphone").into(),
            })
            .collect();
        let all_muted = !self.muted.is_empty() && names.len() == self.muted.len();
        let hint = if let Some(error) = &self.error {
            error.clone()
        } else if names.is_empty() {
            tr!(
                "Se guarda como un clip nuevo junto al original.",
                "Saves as a new clip next to the original."
            )
            .to_string()
        } else if all_muted {
            tr!(
                "Se guarda como un clip nuevo junto al original, sin audio.",
                "Saves as a new clip next to the original, without audio."
            )
            .to_string()
        } else {
            trf!(
                "Se guarda como un clip nuevo junto al original, sin {}.",
                "Saves as a new clip next to the original, without {}.",
                names.join(tr!(" ni ", " or "))
            )
        };
        let tracks = self.track_rows(th, true, cx);
        let mix = self.source.tracks.len() == 1 && self.source.tracks[0].is_mix;
        let saving = self.saving;
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(18.))
            .p(px(22.))
            .rounded(px(20.))
            .bg(th.field)
            .border_1()
            .border_color(th.card_border)
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        widgets::mono_text(tr!("RECORTE RÁPIDO", "QUICK TRIM"), 11., th.muted)
                                            .font_weight(FontWeight::MEDIUM),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(6.))
                                            .font_family(theme::mono())
                                            .text_size(px(12.))
                                            .text_color(th.secondary)
                                            .child(tr!("Duración", "Length"))
                                            .child(
                                                div()
                                                    .text_color(th.accent_text)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(library::clock_tenths(self.b - self.a)),
                                            ),
                                    ),
                            )
                            .child(strip)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        mark(
                                            "viewer-in",
                                            tr!("Inicio", "Start"),
                                            library::clock_tenths(self.a),
                                            "I",
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| this.mark_a(cx))),
                                    )
                                    .child(
                                        mark(
                                            "viewer-out",
                                            tr!("Fin", "End"),
                                            library::clock_tenths(self.b),
                                            "O",
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| this.mark_b(cx))),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(th.muted)
                                            .child(tr!("I y O marcan en el cabezal", "I and O mark at the playhead")),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(300.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                widgets::mono_text(tr!("PISTAS DE AUDIO", "AUDIO TRACKS"), 11., th.muted)
                                    .font_weight(FontWeight::MEDIUM)
                                    .pb(px(6.)),
                            )
                            .when(self.source.tracks.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(th.muted)
                                        .child(tr!("Este clip no tiene audio.", "This clip has no audio.")),
                                )
                            })
                            .children(tracks)
                            .when(mix, |d| {
                                d.child(
                                    div()
                                        .mt(px(4.))
                                        .text_size(px(12.))
                                        .line_height(relative(1.5))
                                        .text_color(th.muted)
                                        .child(
                                            tr!("Grabado en una sola pista: se silencia todo o nada.", "Recorded on a single track: mute everything or nothing."),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(18.))
                    .border_t_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .text_size(px(12.))
                            .text_color(if self.error.is_some() {
                                th.warn_text
                            } else {
                                th.muted
                            })
                            .child(hint),
                    )
                    .child(
                        ghost(th, "viewer-trim-cancel")
                            .h(px(42.))
                            .px(px(16.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .child(tr!("Cancelar", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(cancel) = this.cancel.take() {
                                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                                    this.saving = None;
                                }
                                this.trimming = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        ghost(th, "viewer-save-in")
                            .gap(px(8.))
                            .h(px(42.))
                            .px(px(16.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .when(saving.is_some(), |d| d.opacity(0.5))
                            .child(icon("folder", 16., th.secondary))
                            .child(tr!("Guardar en…", "Save to…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_elsewhere(window);
                                cx.notify();
                            })),
                    )
                    .child(
                        ghost(th, "viewer-discord")
                            .gap(px(8.))
                            .h(px(42.))
                            .px(px(16.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .when(saving.is_some(), |d| d.opacity(0.5))
                            .child(icon("discord", 16., th.secondary))
                            .child(tr!("Copiar para Discord", "Copy for Discord"))
                            .on_click(cx.listener(|this, _, _, cx| this.copy_for_discord(cx))),
                    )
                    .child(
                        cta(th, "viewer-save")
                            .gap(px(10.))
                            .h(px(42.))
                            .px(px(18.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .when(saving.is_some(), |d| d.opacity(0.7))
                            .child(icon("save", 16., th.on_accent))
                            .child(match saving {
                                Some(p) => trf!("Guardando… {} %", "Saving… {}%", (p * 100.).round() as u32),
                                None => tr!("Guardar recorte", "Save trim").to_string(),
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save();
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.next_frame(window, cx);
        for image in self.trash.drain(..) {
            let _ = window.drop_image(image);
        }
        self.scale = window.scale_factor();
        let th = self.th();
        let entry = self.entry.clone();
        let r = self.source.recorded;
        let aspect = r.w as f32 / r.h.max(1) as f32;
        let full = self.full;
        let trim = self.trimming;
        let view = window.viewport_size();
        // En el recorte el video cede alto para que el panel quepa entero.
        let trim_h = (f32::from(view.height) - f32::from(px(46. + 40. + 42. + 54. + 40. + 330.)))
            .clamp(f32::from(px(120.)), f32::from(px(288.)));
        // El diálogo crece con la ventana hasta donde el video entra entero.
        let dialog_w = if trim {
            px(1060.)
        } else {
            let room = f32::from(view.height) - f32::from(px(46. + 40. + 42. + 36. + 44. + 60.));
            px(940.).max(gpui::px(room * aspect).min(view.width * 0.86) + px(46.))
        };
        let near = self.near;
        let can_step = self.can_step();
        let steps = (near.back || near.ahead) && !trim;
        let side = px(if steps { STEP_SIDE } else { 20. });
        // Tamaño del video dentro del espacio que le toca.
        let stage = self.stage.get().size;
        let sw = if full {
            f32::from(stage.width)
        } else {
            inner_width(dialog_w, view.width, side)
        }
        .max(1.);
        let (vw, vh) = if full {
            let sh = f32::from(stage.height).max(1.);
            let w = sw.min(sh * aspect);
            (w, w / aspect)
        } else if trim {
            // El escenario puede encogerse si el panel no cabe; el video sigue su alto real.
            let measured = f32::from(stage.height);
            let h = if measured >= 1. {
                trim_h.min(measured)
            } else {
                trim_h
            };
            let w = sw.min(h * aspect);
            (w, w / aspect)
        } else {
            let room = (f32::from(view.height) - f32::from(px(46. + 40. + 42. + 36. + 44. + 40.)))
                .max(160.);
            let w = sw.min(room * aspect);
            (w, w / aspect)
        };
        let image = self
            .shown
            .as_ref()
            .map(|(_, i)| i.clone())
            .or_else(|| self.poster.clone());
        let silent = !self.muted.is_empty() && self.muted.iter().all(|m| *m);
        let video_area = self.video.clone();
        let video = div()
            .id("viewer-video")
            .relative()
            .flex_none()
            .w(gpui::px(vw))
            .h(gpui::px(vh))
            .rounded(px(if full { 14. } else { 16. }))
            .overflow_hidden()
            .bg(hex(0x050505))
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, _| video_area.set(bounds),
                    move |bounds, _, window, _| {
                        if let Some(image) = image {
                            let _ = window.paint_image(
                                bounds,
                                Corners::all(px(if full { 14. } else { 16. })),
                                image,
                                0,
                                false,
                            );
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when_some(self.failed, |d, why| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .px(px(24.))
                        .text_center()
                        .bg(hex(0x050505))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex(0xF2F2EF))
                                .child(tr!(
                                    "No se pudo reproducir este clip",
                                    "Couldn't play this clip"
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(hexa(0xF2F2EF, 0.66))
                                .child(why.get()),
                        ),
                )
            })
            .when(!self.playing && self.failed.is_none(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(68.))
                                .h(px(68.))
                                .rounded_full()
                                .bg(hexa(0x080808, 0.72))
                                .border_1()
                                .border_color(hexa(0xFAFAF7, 0.16))
                                .child(icon("play", 26., hex(0xF2F2EF))),
                        ),
                )
            })
            .when(silent, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(14.))
                        .right(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .bg(hexa(0x080808, 0.74))
                        .border_1()
                        .border_color(hexa(0xFAFAF7, 0.10))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex(0xF2F2EF))
                        .child(icon("mute", 13., hex(0xF2F2EF)))
                        .child(tr!("Sin audio", "No audio")),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx)));
        let stage_area = self.stage.clone();
        let stage = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if stage_area.get().size != bounds.size {
                            stage_area.set(bounds);
                            widgets::redraw_measured(window);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .map(|d| {
                if full {
                    d.flex_1().min_h(px(0.))
                } else if trim {
                    // Cede alto antes que el panel: el pie con Guardar debe quedar dentro.
                    d.flex_shrink().min_h(px(0.)).h(gpui::px(trim_h))
                } else {
                    d.flex_none().h(gpui::px(vh))
                }
            })
            .child(video);
        let meta = format!(
            "{} · {}p · {} FPS · {} · {}",
            library::when_label(entry.when, self.today),
            r.short(),
            r.fps,
            library::size(entry.bytes),
            match self.source.tracks.len() {
                0 => tr!("sin audio", "no audio").to_string(),
                1 => tr!("audio en una pista", "audio on one track").to_string(),
                n => trf!("audio en {n} pistas", "audio on {n} tracks"),
            }
        );
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(12.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.game.clone()),
                            )
                            .child(
                                widgets::mono_text(entry.file.clone(), 11., th.muted)
                                    .min_w(px(0.))
                                    .truncate()
                                    .pb(px(2.)),
                            ),
                    )
                    .child(widgets::mono_text(meta, 11., th.muted).truncate()),
            )
            .child(
                ghost(&th, "viewer-editor")
                    .h(px(38.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .gap(px(10.))
                    .rounded(px(12.))
                    .child(icon("scissors", 15., th.secondary))
                    .child(tr!("Abrir en el editor", "Open in editor"))
                    .child(keycap(&th, "E"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sound.play(None);
                        cx.emit(ViewerEvent::Editor(this.entry.path.clone()));
                    })),
            )
            .child(div().w(px(1.)).h(px(22.)).bg(th.ink(0.08)))
            .child(
                ghost(&th, "viewer-close")
                    .w(px(38.))
                    .h(px(38.))
                    .px(px(0.))
                    .justify_center()
                    .rounded(px(12.))
                    .child(icon("x", 15., th.secondary))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let controls = self.controls(&th, cx);
        let panel = trim.then(|| self.trim_panel(&th, cx));
        let stepped = self.stepped;
        let dialog = div()
            .id("viewer")
            .track_focus(&self.focus)
            .key_context("CutViewer")
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_key_down(cx.listener(Self::key))
            // occlude() oculta el fondo al puntero: el arrastre dentro del diálogo se oye aquí.
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drag_end))
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .gap(px(18.))
            .bg(th.dialog())
            .map(|d| {
                if full {
                    d.size_full().pt(px(20.)).px(px(24.)).pb(px(22.))
                } else {
                    d.w_full()
                        .max_w(dialog_w)
                        .max_h_full()
                        .pt(px(20.))
                        .px(px(22.))
                        .pb(px(22.))
                        .rounded(px(26.))
                        .border_1()
                        .border_color(th.ghost_border)
                        .shadow_lg()
                }
            })
            .child(header)
            .child(stage)
            .child(controls)
            .children(panel);
        div()
            .id("viewer-scrim")
            // Lo que queda detrás no recibe clics, ruedas ni el paso del mouse.
            .occlude()
            .size_full()
            // La barra de título de Cut queda encima; el reproductor empieza debajo.
            .pt(px(46.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(th.text)
            .font_family(theme::sans())
            .text_size(px(16.))
            .bg(if full { hex(0x050505) } else { th.modal_scrim })
            .when(!full, |d| d.px(side).pb(px(20.)).pt(px(46. + 20.)))
            // Fuera del diálogo: el arrastre sigue aunque el puntero salga de él.
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drag_end))
            .child(dialog.with_animation(
                "viewer-in",
                Animation::new(Duration::from_millis(450)),
                move |el, d| {
                    let k = if stepped { 1. } else { widgets::ease_out(d) };
                    el.opacity(k).mt(px(16. * (1. - k)))
                },
            ))
            .when(steps, |d| {
                let back = step_button(&th, "viewer-back", "chevl", near.back && can_step)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx)));
                let ahead = step_button(&th, "viewer-ahead", "chevr", near.ahead && can_step)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx)));
                d.child(step_side(false, back))
                    .child(step_side(true, ahead))
            })
    }
}

/// Nombre de una pista de juego: el del programa grabado, o el juego del clip.
fn track_name(track: &crate::editor::clip::AudioTrack, game: &str) -> String {
    let name = track.name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("juego") || name.eq_ignore_ascii_case("game") {
        game.to_string()
    } else {
        name.to_string()
    }
}
