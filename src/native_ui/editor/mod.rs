//! Cut Editor's window: its own process, drawn with the same theme as Cut.
mod dialogs;
pub(crate) mod field;
mod header;
mod inspector;
mod panels;
mod parts;
mod preview;
mod smooth;
mod strip;

use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime},
};

use gpui::{prelude::*, *};
use raw_window_handle::HasWindowHandle;

use super::{
    assets, fonts,
    theme::{self, Theme, px},
};
use crate::{
    editor::{
        clip::{self, Clip, Kind},
        draft::{self, Draft},
        export, items,
        job::{self, Event},
        model::{self, Doc, Edit, Framing, Lane, Preset, Sel, Settings, Side},
        overlay::Show,
        player::{Play, Screen, Shot, Sound, Thumbs},
        shell,
    },
    replay::Result,
};
use field::Field;
use smooth::{Glide, Pane};

pub const ARG: &str = "--editor";
/// Clips que ofrece el menú.
const RECENT: usize = 3;

pub fn launch(light: bool, directory: &Path) -> Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg(ARG)
        .arg(if light { "light" } else { "dark" })
        .arg(directory)
        .spawn()?;
    Ok(())
}

/// Abre Cut Editor con un clip ya cargado.
pub fn launch_clip(light: bool, directory: &Path, clip: &Path) -> Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg(ARG)
        .arg(if light { "light" } else { "dark" })
        .arg(directory)
        .arg(clip)
        .spawn()?;
    Ok(())
}

pub fn run(light: bool, directory: PathBuf, initial: Option<PathBuf>) -> Result<()> {
    let presence = shell::Presence::open()?;
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            fonts::register(cx);
            field::bind(cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1600.), px(960.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1120.), px(800.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Cut Editor".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let editor =
                        cx.new(|cx| Editor::new(light, directory, initial, presence, window, cx));
                    let closing = editor.clone();
                    window.on_window_should_close(cx, move |_, cx| {
                        closing.update(cx, |editor, cx| editor.may_close(cx))
                    });
                    editor
                },
            );
            match opened {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    shell::error(None, &error.to_string());
                    cx.quit();
                }
            }
        });
    Ok(())
}

pub(super) struct Recent {
    clip: Arc<Clip>,
    modified: Option<SystemTime>,
}

/// The clip being edited.
pub(super) struct Open {
    clip: Arc<Clip>,
    doc: Doc,
    framing: Framing,
    clean_framing: Framing,
    settings: Settings,
    /// Files added to the edit; their place is the `media` of each fragment.
    sources: Vec<Arc<Clip>>,
    /// Cuáles se añadieron solo por su audio.
    only_audio: Vec<bool>,
    /// Lo último que se guardó de esta edición.
    saved: Option<(Edit, Framing, Settings)>,
    peaks: HashMap<(Option<usize>, usize), Vec<f32>>,
    /// The edit before the drag in progress.
    gesture: Option<Edit>,
}

impl Open {
    fn media(&self, id: Option<usize>) -> &Clip {
        clip::media(&self.clip, &self.sources, id).unwrap_or(&self.clip)
    }

    /// Fragment of the video seen at `t`; the last one includes its end.
    fn video_at(&self, t: f64) -> Option<usize> {
        let video = &self.doc.edit.video;
        self.doc.edit.video_at(t).or_else(|| {
            video
                .last()
                .filter(|last| t == last.until())
                .map(|_| video.len() - 1)
        })
    }

    fn medium(&self, t: f64) -> &Clip {
        self.video_at(t)
            .map_or(&*self.clip, |i| self.media(self.doc.edit.video[i].media))
    }

    /// Algún clip del montaje trae las teclas de la partida.
    fn has_keys(&self) -> bool {
        let video = &self.doc.edit.video;
        video
            .iter()
            .any(|seg| !self.media(seg.media).presses.is_empty())
    }

    fn kind(&self, lane: usize) -> Kind {
        clip::audio_source(&self.clip, &self.sources, lane, &self.doc.edit.tracks[lane])
            .map_or(Kind::Game, |(_, track)| track.kind)
    }

    fn framing_key(&self) -> Option<Framing> {
        self.framing.changed().then_some(self.framing)
    }

    fn dirty(&self) -> bool {
        self.doc.dirty()
            || self.framing_key() != self.clean_framing.changed().then_some(self.clean_framing)
    }

    fn changes(&self) -> Vec<String> {
        let mut list = self.doc.changes();
        if self.framing.changed() {
            list.push(trf!(
                "Proporción {}",
                "Aspect ratio {}",
                model::RATIOS[self.framing.ratio].key
            ));
        }
        if self.doc.edit.fade_in > 0. || self.doc.edit.fade_out > 0. {
            list.push(tr!("Fundido de video", "Video fade").into());
        }
        list.truncate(4);
        list
    }

    fn size(&self) -> (u32, u32) {
        (self.clip.recorded.w, self.clip.recorded.h)
    }

    fn out_dims(&self) -> String {
        let short = self
            .settings
            .effective(self.clip.recorded, self.doc.edit.total())
            .h;
        let (w, h) = self.framing.dims(short, self.size());
        format!("{w} × {h}")
    }

    /// Guarda la edición si cambió desde la última vez.
    fn keep(&mut self) -> Result<()> {
        // A mitad de un arrastre se guarda lo que había antes.
        let edit = self.gesture.as_ref().unwrap_or(&self.doc.edit);
        let same = |(saved, framing, settings): &(Edit, Framing, Settings)| {
            saved == edit && *framing == self.framing && *settings == self.settings
        };
        if self.saved.as_ref().is_some_and(same) {
            return Ok(());
        }
        let bare = self.doc.untouched() && !self.framing.changed();
        let paths = self.sources.iter().map(|source| source.path.clone());
        let draft = (!bare).then(|| Draft {
            edit: edit.clone(),
            framing: self.framing,
            settings: self.settings,
            sources: paths.zip(self.only_audio.iter().copied()).collect(),
        });
        draft::save(&self.clip.path, draft)?;
        self.saved = Some((edit.clone(), self.framing, self.settings));
        Ok(())
    }

    fn request(&self, name: String) -> export::Request {
        export::Request {
            edit: self.doc.edit.clone(),
            framing: self.framing,
            settings: self.settings,
            name,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Cut,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Clips,
    Keys,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Edge(Side),
    Scrub,
    Pan,
    /// Barra de tiempo de la pantalla completa.
    Seek,
    Volume,
    Crop {
        from: Point<Pixels>,
        pan: (f64, f64),
    },
    /// Un texto o un zoom a lo largo de su pista: dónde se tomó y dónde estaba.
    Item {
        from: f64,
        span: (f64, f64),
    },
    ItemEdge(Side),
    /// Un texto o el recuadro del zoom sobre la imagen.
    Place {
        from: Point<Pixels>,
        center: (f64, f64),
    },
}

#[derive(Clone)]
pub(super) enum Leave {
    Close,
    Switch(Arc<Clip>),
}

#[derive(Clone)]
pub(super) struct Confirm {
    then: Leave,
    /// An export is running.
    busy: bool,
}

pub(super) enum Status {
    Ready,
    Exporting(f64),
    Done { name: String, details: String },
}

/// Lo que agrega la columna izquierda en el cabezal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Add {
    Text,
    Zoom,
    Slow,
    Freeze,
    Marker,
    /// Muestra o quita el teclado y el mouse.
    Keys,
}

pub(super) struct Context2 {
    t: f64,
    at: Point<Pixels>,
}

/// Where a segmented control's indicator comes from.
#[derive(Clone, Copy)]
pub(super) struct Slide {
    from: usize,
    to: usize,
    generation: usize,
}

pub(super) type Area = Rc<Cell<Bounds<Pixels>>>;

pub(super) struct Editor {
    _presence: shell::Presence,
    hwnd: isize,
    th: Theme,
    focus: FocusHandle,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    folder: PathBuf,
    output: PathBuf,
    recents: Vec<Recent>,
    scanned: Instant,
    open: Option<Open>,
    /// Changes every time a clip is opened: late answers for another one are ignored.
    epoch: u64,
    playing: bool,
    looping: bool,
    sounding: bool,
    speed: f64,
    solo: Option<usize>,
    tool: Tool,
    hover: Option<f64>,
    snap_line: Option<f64>,
    menu: Option<Menu>,
    ctx: Option<Context2>,
    drag: Option<Drag>,
    /// Lo que abarcaba la línea de tiempo al empezar a arrastrar: así no cambia de escala
    /// bajo el mouse.
    held: Option<f64>,
    mouse: Point<Pixels>,
    /// Aviso breve sobre la imagen, y cuándo se mostró.
    notice: Option<(&'static str, Instant)>,
    kept: Instant,
    fullscreen: bool,
    time_field: Option<Entity<Field>>,
    name_field: Entity<Field>,
    text_field: Entity<Field>,
    /// El texto recién agregado espera que se escriba en él.
    write: bool,
    export_open: bool,
    status: Status,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    exporting: Option<(Edit, Framing)>,
    exported: Option<PathBuf>,
    copied: bool,
    confirm: Option<Confirm>,
    after: Option<Leave>,
    /// Leave as soon as the running export stops.
    after_cancel: Option<Leave>,
    copy_key: Option<(Edit, Framing, Settings)>,
    copyable: bool,
    screen: Screen,
    thumbs: Thumbs,
    sound: Sound,
    plan: Option<Play>,
    asked: Option<Shot>,
    shown: Option<(Shot, Arc<RenderImage>)>,
    /// Dónde quedó cada texto de la imagen a la vista.
    boxes: Vec<(f64, f64, f64, f64)>,
    strip: HashMap<(Option<usize>, u64), Option<Arc<RenderImage>>>,
    strip_order: Vec<(Option<usize>, u64)>,
    strip_wanted: Vec<(Option<usize>, u64)>,
    trash: Vec<Arc<RenderImage>>,
    slides: HashMap<SharedString, Slide>,
    frame_area: Area,
    stage_area: Area,
    /// Physical pixels per logical one.
    scale: f64,
    lanes_area: Area,
    view_area: Area,
    pan_area: Area,
    volume_area: Area,
    seek_area: Area,
    scroll_x: f32,
    lanes_scroll: ScrollHandle,
    /// First of the tracks just added, until the list scrolls to it.
    reveal: Option<usize>,
    side_scroll: ScrollHandle,
    sheet_scroll: ScrollHandle,
    glide_x: Glide,
    glide_lanes: Glide,
    glide_side: Glide,
    glide_sheet: Glide,
    last_zoom: f64,
    last_time: f64,
    last_tick: Instant,
    /// Dónde quedó el cabezal en el último refresco.
    left_at: f64,
}

fn images(image: crate::editor::player::Image) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

impl Editor {
    fn new(
        light: bool,
        folder: PathBuf,
        initial: Option<PathBuf>,
        presence: shell::Presence,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hwnd = match window.window_handle().map(|h| h.as_raw()) {
            Ok(raw_window_handle::RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        let focus = cx.focus_handle();
        window.focus(&focus);
        let (tx, rx) = mpsc::channel();
        job::scan(folder.clone(), RECENT, tx.clone());
        if let Some(path) = initial {
            job::open(path, tx.clone());
        }
        let shown = tx.clone();
        let thumb = tx.clone();
        let th = if light { Theme::light() } else { Theme::dark() };
        super::playback_events(cx, |this| this.last_tick, Self::tick);
        let text_field = cx.new(|cx| {
            let mut field = Field::new(String::new(), cx);
            field.light = light;
            field.limit = items::MAX_TEXT;
            field
        });
        cx.observe(&text_field, |this, _, cx| this.typed(cx))
            .detach();
        Self {
            _presence: presence,
            hwnd,
            th,
            focus,
            tx,
            rx,
            output: folder.clone(),
            folder,
            recents: Vec::new(),
            scanned: Instant::now(),
            open: None,
            epoch: 0,
            playing: false,
            looping: true,
            sounding: true,
            speed: 1.,
            solo: None,
            tool: Tool::Select,
            hover: None,
            snap_line: None,
            menu: None,
            ctx: None,
            drag: None,
            held: None,
            mouse: Point::default(),
            notice: None,
            kept: Instant::now(),
            fullscreen: false,
            time_field: None,
            name_field: cx.new(|cx| Field::new(String::new(), cx)),
            text_field,
            write: false,
            export_open: false,
            status: Status::Ready,
            cancel: None,
            exporting: None,
            exported: None,
            copied: false,
            confirm: None,
            after: None,
            after_cancel: None,
            copy_key: None,
            copyable: false,
            screen: Screen::new(move |shot, image| {
                let _ = shown.send(Event::Shown(shot, image.map_err(|e| e.to_string())));
            }),
            thumbs: Thumbs::new(move |shot, image| {
                let _ = thumb.send(Event::Thumb(shot, image.ok()));
            }),
            sound: Sound::new(),
            plan: None,
            asked: None,
            shown: None,
            boxes: Vec::new(),
            strip: HashMap::new(),
            strip_order: Vec::new(),
            strip_wanted: Vec::new(),
            trash: Vec::new(),
            slides: HashMap::new(),
            frame_area: Area::default(),
            stage_area: Area::default(),
            scale: f64::from(window.scale_factor()),
            lanes_area: Area::default(),
            view_area: Area::default(),
            pan_area: Area::default(),
            volume_area: Area::default(),
            seek_area: Area::default(),
            scroll_x: 0.,
            lanes_scroll: ScrollHandle::new(),
            reveal: None,
            side_scroll: ScrollHandle::new(),
            sheet_scroll: ScrollHandle::new(),
            glide_x: Glide::default(),
            glide_lanes: Glide::default(),
            glide_side: Glide::default(),
            glide_sheet: Glide::default(),
            last_zoom: 1.,
            last_time: 0.,
            last_tick: Instant::now(),
            left_at: 0.,
        }
    }

    fn t(&self) -> f64 {
        self.open.as_ref().map_or(0., |o| o.doc.t)
    }

    /// Moment the preview shows: the one under the mouse while skimming the timeline.
    fn preview_t(&self) -> f64 {
        match self.hover {
            Some(t)
                if self.tool == Tool::Select
                    && !self.playing
                    && self.drag.is_none()
                    && self.ctx.is_none() =>
            {
                t
            }
            _ => self.t(),
        }
    }

    fn modal(&self) -> bool {
        self.export_open || self.confirm.is_some()
    }

    fn fail(&self, text: String) {
        job::error(self.hwnd, text);
    }

    // ---------- opening ----------

    fn load(&mut self, clip: Arc<Clip>, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.close_time();
        crate::log_info!(
            "Se abrió {}.mp4: {} s, {}x{} a {} FPS, {} pistas de audio.",
            clip.stem(),
            crate::logs::tenths(clip.dur),
            clip.recorded.w,
            clip.recorded.h,
            clip.recorded.fps,
            clip.tracks.len()
        );
        let names = clip.tracks.iter().map(|t| t.name.clone()).collect();
        self.name_field.update(cx, |field, cx| {
            field.set(format!("{}_{}", clip.stem(), crate::library::CUT.get()), cx);
        });
        self.open = Some(Open {
            doc: Doc::new(clip.dur, f64::from(clip.recorded.fps), names),
            framing: Framing::default(),
            clean_framing: Framing::default(),
            settings: Settings::default(),
            sources: Vec::new(),
            only_audio: Vec::new(),
            saved: Some((
                Edit::fresh(clip.dur, clip.tracks.len()),
                Framing::default(),
                Settings::default(),
            )),
            peaks: HashMap::new(),
            gesture: None,
            clip: clip.clone(),
        });
        job::restore(clip.clone(), self.epoch, self.tx.clone());
        job::peaks(clip, None, self.epoch, self.tx.clone());
        self.playing = false;
        self.solo = None;
        self.menu = None;
        self.ctx = None;
        self.drag = None;
        self.hover = None;
        self.export_open = false;
        self.status = Status::Ready;
        self.confirm = None;
        self.after = None;
        self.scroll_x = 0.;
        for pane in [Pane::Lanes, Pane::Side, Pane::Sheet] {
            self.reset_scroll(pane);
        }
        self.glide_x = Glide::default();
        self.silence();
        self.asked = None;
        if let Some((_, image)) = self.shown.take() {
            self.trash.push(image);
        }
        let old = self.strip.drain().filter_map(|(_, image)| image);
        self.trash.extend(old);
        self.strip_order.clear();
        self.strip_wanted.clear();
        cx.notify();
    }

    fn choose(&mut self, kind: job::Pick, cx: &mut Context<Self>) {
        self.menu = None;
        self.playing = false;
        job::choose(
            self.hwnd,
            self.folder.clone(),
            kind,
            self.epoch,
            self.tx.clone(),
        );
        cx.notify();
    }

    fn rescan(&mut self) {
        if self.scanned.elapsed() >= Duration::from_secs(2) {
            self.scanned = Instant::now();
            job::scan(self.folder.clone(), RECENT, self.tx.clone());
        }
    }

    // ---------- leaving ----------

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.ask_leave(Leave::Close, cx);
        false
    }

    fn ask_leave(&mut self, then: Leave, cx: &mut Context<Self>) {
        let busy = matches!(self.status, Status::Exporting(_));
        // Lo guardado se recupera al volver a abrir el clip: solo se pregunta si no se pudo
        // guardar.
        let lost = !self.keep() && self.open.as_ref().is_some_and(Open::dirty);
        if busy || lost {
            self.menu = None;
            self.ctx = None;
            self.playing = false;
            self.confirm = Some(Confirm { then, busy });
            cx.notify();
        } else {
            self.leave(then, cx);
        }
    }

    /// Guarda la edición abierta; `false` si no se pudo.
    fn keep(&mut self) -> bool {
        self.end_gesture();
        let Some(open) = &mut self.open else {
            return true;
        };
        match open.keep() {
            Ok(()) => true,
            Err(error) => {
                crate::log_warn!("No se pudo guardar la edición: {error}");
                false
            }
        }
    }

    fn leave(&mut self, then: Leave, cx: &mut Context<Self>) {
        self.confirm = None;
        if matches!(self.status, Status::Exporting(_)) {
            self.after_cancel = Some(then);
            self.cancel_export();
            cx.notify();
            return;
        }
        match then {
            Leave::Close => cx.quit(),
            Leave::Switch(clip) => self.load(clip, cx),
        }
    }

    // ---------- events of the threads ----------

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.1);
        self.last_tick = now;
        let mut redraw = false;
        while let Ok(event) = self.rx.try_recv() {
            redraw = true;
            self.receive(event, cx);
        }
        if self
            .notice
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(2500))
        {
            self.notice = None;
            redraw = true;
        }
        if self.drag.is_none() && self.kept.elapsed() > Duration::from_secs(1) {
            self.kept = now;
            if let Some(open) = &mut self.open {
                // Sin espacio o sin permiso se vuelve a intentar, y se avisa al salir.
                let _ = open.keep();
            }
        }
        if self.playing && self.open.is_some() {
            if self.t() != self.left_at {
                // Una edición movió el cabezal: el sonido empieza de nuevo ahí.
                self.silence();
            }
            if !self.behind() {
                // El sonido marca el paso: si la ventana se demoró, la imagen lo alcanza.
                let by = match &self.plan {
                    Some(plan) => (plan.now() - self.t()).max(0.),
                    None => dt * self.speed,
                };
                self.advance(by);
            }
            redraw = true;
        }
        redraw |= self.stretch(dt);
        self.request_picture();
        self.sync_sound();
        self.left_at = self.t();
        if redraw {
            cx.notify();
        }
    }

    fn receive(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Recents(list) => {
                self.recents = list
                    .into_iter()
                    .map(|(clip, modified)| Recent {
                        clip: Arc::new(clip),
                        modified,
                    })
                    .collect();
            }
            Event::Open(clip) => self.ask_leave(Leave::Switch(Arc::new(clip)), cx),
            Event::Imported { clip, epoch, video } => {
                if epoch != self.epoch {
                    return;
                }
                let Some(open) = &mut self.open else { return };
                let clip = Arc::new(clip);
                let id = open.sources.len();
                let title = clip.stem();
                let tracks = clip
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(i, track)| {
                        let name = match (video, track.is_mix) {
                            (true, true) => format!("{} · {title}", clip::MIX.get()),
                            (true, false) => format!("{} · {title}", track.name),
                            (false, _) => track.name.clone(),
                        };
                        (i, name)
                    })
                    .collect();
                let first = open.doc.edit.tracks.len();
                open.sources.push(clip.clone());
                open.only_audio.push(!video);
                open.doc.import(id, clip.dur, video, tracks);
                // Las pistas nuevas quedan a la vista aunque ya haya varias.
                self.reveal = Some(first);
                job::peaks(clip, Some(id), epoch, self.tx.clone());
                self.playing = false;
            }
            Event::Restored {
                epoch,
                draft,
                sources,
            } => self.restore(epoch, *draft, sources),
            Event::Peaks {
                epoch,
                media,
                track,
                values,
            } => {
                if epoch == self.epoch
                    && let Some(open) = &mut self.open
                {
                    open.peaks.entry((media, track)).or_default().extend(values);
                }
            }
            Event::Shown(shot, image) => match image {
                Ok(mut image) => {
                    let boxes = std::mem::take(&mut image.boxes);
                    if self.open.is_some()
                        && let Some(image) = images(image)
                    {
                        self.boxes = boxes;
                        if let Some((_, old)) = self.shown.replace((shot, image)) {
                            self.trash.push(old);
                        }
                    }
                }
                Err(error) => {
                    self.playing = false;
                    crate::log_warn!("No se pudo reproducir el video: {error}");
                    self.fail(trf!(
                        "No se pudo reproducir el video. {error}",
                        "Couldn't play the video. {error}"
                    ));
                }
            },
            Event::Thumb(shot, image) => self.keep_thumb(&shot, image),
            Event::Directory(path) => self.output = path,
            Event::Progress(value) => {
                if let Status::Exporting(at) = &mut self.status {
                    *at = value;
                }
            }
            Event::Exported(result) => self.finish_export(result, cx),
            Event::Color(color) => self.restyle(cx, |text| text.color = color),
            Event::FrameSaved => {
                self.notice = Some((
                    tr!("Fotograma guardado como PNG", "Frame saved as PNG"),
                    Instant::now(),
                ));
            }
            Event::Error(error) => self.fail(error),
        }
    }

    /// Vuelve a la edición guardada del clip, si nadie empezó otra mientras se abría.
    fn restore(&mut self, epoch: u64, draft: Draft, sources: Option<Vec<Clip>>) {
        let Some(open) = &mut self.open else { return };
        if epoch != self.epoch || !open.doc.untouched() || !open.sources.is_empty() {
            return;
        }
        let Some(sources) = sources else {
            self.fail(
                tr!("Tu edición anterior usaba un archivo que ya no está en su carpeta. Devuélvelo a su sitio y abre el clip otra vez para recuperarla; si editas ahora, la reemplazas.", "Your previous edit used a file that's no longer in its folder. Put it back and open the clip again to recover it; if you edit now, you'll replace it.")
                    .into(),
            );
            return;
        };
        open.sources = sources.into_iter().map(Arc::new).collect();
        open.only_audio = draft.sources.iter().map(|source| source.1).collect();
        let lengths = open.sources.iter().map(|source| source.dur);
        open.doc.restore(draft.edit, lengths);
        (open.framing, open.settings) = (draft.framing, draft.settings);
        open.saved = Some((open.doc.edit.clone(), open.framing, open.settings));
        for (id, source) in open.sources.iter().enumerate() {
            job::peaks(source.clone(), Some(id), epoch, self.tx.clone());
        }
        self.notice = Some((
            tr!(
                "Recuperamos tu edición anterior",
                "We restored your previous edit"
            ),
            Instant::now(),
        ));
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.playing = false;
        if let Some(open) = &mut self.open {
            open.framing = Framing::default();
        }
        self.act(cx, Doc::start_over);
    }

    // ---------- playing ----------

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let (a, b) = open.doc.edit.span();
        if !self.playing && (open.doc.t < a || open.doc.t >= b) {
            open.doc.t = a;
        }
        self.playing = !self.playing;
        self.last_tick = Instant::now();
        cx.notify();
    }

    fn advance(&mut self, dt: f64) {
        let Some(open) = &mut self.open else { return };
        let (a, b) = open.doc.edit.span();
        let from = open.doc.t;
        let mut t = from + dt;
        // Al entrar en otro archivo se espera su primer fotograma.
        let media = open
            .doc
            .edit
            .video_at(from)
            .map(|i| open.doc.edit.video[i].media);
        let incoming = open
            .doc
            .edit
            .video
            .iter()
            .find(|s| s.at > from && s.at <= t);
        if let Some(next) = incoming
            && media != Some(next.media)
        {
            t = next.at;
        }
        if t > b {
            if self.looping {
                t = a;
            } else {
                t = b;
                self.playing = false;
            }
        }
        open.doc.t = t;
    }

    /// The picture on screen is too far from the playhead to keep going.
    fn behind(&self) -> bool {
        let Some(wanted) = self.wanted_shot() else {
            return false;
        };
        self.shown.as_ref().is_none_or(|(shot, _)| {
            shot.path != wanted.path || (shot.time - wanted.time).abs() > 0.3
        })
    }

    fn wanted_shot(&self) -> Option<Shot> {
        let open = self.open.as_ref()?;
        let t = self.preview_t();
        let seg = open.doc.edit.video[open.video_at(t)?];
        let medium = open.media(seg.media);
        let last = medium.dur - 0.5 / f64::from(medium.recorded.fps.max(1));
        let (view, size) = self.view(open, medium, t)?;
        Some(Shot {
            path: medium.path.clone(),
            time: medium.frame_time(seg.shown(t).min(last).max(0.)),
            view,
            size,
            texts: if self.adjusting(open) {
                Vec::new()
            } else {
                let mut texts = open.doc.edit.texts_at(t);
                // En pausa los textos se ven quietos: a mitad de su animación no se podrían
                // leer ni tomar.
                if !self.playing {
                    texts.iter_mut().for_each(|text| text.pose = None);
                }
                texts
            },
            keys: open
                .doc
                .edit
                .keys
                .at(medium, seg.shown(t))
                .filter(|_| !self.adjusting(open)),
            soon: self.coming(open, t),
        })
    }

    /// El próximo salto de la reproducción, cuando ya está cerca.
    fn coming(&self, open: &Open, t: f64) -> Option<(PathBuf, f64)> {
        if !self.playing {
            return None;
        }
        let video = &open.doc.edit.video;
        let i = open.video_at(t)?;
        let seg = video[i];
        let next = match video.get(i + 1) {
            Some(next) => next,
            None => video.first().filter(|_| self.looping)?,
        };
        let away = (seg.until() - t) / self.speed;
        let follows = seg.hold.is_none()
            && next.media == seg.media
            && (next.shown(next.at) - seg.end).abs() < 0.05;
        if away > 1.5 || follows {
            return None;
        }
        let medium = open.media(next.media);
        Some((
            medium.path.clone(),
            medium.frame_time(next.shown(next.at).max(0.)),
        ))
    }

    fn request_picture(&mut self) {
        let wanted = self.wanted_shot();
        if wanted != self.asked {
            if let Some(shot) = &wanted {
                self.screen.show(shot.clone());
            }
            self.asked = wanted;
        }
    }

    fn silence(&mut self) {
        if self.plan.take().is_some() {
            self.sound.play(None);
        }
    }

    fn sync_sound(&mut self) {
        let Some(open) = &self.open else { return };
        if !self.playing || !self.sounding || open.doc.edit.tracks.is_empty() || self.behind() {
            self.silence();
            return;
        }
        let current = self.plan.as_ref().is_some_and(|plan| {
            plan.solo == self.solo
                && plan.speed == self.speed
                && plan.edit.pitch == open.doc.edit.pitch
                && plan.edit.tracks == open.doc.edit.tracks
                && plan.edit.span() == open.doc.edit.span()
                && (plan.now() - open.doc.t).abs() < 0.18
        });
        if !current {
            let plan = Play {
                clip: open.clip.clone(),
                sources: open.sources.clone(),
                edit: open.doc.edit.clone(),
                solo: self.solo,
                at: open.doc.t,
                speed: self.speed,
                since: Instant::now(),
            };
            self.sound.play(Some(plan.clone()));
            self.plan = Some(plan);
        }
    }

    fn save_frame(&mut self) {
        let t = self.preview_t();
        let name = self.output.clone();
        if let Some(open) = &self.open {
            job::frame(
                open.clip.clone(),
                open.sources.clone(),
                open.request(String::new()),
                name,
                t,
                self.tx.clone(),
            );
        }
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.fullscreen = !self.fullscreen;
        self.menu = None;
        self.hover = None;
        window.toggle_fullscreen();
        cx.notify();
    }

    // ---------- editing ----------

    /// Change the edit, finishing first a drag left halfway.
    fn act(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Doc)) {
        self.end_gesture();
        if let Some(open) = &mut self.open {
            f(&mut open.doc);
            open.doc.t = open.doc.t.clamp(0., open.doc.duration());
            if self.solo.is_some_and(|i| i >= open.doc.edit.tracks.len()) {
                self.solo = None;
            }
        }
        self.ctx = None;
        cx.notify();
    }

    fn begin_gesture(&mut self) {
        self.end_gesture();
        if let Some(open) = &mut self.open {
            open.gesture = Some(open.doc.edit.clone());
        }
    }

    fn end_gesture(&mut self) {
        if let Some(open) = &mut self.open
            && let Some(original) = open.gesture.take()
        {
            let changed = std::mem::replace(&mut open.doc.edit, original);
            open.doc.change(|edit| *edit = changed);
        }
    }

    fn select(&mut self, sel: Sel, cx: &mut Context<Self>) {
        self.end_gesture();
        if let Some(open) = &mut self.open
            && open.doc.sel != sel
        {
            open.doc.sel = sel;
            self.reset_scroll(Pane::Side);
        }
        self.ctx = None;
        cx.notify();
    }

    /// Selecciona un texto o un zoom y lleva el cabezal adentro para que se vea.
    fn select_item(&mut self, sel: Sel, cx: &mut Context<Self>) {
        self.select(sel, cx);
        self.playing = false;
        if let Some(open) = &mut self.open
            && let Some((at, len)) = open.doc.item_span(sel)
            && !(at..at + len).contains(&open.doc.t)
        {
            open.doc.t = at + (len / 2.).min(0.6);
        }
    }

    fn toggle_keys(&mut self, cx: &mut Context<Self>) {
        self.act(cx, |doc| {
            doc.change(|edit| {
                edit.keys.show = match edit.keys.show {
                    Show::On => Show::Off,
                    _ => Show::On,
                };
            });
        });
    }

    fn add(&mut self, kind: Add, cx: &mut Context<Self>) {
        if kind == Add::Keys {
            self.select(Sel::None, cx);
            self.toggle_keys(cx);
            return;
        }
        self.playing = false;
        self.act(cx, |doc| match kind {
            Add::Text => doc.add_text(),
            Add::Zoom => doc.add_zoom(),
            Add::Slow => doc.add_slow(),
            Add::Freeze => doc.freeze(),
            Add::Marker => doc.toggle_marker(),
            Add::Keys => {}
        });
        self.write = kind == Add::Text;
        if kind != Add::Marker {
            self.reset_scroll(Pane::Side);
        }
    }

    /// Lo escrito en el panel pasa al texto; todo lo tecleado seguido se deshace junto.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let written = self.text_field.read(cx).text().to_owned();
        let Some(open) = &mut self.open else { return };
        let Sel::Text(i) = open.doc.sel else { return };
        if open.doc.edit.texts.get(i).is_none_or(|t| t.text == written) {
            return;
        }
        if open.gesture.is_none() {
            open.gesture = Some(open.doc.edit.clone());
        }
        open.doc.edit.texts[i].text = written;
        cx.notify();
    }

    fn restyle(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut items::Text)) {
        self.act(cx, |doc| {
            if let Sel::Text(i) = doc.sel {
                doc.change(|edit| edit.texts.get_mut(i).map_or((), f));
            }
        });
    }

    fn rezoom(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut items::Zoom)) {
        self.act(cx, |doc| {
            if let Sel::Zoom(i) = doc.sel {
                doc.change(|edit| edit.zooms.get_mut(i).map_or((), f));
            }
        });
    }

    fn seek(&mut self, t: f64, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            open.doc.t = t.clamp(0., open.doc.duration());
        }
        self.playing = false;
        self.ctx = None;
        cx.notify();
    }

    fn step(&mut self, seconds: f64, frames: f64, cx: &mut Context<Self>) {
        self.playing = false;
        self.act(cx, |doc| doc.step(seconds + frames * doc.frame()));
    }

    fn split_here(&mut self, cx: &mut Context<Self>) {
        self.act(cx, |doc| {
            doc.split_here();
        });
    }

    fn trim_here(&mut self, side: Side, cx: &mut Context<Self>) {
        self.playing = false;
        self.act(cx, |doc| doc.trim_here(side));
    }

    fn mark(&mut self, side: Side, cx: &mut Context<Self>) {
        self.act(cx, |doc| {
            if let Sel::Fragment(lane, i) = doc.sel {
                let t = doc.t;
                doc.mark_edge(lane, i, side, t);
            }
        });
    }

    fn close_time(&mut self) {
        self.time_field = None;
    }

    fn edit_time(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.playing = false;
        let text = model::clock(self.t());
        let field = cx.new(|cx| Field::new(text, cx));
        field.update(cx, |field, cx| field.focus_all(window, cx));
        self.time_field = Some(field);
        cx.notify();
    }

    fn commit_time(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.time_field.take()
            && let Some(t) = model::parse_time(field.read(cx).text())
        {
            self.seek(t, cx);
        }
        window.focus(&self.focus);
        cx.notify();
    }

    // ---------- export ----------

    fn open_export(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() || matches!(self.status, Status::Exporting(_)) {
            return;
        }
        self.export_open = true;
        self.reset_scroll(Pane::Sheet);
        self.status = Status::Ready;
        self.playing = false;
        self.menu = None;
        self.ctx = None;
        cx.notify();
    }

    fn close_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Exporting(_)) {
            self.cancel_export();
        } else {
            self.status = Status::Ready;
        }
        self.after = None;
        self.export_open = false;
        window.focus(&self.focus);
        cx.notify();
    }

    fn cancel_export(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        self.end_gesture();
        if self.cancel.is_some() {
            return;
        }
        let Some(open) = &self.open else { return };
        let name = self.name_field.read(cx).text().to_owned();
        self.exporting = Some((open.doc.edit.clone(), open.framing));
        self.copied = false;
        self.cancel = Some(job::export(
            open.clip.clone(),
            open.sources.clone(),
            open.request(name),
            self.output.clone(),
            self.tx.clone(),
        ));
        self.status = Status::Exporting(0.);
        cx.notify();
    }

    fn finish_export(
        &mut self,
        result: std::result::Result<export::Exported, String>,
        cx: &mut Context<Self>,
    ) {
        let cancelled = self
            .cancel
            .take()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
        let exported = self.exporting.take();
        let after = self.after_cancel.take();
        self.confirm = self.confirm.take().filter(|c| !c.busy);
        self.status = Status::Ready;
        match result {
            Ok(done) => {
                if let (Some(open), Some((edit, framing))) = (&mut self.open, exported) {
                    open.doc.mark_exported(&edit);
                    open.clean_framing = framing;
                }
                let bytes = std::fs::metadata(&done.path).map_or(0, |m| m.len());
                let size = model::size_text(bytes as f64 / 1e6);
                self.status = Status::Done {
                    name: done
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    details: format!(
                        "{} × {} · {} FPS · {}",
                        done.width,
                        done.height,
                        done.fps,
                        size.trim_start_matches("≈ ")
                    ),
                };
                self.exported = Some(done.path);
                self.export_open = true;
            }
            Err(error) if !cancelled => self.fail(error),
            Err(_) => {}
        }
        if let Some(then) = after {
            self.leave(then, cx);
        }
    }

    fn probe_copy(&mut self) {
        let Some(open) = &self.open else { return };
        let key = (open.doc.edit.clone(), open.framing, open.settings);
        if self.copy_key.as_ref() != Some(&key) {
            self.copy_key = Some(key);
            self.copyable =
                export::copies(&open.clip, &open.doc.edit, &open.framing, &open.settings);
        }
    }

    fn pick_preset(&mut self, preset: Preset, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            let recorded = open.clip.recorded;
            open.settings
                .pick_preset(preset, &mut open.framing, recorded);
        }
        cx.notify();
    }

    // ---------- keyboard ----------

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.fullscreen && (key == "escape" || (key == "f" && !mods.modified())) {
            self.toggle_fullscreen(window, cx);
            return;
        }
        if let Some(field) = &self.time_field
            && field.read(cx).focused(window)
        {
            match key {
                "enter" => self.commit_time(window, cx),
                "escape" => {
                    self.close_time();
                    window.focus(&self.focus);
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        if self.text_field.read(cx).focused(window) && !self.modal() {
            if key == "enter" || key == "escape" {
                self.end_gesture();
                window.focus(&self.focus);
                cx.notify();
            }
            return;
        }
        if self.menu == Some(Menu::Keys) {
            if key == "escape" || key == "?" {
                self.menu = None;
                cx.notify();
            }
            return;
        }
        if key == "escape" && self.confirm.is_some() {
            self.confirm = None;
            cx.notify();
            return;
        }
        if self.confirm.is_some() {
            return;
        }
        if self.export_open {
            if key == "escape" && !matches!(self.status, Status::Exporting(_)) {
                self.close_export(window, cx);
            }
            return;
        }
        if key == "escape" {
            // Primero se cierra lo que esté abierto; después se suelta la selección.
            let busy = self.menu.take().is_some() | self.ctx.take().is_some();
            if !busy && self.tool == Tool::Select {
                self.select(Sel::None, cx);
            }
            self.tool = Tool::Select;
            cx.notify();
            return;
        }
        if self.open.is_none() {
            return;
        }
        let plays = ["space", "j", "k", "l", "left", "right"].contains(&key);
        if self.fullscreen && (mods.control || !plays) {
            return;
        }
        if mods.alt {
            return;
        }
        if mods.control {
            match key {
                "z" if mods.shift => self.act(cx, Doc::redo),
                "z" => self.act(cx, Doc::undo),
                "y" => self.act(cx, Doc::redo),
                "e" => self.open_export(cx),
                "d" => self.act(cx, Doc::duplicate),
                "left" | "right" => self.act(cx, |doc| doc.move_fragment(key == "right")),
                "k" => self.split_here(cx),
                _ => {}
            }
            return;
        }
        match key {
            "t" | "z" if !event.is_held => {
                // La letra del atajo no debe llegar al campo que se abre.
                cx.stop_propagation();
                let kind = if key == "t" { Add::Text } else { Add::Zoom };
                self.add(kind, cx);
            }
            "h" if !event.is_held => self.add(Add::Freeze, cx),
            "q" => self.trim_here(Side::In, cx),
            "w" => self.trim_here(Side::Out, cx),
            "home" => self.seek(0., cx),
            "end" => {
                let end = self.open.as_ref().map_or(0., |o| o.doc.edit.span().1);
                self.seek(end, cx);
            }
            "?" => self.menu = Some(Menu::Keys),
            "f" => self.toggle_fullscreen(window, cx),
            "space" | "k" if !event.is_held => self.toggle_play(cx),
            "v" => {
                self.tool = Tool::Select;
                self.hover = None;
            }
            "c" => self.tool = Tool::Cut,
            "s" if mods.shift => self.act(cx, |doc| doc.split_all(doc.t)),
            "s" => self.split_here(cx),
            "delete" | "backspace" => self.act(cx, Doc::remove_selected),
            "n" => {
                if let Some(open) = &mut self.open {
                    open.doc.snap = !open.doc.snap;
                }
            }
            "m" => self.act(cx, Doc::toggle_marker),
            "[" | "]" => self.jump(key == "]", cx),
            "j" => self.step(-5., 0., cx),
            "l" => self.step(5., 0., cx),
            "p" => self.save_frame(),
            "+" | "=" => self.act(cx, |doc| doc.zoom_step(true)),
            "-" => self.act(cx, |doc| doc.zoom_step(false)),
            "i" => self.mark(Side::In, cx),
            "o" => self.mark(Side::Out, cx),
            "left" if mods.shift => self.step(-1., 0., cx),
            "left" => self.step(0., -1., cx),
            "right" if mods.shift => self.step(1., 0., cx),
            "right" => self.step(0., 1., cx),
            _ => {}
        }
        cx.notify();
    }

    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut moved = false;
        self.act(cx, |doc| moved = doc.jump_marker(forward));
        if moved {
            self.playing = false;
        }
    }

    // ---------- mouse drags ----------

    /// Guarda la escala de la línea de tiempo mientras dure un arrastre.
    fn hold(&mut self) {
        self.held = self.open.as_ref().map(|o| o.doc.extent());
    }

    fn extent(&self) -> f64 {
        self.held
            .unwrap_or_else(|| self.open.as_ref().map_or(1., |o| o.doc.extent()))
    }

    /// Con un borde arrastrado hasta la orilla, la línea de tiempo se aleja para poder
    /// recuperar más video.
    fn stretch(&mut self, dt: f64) -> bool {
        let Some(Drag::Edge(Side::Out)) = self.drag else {
            return false;
        };
        let (Some(held), Some(open)) = (self.held, &self.open) else {
            return false;
        };
        let most = open.doc.duration().max(open.doc.dur) * 4.2;
        if self.mouse.x < self.view_area.get().right() - px(14.) || held > most {
            return false;
        }
        self.held = Some(held * (1. + dt * 0.7));
        self.drag_edge(Side::Out);
        true
    }

    fn drag_edge(&mut self, side: Side) {
        let t = self.time_at(self.mouse.x);
        let Some(open) = &mut self.open else { return };
        let Sel::Fragment(lane, i) = open.doc.sel else {
            return;
        };
        self.snap_line = match (&open.gesture, lane) {
            (Some(original), Lane::Video) => open.doc.trim(original, i, side, t),
            _ => open.doc.set_edge(lane, i, side, t),
        };
    }

    fn dragging(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.mouse = event.position;
        let Some(drag) = self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drop_drag(cx);
            return;
        }
        let x = event.position.x;
        match drag {
            Drag::Edge(side) => self.drag_edge(side),
            Drag::Item { from, span } => {
                let t = self.time_at(x);
                if let Some(open) = &mut self.open {
                    self.snap_line = open.doc.move_item(open.doc.sel, span, t - from);
                }
            }
            Drag::ItemEdge(side) => {
                let t = self.time_at(x);
                if let Some(open) = &mut self.open {
                    self.snap_line = open.doc.set_item_edge(open.doc.sel, side, t);
                }
            }
            Drag::Place { from, center } => {
                let area = self.frame_area.get().size;
                let to = (
                    center.0 + f64::from((x - from.x) / area.width),
                    center.1 + f64::from((event.position.y - from.y) / area.height),
                );
                if let Some(open) = &mut self.open {
                    match open.doc.sel {
                        Sel::Text(i) => open.doc.edit.texts[i].place(to.0, to.1),
                        Sel::Zoom(i) => open.doc.edit.zooms[i].place(to.0, to.1),
                        _ => {}
                    }
                }
            }
            Drag::Scrub => {
                let t = self.time_at(x);
                self.seek(t, cx);
            }
            Drag::Pan => self.pan_to(x),
            Drag::Volume => self.volume_to(x),
            Drag::Seek => {
                let t = self.seek_time(x);
                self.seek(t, cx);
            }
            Drag::Crop { from, pan } => {
                let area = self.frame_area.get().size;
                if let Some(open) = &mut self.open {
                    let medium = open.medium(open.doc.t).recorded;
                    let (_, _, w, h) = open.framing.crop_box((medium.w, medium.h));
                    let axis = |start: f64, moved: Pixels, whole: Pixels, size: f64| {
                        if size < 1. {
                            (start + f64::from(moved / whole) / (1. - size)).clamp(0., 1.)
                        } else {
                            0.5
                        }
                    };
                    open.framing.pan = (
                        axis(pan.0, x - from.x, area.width, w),
                        axis(pan.1, event.position.y - from.y, area.height, h),
                    );
                }
            }
        }
        cx.notify();
    }

    fn drop_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.end_gesture();
            self.snap_line = None;
            self.held = None;
            cx.notify();
        }
    }

    /// Tiempo bajo el mouse en la barra de la pantalla completa.
    fn seek_time(&self, x: Pixels) -> f64 {
        let area = self.seek_area.get();
        let width = f64::from(area.size.width);
        if width <= 0. {
            return self.t();
        }
        let at = (f64::from(x - area.left()) / width).clamp(0., 1.);
        at * self.open.as_ref().map_or(0., |o| o.doc.duration())
    }

    fn volume_to(&mut self, x: Pixels) {
        let area = self.volume_area.get();
        let at = f64::from((x - area.left()) / area.size.width).clamp(0., 1.);
        let value = (at * 40.).round() as u16 * 5;
        if let Some(open) = &mut self.open
            && let Lane::Audio(i) = open.doc.sel.lane()
            && let Some(track) = open.doc.edit.tracks.get_mut(i)
        {
            track.vol = value;
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.playing {
            cx.on_next_frame(window, |this, _, cx| this.tick(cx));
        }
        for image in self.trash.drain(..) {
            let _ = window.drop_image(image);
        }
        if let Some(field) = &self.time_field
            && !field.read(cx).focused(window)
        {
            self.close_time();
        }
        if self.write {
            self.write = false;
            self.sync_text(cx);
            self.text_field
                .update(cx, |field, cx| field.focus_all(window, cx));
        }
        self.animate_scroll(window);
        let th = self.th;
        let body = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_1()
            .min_h(px(0.))
            .w_full();
        let body = if self.fullscreen {
            body.child(self.preview(cx))
        } else if self.open.is_some() {
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .gap(px(12.))
                    .p(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.))
                            .gap(px(12.))
                            .child(self.rail(cx))
                            .child(self.preview(cx))
                            .child(self.inspector(window, cx)),
                    )
                    .child(self.timeline(cx)),
            )
        } else {
            body.child(self.empty(cx))
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme::hex(if self.fullscreen { 0x050505 } else { th.bg }))
            .text_color(th.text)
            .font_family(theme::sans())
            .text_size(px(16.))
            .line_height(relative(1.3))
            .on_mouse_move(cx.listener(|this, event, _, cx| this.dragging(event, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.drop_drag(cx)),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, _| {
                let path = paths.paths().iter().find(|p| job::is_mp4(p));
                if let Some(path) = path
                    && !this.modal()
                {
                    job::open(path.clone(), this.tx.clone());
                }
            }))
            .when(!self.fullscreen, |d| d.child(self.header(cx)))
            .child(body)
            .when(self.menu == Some(Menu::Keys), |d| {
                d.child(self.keys_dialog(cx))
            })
            .when(self.export_open, |d| d.child(self.export_dialog(cx)))
            .when(self.confirm.is_some(), |d| d.child(self.confirm_dialog(cx)))
    }
}
