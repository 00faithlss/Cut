//! Pestaña Biblioteca: los clips y los pantallazos en cuadrícula o lista, con búsqueda,
//! filtros, selección de varios, papelera con deshacer y los visores flotantes.
use super::{
    Studio, Tab,
    editor::field::Field,
    photo::{PhotoEvent, PhotoViewer},
    theme::{self, Theme, hex, hexa, px},
    viewer::{Handoff, Mode, Near, Viewer, ViewerEvent},
    widgets::{self, cta, ghost, icon},
};
use crate::lang::{Label, text};
use crate::{
    editor::{
        compose::View,
        model::{Edit, Framing},
        player::{Image, Screen, Shot, Thumbs},
    },
    library::{self, Entry, Local, Media},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Tamaño en que se decodifican las miniaturas.
const POSTER: (u32, u32) = (448, 252);
/// Ancho mínimo de una tarjeta y separación de la cuadrícula, en píxeles del diseño.
const CARD_MIN: f32 = 240.;
const WIDE_CARD_MIN: f32 = 280.;
const GAP: f32 = 20.;
/// Miniaturas que se conservan antes de soltar las que no están a la vista.
const MAX_POSTERS: usize = 72;
/// Cuánto ofrece "Deshacer" antes de mandar los archivos a la papelera.
const UNDO: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    All,
    Replays,
    Cuts,
    Photos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Recent,
    Old,
    Long,
    Heavy,
}

const SORTS: [(Sort, Label); 4] = [
    (Sort::Recent, text("Más recientes", "Newest")),
    (Sort::Old, text("Más antiguos", "Oldest")),
    (Sort::Long, text("Más largos", "Longest")),
    (Sort::Heavy, text("Más pesados", "Largest")),
];

#[derive(Clone, PartialEq)]
pub(super) enum Menu {
    Games,
    Sort,
    Clip(PathBuf),
}

enum Msg {
    Poster(PathBuf, Option<Image>),
    Scrub(Box<Shot>, Option<Image>),
}

struct Toast {
    text: String,
    undo: bool,
}

/// Cuánto dura "Copiado" sobre la miniatura.
const COPIED: Duration = Duration::from_secs(4);

/// "Copiar para Discord" de un clip.
struct Job {
    progress: f64,
    /// Tamaño de la copia y cuándo quedó lista.
    done: Option<(u64, Instant)>,
    cancel: Arc<AtomicBool>,
}

/// La última copia pedida, para la tarjeta que la explica.
struct Share {
    clip: PathBuf,
    state: Shared,
}

enum Shared {
    Working,
    /// El archivo copiado y su tamaño.
    Ready(PathBuf, u64),
    Failed(String),
}

impl Job {
    fn text(&self) -> &'static str {
        if self.done.is_some() {
            tr!(
                "Copiado · pégalo en Discord",
                "Copied · paste it in Discord"
            )
        } else if self.progress < 0.08 {
            tr!("Preparando para Discord", "Preparing for Discord")
        } else {
            tr!(
                "Comprimiendo a menos de 20 MB",
                "Compressing to under 20 MB"
            )
        }
    }

    /// Versión que cabe sobre una miniatura angosta.
    fn short_text(&self) -> &'static str {
        if self.done.is_some() {
            tr!("Copiado", "Copied")
        } else {
            tr!("Comprimiendo", "Compressing")
        }
    }

    fn amount(&self) -> String {
        match self.done {
            Some((bytes, _)) => small_size(bytes),
            None => trf!("{} %", "{}%", (self.progress * 100.).round()),
        }
    }

    fn bar(&self, track: Hsla, fill: Hsla) -> Div {
        div()
            .h(px(4.))
            .rounded(px(4.))
            .overflow_hidden()
            .bg(track)
            .child(
                div()
                    .h_full()
                    .w(relative(if self.done.is_some() {
                        1.
                    } else {
                        (self.progress as f32).clamp(0.03, 1.)
                    }))
                    .rounded(px(4.))
                    .bg(fill),
            )
    }
}

enum Step {
    Progress(f64),
    Done(std::result::Result<(PathBuf, u64), String>),
}

/// "9,4 MB".
fn small_size(bytes: u64) -> String {
    crate::lang::decimal(format!("{:.1} MB", bytes as f64 / 1e6))
}

/// Diálogo de renombrar, con su campo de texto.
pub(super) struct Rename {
    path: PathBuf,
    field: Entity<Field>,
    error: Option<String>,
}

/// Posición en el contenido y alto de una fila de la Biblioteca, medidos al dibujarla.
type RowSlot = Rc<Cell<Option<(f32, f32)>>>;

struct Group {
    title: String,
    sub: String,
    items: Vec<Arc<Entry>>,
}

#[derive(PartialEq)]
struct Filters {
    day: i64,
    query: String,
    kind: Kind,
    sort: Sort,
    game: Option<String>,
    only_favorites: bool,
}

struct LibraryView {
    filters: Filters,
    empty: bool,
    total: String,
    favorites: usize,
    groups: Vec<(Group, String)>,
}

pub(super) struct Gallery {
    view: Option<Rc<LibraryView>>,
    posters_dirty: bool,
    entries: Vec<Arc<Entry>>,
    loaded: bool,
    scanning: bool,
    again: bool,
    scanner: Option<mpsc::Sender<(library::Folders, bool)>>,
    folders: library::Folders,
    checked: Instant,
    found_tx: mpsc::Sender<library::Scan>,
    found_rx: mpsc::Receiver<library::Scan>,
    rx: mpsc::Receiver<Msg>,
    thumbs: Thumbs,
    scrub: Screen,
    posters: HashMap<PathBuf, Arc<RenderImage>>,
    /// Miniaturas que faltan en las filas dibujadas, de arriba abajo.
    wanted: Vec<Shot>,
    /// Clips de las filas dibujadas: sus miniaturas no se sueltan.
    drawn: HashSet<PathBuf>,
    /// Lo último que se pidió al hilo de miniaturas.
    asked: HashSet<PathBuf>,
    /// Posición en el contenido y alto de cada fila, por su primer clip. Una fila
    /// lejos de la vista se dibuja como un hueco de ese alto.
    rows: HashMap<PathBuf, RowSlot>,
    /// Columnas, vista de lista y ancho de tarjeta con que se midieron las filas.
    rows_layout: (usize, bool, u32),
    scrubbed: Option<(PathBuf, Arc<RenderImage>)>,
    scrub_asked: Option<(PathBuf, u64)>,
    pub(super) trash: Vec<Arc<RenderImage>>,
    pub(super) search: Entity<Field>,
    kind: Kind,
    sort: Sort,
    game: Option<String>,
    pub(super) menu: Option<Menu>,
    hover: Option<PathBuf>,
    x: f32,
    areas: HashMap<PathBuf, Rc<Cell<Bounds<Pixels>>>>,
    sel: Vec<PathBuf>,
    pub(super) confirm: Option<Vec<PathBuf>>,
    pub(super) rename: Option<Rename>,
    favorites: HashSet<PathBuf>,
    only_favorites: bool,
    jobs: HashMap<PathBuf, Job>,
    share: Option<Share>,
    steps_tx: mpsc::Sender<(PathBuf, Arc<AtomicBool>, Step)>,
    steps_rx: mpsc::Receiver<(PathBuf, Arc<AtomicBool>, Step)>,
    removed: HashSet<PathBuf>,
    pending: Vec<PathBuf>,
    recycling: Vec<std::thread::JoinHandle<()>>,
    toast: Option<Toast>,
    toast_gen: u64,
    width: Rc<Cell<f32>>,
    seen: u64,
    pub(super) viewer: Option<Entity<Viewer>>,
    pub(super) photo: Option<Entity<PhotoViewer>>,
    /// El buscador tiene el foco (se lee en cada dibujo, donde hay ventana).
    pub(super) search_focused: bool,
}

fn picture(image: Image) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// El vecino de `path` en la lista; en los extremos no da la vuelta.
fn beside<'a>(row: &'a [PathBuf], path: &Path, ahead: bool) -> Option<&'a PathBuf> {
    let at = row.iter().position(|p| p == path)?;
    row.get(if ahead { at + 1 } else { at.checked_sub(1)? })
}

/// Si tiene la misma forma que su miniatura.
fn wide(entry: &Entry) -> bool {
    let (w, h) = match &entry.media {
        Media::Clip(clip) => (clip.recorded.w, clip.recorded.h),
        Media::Photo(w, h) => (*w, *h),
    };
    let shape = f64::from(w) / f64::from(h.max(1));
    (shape - f64::from(POSTER.0) / f64::from(POSTER.1)).abs() < 0.01
}

fn file_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

/// "A la papelera: 3 archivos (a.mp4, b.mp4, c.mp4)." con los primeros nombres.
fn note_files(what: &str, paths: &[PathBuf]) {
    const SHOWN: usize = 5;
    let mut names: Vec<_> = paths.iter().take(SHOWN).map(|p| file_name(p)).collect();
    if paths.len() > SHOWN {
        names.push("…".into());
    }
    crate::log_info!(
        "{what}: {} ({}).",
        plural(paths.len(), "archivo", "archivos"),
        names.join(", ")
    );
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Cómo nombrar estos archivos, en singular y en plural: "archivo" si hay de los dos.
fn noun<'a>(entries: impl IntoIterator<Item = &'a Arc<Entry>>) -> (&'static str, &'static str) {
    let (mut clips, mut photos) = (false, false);
    for entry in entries {
        photos |= entry.is_photo();
        clips |= !entry.is_photo();
    }
    match (clips, photos) {
        (true, true) => (tr!("archivo", "file"), tr!("archivos", "files")),
        (false, true) => (
            tr!("pantallazo", "screenshot"),
            tr!("pantallazos", "screenshots"),
        ),
        _ => ("clip", "clips"),
    }
}

/// "12 clips · 3 pantallazos · 1,2 GB".
fn summary(entries: &[Arc<Entry>]) -> String {
    let photos = entries.iter().filter(|e| e.is_photo()).count();
    let clips = entries.len() - photos;
    let mut parts = Vec::new();
    if clips > 0 {
        parts.push(plural(clips, "clip", "clips"));
    }
    if photos > 0 {
        parts.push(plural(
            photos,
            tr!("pantallazo", "screenshot"),
            tr!("pantallazos", "screenshots"),
        ));
    }
    parts.push(library::size(entries.iter().map(|e| e.bytes).sum()));
    parts.join(" · ")
}

fn shot(entry: &Entry, time: f64) -> Shot {
    let (path, size, last) = match &entry.media {
        Media::Clip(clip) => {
            let r = clip.recorded;
            let last = entry.dur() - 0.5 / f64::from(r.fps.max(1));
            (&clip.path, (r.w, r.h), last)
        }
        Media::Photo(width, height) => (&entry.path, (*width, *height), 0.),
    };
    Shot {
        path: path.clone(),
        time: time.min(last).max(0.),
        view: View::on_canvas(&Framing::default(), size, POSTER),
        size: POSTER,
        texts: Vec::new(),
        keys: None,
        soon: None,
    }
}

/// Lo que está debajo del dibujo de un clip: el cuadro decodificado.
fn frame(image: Option<Arc<RenderImage>>, radius: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if let Some(image) = image {
                let _ = window.paint_image(bounds, Corners::all(px(radius)), image, 0, false);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Chip oscuro sobre la miniatura (igual en tema claro y oscuro).
fn chip(text: impl Into<SharedString>, mono: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(8.))
        .bg(hexa(0x080808, 0.74))
        .border_1()
        .border_color(hexa(0xFAFAF7, 0.10))
        .text_size(px(11.))
        .text_color(hex(0xF2F2EF))
        .whitespace_nowrap()
        .when(mono, |d| {
            d.font_family(theme::mono()).font_weight(FontWeight::MEDIUM)
        })
        .when(!mono, |d| d.font_weight(FontWeight::SEMIBOLD))
        .child(text.into())
}

/// Casilla de selección de 24 × 24.
fn checkbox(th: &Theme, on: bool, over_video: bool, strong: bool) -> Div {
    let base = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(24.))
        .h(px(24.))
        .rounded(px(8.))
        .border(gpui::px(1.5));
    if on {
        base.bg(th.accent)
            .border_color(th.accent)
            .child(icon("check", 14., hex(0x0A0A0B)))
    } else if over_video {
        base.bg(hexa(0x080808, 0.5))
            .border_color(hexa(0xFAFAF7, 0.6))
    } else {
        base.border_color(th.ink(if strong { 0.34 } else { 0.16 }))
    }
}

fn menu_box(th: &Theme, width: f32) -> Div {
    div()
        .w(px(width))
        .p(px(6.))
        .rounded(px(16.))
        .bg(th.menu)
        .border_1()
        .border_color(th.ghost_border)
        .shadow_lg()
        .occlude()
}

fn menu_item(th: &Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    let hover = th.ink(0.06);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(11.))
        .text_size(px(13.))
        .text_color(th.body())
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

fn menu_line(th: &Theme) -> Div {
    div().h(px(1.)).mx(px(8.)).my(px(6.)).bg(th.line)
}

impl Gallery {
    pub(super) fn new(light: bool, cx: &mut Context<Studio>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (found_tx, found_rx) = mpsc::channel();
        let (steps_tx, steps_rx) = mpsc::channel();
        let poster = tx.clone();
        let search = cx.new(|cx| {
            let mut field = Field::new(String::new(), cx);
            field.light = light;
            field
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            view: None,
            posters_dirty: false,
            entries: Vec::new(),
            loaded: false,
            scanning: false,
            again: false,
            scanner: None,
            folders: library::Folders::default(),
            checked: Instant::now(),
            found_tx,
            found_rx,
            rx,
            thumbs: Thumbs::cached(move |shot, image| {
                let _ = poster.send(Msg::Poster(shot.path, image.ok()));
            }),
            scrub: Screen::new(move |shot, image| {
                let _ = tx.send(Msg::Scrub(Box::new(shot), image.ok()));
            }),
            posters: HashMap::new(),
            wanted: Vec::new(),
            drawn: HashSet::new(),
            asked: HashSet::new(),
            rows: HashMap::new(),
            rows_layout: (0, false, 0),
            scrubbed: None,
            scrub_asked: None,
            trash: Vec::new(),
            search,
            kind: Kind::All,
            sort: Sort::Recent,
            game: None,
            menu: None,
            hover: None,
            x: 0.35,
            areas: HashMap::new(),
            sel: Vec::new(),
            confirm: None,
            rename: None,
            favorites: HashSet::new(),
            only_favorites: false,
            jobs: HashMap::new(),
            share: None,
            steps_tx,
            steps_rx,
            removed: HashSet::new(),
            pending: Vec::new(),
            recycling: Vec::new(),
            toast: None,
            toast_gen: 0,
            width: Rc::new(Cell::new(0.)),
            seen: 0,
            viewer: None,
            photo: None,
            search_focused: false,
        }
    }

    fn live(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.entries
            .iter()
            .filter(|e| !self.removed.contains(&e.path))
    }

    fn find(&self, path: &PathBuf) -> Option<Arc<Entry>> {
        self.entries.iter().find(|e| &e.path == path).cloned()
    }

    /// Ya se leyó la carpeta y no quedó ningún clip.
    pub(super) fn loaded_empty(&self) -> bool {
        self.loaded && self.live().next().is_none()
    }

    fn is_new(&self, entry: &Entry) -> bool {
        self.seen > 0 && entry.seconds() > self.seen
    }
}

impl Studio {
    // ---------- datos ----------

    fn rescan(&mut self) {
        self.check_folder(true);
    }

    fn folders(&self) -> library::Folders {
        library::Folders {
            clips: self.state.directory.clone(),
            photos: self.state.photos.clone(),
        }
    }

    fn folders_changed(&self) -> bool {
        self.gallery.folders.clips != self.state.directory
            || self.gallery.folders.photos != self.state.photos
    }

    fn check_folder(&mut self, force: bool) {
        let folders = self.folders();
        let g = &mut self.gallery;
        if g.scanning {
            g.again |= force;
            return;
        }
        let scanner = g
            .scanner
            .get_or_insert_with(|| library::scanner(!self.library, g.found_tx.clone()));
        g.checked = Instant::now();
        g.folders.clone_from(&folders);
        g.scanning = scanner.send((folders, force)).is_ok();
        if !g.scanning {
            g.scanner = None;
        }
    }

    /// Al entrar en la pestaña: relee la carpeta y fija qué cuenta como nuevo.
    pub(super) fn gallery_enter(&mut self) {
        self.gallery.seen = self.prefs.library_seen;
        self.prefs.library_seen = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.persist();
        if self.gallery.scanner.is_none() {
            self.rescan();
        }
    }

    /// Interrumpe la cola al minimizar. Al volver se piden solo las que faltan.
    pub(super) fn suspend_posters(&mut self) {
        self.gallery.thumbs.want(Vec::new());
        self.gallery.asked.clear();
        self.gallery.wanted.clear();
        self.gallery.posters_dirty = false;
    }

    /// Respuestas de los hilos y vigilancia de la carpeta. Devuelve si hay que redibujar.
    pub(super) fn gallery_poll(&mut self) -> bool {
        let mut redraw = false;
        while let Ok(scan) = self.gallery.found_rx.try_recv() {
            let done = !matches!(scan, library::Scan::Preview(_));
            if done {
                self.gallery.scanning = false;
                if std::mem::take(&mut self.gallery.again) || self.folders_changed() {
                    self.rescan();
                    continue;
                }
            }
            let list = match scan {
                library::Scan::Preview(list) | library::Scan::Complete(list) => list,
                library::Scan::Unchanged => continue,
            };
            let keep: HashMap<_, _> = list.iter().map(|e| (&e.path, e)).collect();
            for old in &self.gallery.entries {
                if keep
                    .get(&old.path)
                    .is_some_and(|new| !Arc::ptr_eq(old, new))
                {
                    self.gallery.asked.remove(&old.path);
                    self.gallery
                        .trash
                        .extend(self.gallery.posters.remove(&old.path));
                }
            }
            let gone: Vec<_> = self
                .gallery
                .posters
                .keys()
                .filter(|p| !keep.contains_key(*p))
                .cloned()
                .collect();
            for path in gone {
                if let Some(image) = self.gallery.posters.remove(&path) {
                    self.gallery.trash.push(image);
                }
            }
            self.gallery.sel.retain(|p| keep.contains_key(p));
            self.gallery.rows.retain(|p, _| keep.contains_key(p));
            self.gallery.areas.retain(|p, _| keep.contains_key(p));
            self.gallery.view = None;
            self.gallery.posters_dirty = true;
            self.gallery.entries = list;
            if self.library {
                self.read_favorites();
            }
            if done {
                if self.library && !self.gallery.loaded {
                    crate::log_info!(
                        "Biblioteca leída: {} archivos en {} s.",
                        self.gallery.entries.len(),
                        crate::logs::tenths(self.gallery.checked.elapsed().as_secs_f64())
                    );
                }
                self.gallery.loaded = true;
                self.space_stale();
            }
            redraw = true;
        }
        while let Ok(msg) = self.gallery.rx.try_recv() {
            match msg {
                Msg::Poster(path, image) => {
                    if let Some(image) = image.and_then(picture)
                        && let Some(old) = self.gallery.posters.insert(path, image)
                    {
                        self.gallery.trash.push(old);
                    }
                }
                Msg::Scrub(shot, image) => {
                    if let Some(image) = image.and_then(picture)
                        && let Some((_, old)) = self.gallery.scrubbed.replace((shot.path, image))
                    {
                        self.gallery.trash.push(old);
                    }
                }
            }
            redraw = true;
        }
        // Solo las miniaturas de las filas dibujadas (la vista y una pantalla alrededor).
        // El hilo descarta el pedido anterior, así que se pide de nuevo solo si aparece
        // alguna que todavía no estaba pedida.
        // También se vuelve a pedir si el hilo sigue con miniaturas que ya no se ven.
        let g = &mut self.gallery;
        if std::mem::take(&mut g.posters_dirty) {
            let wanted: HashSet<&PathBuf> = g.wanted.iter().map(|shot| &shot.path).collect();
            let new = wanted.iter().any(|path| !g.asked.contains(*path));
            let stale = g
                .asked
                .iter()
                .any(|path| !wanted.contains(path) && !g.posters.contains_key(path));
            if new || stale {
                g.asked = wanted.into_iter().cloned().collect();
                g.thumbs.want(g.wanted.clone());
            }
        }
        // Cada miniatura ocupa casi medio mega dos veces: en la ventana y en la GPU.
        if g.posters.len() > MAX_POSTERS {
            let far: Vec<_> = g
                .posters
                .keys()
                .filter(|path| !g.drawn.contains(*path))
                .cloned()
                .collect();
            for path in far {
                g.asked.remove(&path);
                g.trash.extend(g.posters.remove(&path));
            }
        }
        if !self.gallery.scanning
            && (self.folders_changed()
                || self.gallery.checked.elapsed() > Duration::from_millis(1500))
        {
            self.check_folder(false);
        }
        redraw
    }

    fn query(&self, cx: &App) -> String {
        self.gallery.search.read(cx).text().trim().to_lowercase()
    }

    fn visible_entries(&self, cx: &App) -> Vec<Arc<Entry>> {
        let g = &self.gallery;
        let q = self.query(cx);
        let mut list: Vec<_> = g
            .live()
            .filter(|e| match g.kind {
                Kind::All => true,
                Kind::Replays => !e.cut && !e.is_photo(),
                Kind::Cuts => e.cut,
                Kind::Photos => e.is_photo(),
            })
            .filter(|e| !g.only_favorites || g.favorites.contains(&e.path))
            .filter(|e| g.game.as_ref().is_none_or(|game| &e.game == game))
            .filter(|e| q.is_empty() || e.search.contains(&q))
            .cloned()
            .collect();
        match g.sort {
            Sort::Recent => {}
            Sort::Old => list.reverse(),
            Sort::Long => list.sort_by(|a, b| b.dur().total_cmp(&a.dur())),
            Sort::Heavy => list.sort_by_key(|e| std::cmp::Reverse(e.bytes)),
        }
        list
    }

    fn groups(&self, list: Vec<Arc<Entry>>) -> Vec<Group> {
        let today = Local::now();
        match self.gallery.sort {
            Sort::Recent | Sort::Old => {
                let mut groups: Vec<(i64, Group)> = Vec::new();
                for entry in list {
                    let day = entry.when.ordinal();
                    match groups.last_mut() {
                        Some((d, group)) if *d == day => group.items.push(entry),
                        _ => {
                            let (title, sub) = library::day_title(entry.when, today);
                            groups.push((
                                day,
                                Group {
                                    title,
                                    sub,
                                    items: vec![entry],
                                },
                            ));
                        }
                    }
                }
                groups.into_iter().map(|(_, g)| g).collect()
            }
            Sort::Long | Sort::Heavy if !list.is_empty() => vec![Group {
                title: if self.gallery.sort == Sort::Long {
                    tr!("Más largos primero", "Longest first")
                } else {
                    tr!("Más pesados primero", "Largest first")
                }
                .into(),
                sub: String::new(),
                items: list,
            }],
            _ => Vec::new(),
        }
    }

    // ---------- acciones ----------

    fn say(&mut self, text: impl Into<String>, undo: bool, cx: &mut Context<Self>) {
        self.gallery.toast_gen += 1;
        let generation = self.gallery.toast_gen;
        self.gallery.toast = Some(Toast {
            text: text.into(),
            undo,
        });
        let wait = if undo {
            UNDO
        } else {
            Duration::from_millis(3200)
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.gallery.toast_gen == generation {
                    this.gallery.toast = None;
                    if undo {
                        this.gallery_flush();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Manda a la papelera lo que ya no se puede deshacer.
    pub(super) fn gallery_flush(&mut self) {
        let paths = std::mem::take(&mut self.gallery.pending);
        if paths.is_empty() {
            return;
        }
        let controller = self.controller.clone();
        self.gallery.recycling.retain(|job| !job.is_finished());
        self.gallery
            .recycling
            .push(std::thread::spawn(move || match library::recycle(&paths) {
                Ok(()) => note_files("A la papelera", &paths),
                Err(error) => {
                    crate::log_warn!("No se pudo enviar a la papelera: {error}");
                    controller.notice(trf!(
                        "No se pudo enviar a la papelera. {error}",
                        "Couldn't move to the Recycle Bin. {error}"
                    ));
                }
            }));
    }

    /// Cerrar con la X no debe cortar un recorte, una copia ni un envío a la papelera.
    pub(super) fn gallery_busy(&self, cx: &App) -> bool {
        self.gallery.jobs.values().any(|job| job.done.is_none())
            || self.gallery.recycling.iter().any(|job| !job.is_finished())
            || self
                .gallery
                .viewer
                .as_ref()
                .is_some_and(|v| v.read(cx).saving())
            || self
                .gallery
                .photo
                .as_ref()
                .is_some_and(|v| v.read(cx).saving())
    }

    /// Al salir de Cut: sin esperar al hilo, para que nada quede a medias.
    pub(super) fn gallery_flush_now(&mut self) {
        let paths = std::mem::take(&mut self.gallery.pending);
        if paths.is_empty() {
            return;
        }
        match library::recycle(&paths) {
            Ok(()) => note_files("A la papelera", &paths),
            Err(error) => crate::log_warn!("No se pudo enviar a la papelera: {error}"),
        }
    }

    fn ask_delete(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.gallery.menu = None;
        self.gallery.toast = None;
        self.gallery.confirm = Some(paths);
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = self.gallery.confirm.take() else {
            return;
        };
        // Lo anterior ya no se puede deshacer.
        self.gallery_flush();
        self.gallery.view = None;
        for path in &paths {
            self.gallery.removed.insert(path.clone());
        }
        self.gallery.sel.retain(|p| !paths.contains(p));
        let n = paths.len();
        let (one, many) = self.named(&paths);
        self.gallery.pending = paths;
        self.say(
            if n == 1 {
                trf!(
                    "{} enviado a la papelera.",
                    "{} moved to the Recycle Bin.",
                    library::capital(one)
                )
            } else {
                trf!(
                    "{n} {many} enviados a la papelera.",
                    "{n} {many} moved to the Recycle Bin."
                )
            },
            true,
            cx,
        );
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let back = std::mem::take(&mut self.gallery.pending);
        self.gallery.view = None;
        for path in &back {
            self.gallery.removed.remove(path);
        }
        let n = back.len();
        let (one, many) = self.named(&back);
        self.say(
            if n == 1 {
                trf!("{} restaurado.", "{} restored.", library::capital(one))
            } else {
                trf!("{n} {many} restaurados.", "{n} {many} restored.")
            },
            false,
            cx,
        );
    }

    /// Cómo nombrar los archivos de `paths`.
    fn named(&self, paths: &[PathBuf]) -> (&'static str, &'static str) {
        noun(
            self.gallery
                .entries
                .iter()
                .filter(|e| paths.contains(&e.path)),
        )
    }

    fn is_photo(&self, path: &PathBuf) -> bool {
        self.gallery.find(path).is_some_and(|e| e.is_photo())
    }

    /// Ctrl C: la imagen de un pantallazo, o los archivos en cualquier otro caso.
    fn copy_any(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        match paths.as_slice() {
            [one] if self.is_photo(one) => self.copy_photo(one.clone(), cx),
            _ => self.copy_files(paths, cx),
        }
    }

    /// Deja la imagen en el portapapeles, lista para pegarla en un chat.
    fn copy_photo(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let work = cx.background_spawn(async move {
            crate::photo::Photo::open(&path)
                .and_then(|photo| photo.clipboard())
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let result = result.and_then(|image| {
                    library::copy_image(this.hwnd, &image).map_err(|error| error.to_string())
                });
                match result {
                    Ok(()) => {
                        this.gallery.sel.clear();
                        this.say(
                            tr!(
                                "Pantallazo copiado. Pégalo donde quieras.",
                                "Screenshot copied. Paste it anywhere."
                            ),
                            false,
                            cx,
                        );
                    }
                    Err(error) => {
                        crate::log_warn!("No se pudo copiar el pantallazo: {error}");
                        this.say(
                            trf!("No se pudo copiar. {error}", "Couldn't copy. {error}"),
                            false,
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn copy_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        match library::copy(self.hwnd, &paths) {
            Ok(()) => {
                let text = if paths.len() == 1 {
                    tr!(
                        "Archivo copiado. Pégalo directo en Discord o WhatsApp.",
                        "File copied. Paste it straight into Discord or WhatsApp."
                    )
                    .to_string()
                } else {
                    trf!(
                        "{} archivos copiados. Pégalos donde quieras.",
                        "{} files copied. Paste them anywhere.",
                        paths.len()
                    )
                };
                self.gallery.sel.clear();
                self.say(text, false, cx);
            }
            Err(error) => {
                crate::log_warn!("No se pudieron copiar los archivos: {error}");
                self.say(
                    trf!("No se pudo copiar. {error}", "Couldn't copy. {error}"),
                    false,
                    cx,
                );
            }
        }
    }

    fn read_favorites(&mut self) {
        self.gallery.view = None;
        self.gallery.favorites =
            crate::clip_space::favorites(self.gallery.entries.iter().map(|e| &e.path));
    }

    fn toggle_favorite(&mut self, path: &Path, cx: &mut Context<Self>) {
        let on = !self.gallery.favorites.contains(path);
        crate::log_detail!(
            "Favorito {}: {}.",
            if on { "añadido" } else { "quitado" },
            file_name(path)
        );
        let text = match crate::clip_space::set_favorite(path, on) {
            Ok(()) if on && self.is_photo(&path.to_path_buf()) => {
                tr!("Añadido a favoritos.", "Added to favorites.").into()
            }
            Ok(()) if on => tr!(
                "Añadido a favoritos. No se borra al llegar al límite de espacio.",
                "Added to favorites. It won't be deleted when you reach the storage limit."
            )
            .into(),
            Ok(()) => tr!("Quitado de favoritos.", "Removed from favorites.").to_string(),
            Err(error) => trf!(
                "No se pudo guardar el favorito. {error}",
                "Couldn't save the favorite. {error}"
            ),
        };
        self.read_favorites();
        self.space_stale();
        self.say(text, false, cx);
    }

    fn ask_rename(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let light = self.light;
        let field = cx.new(|cx| {
            let mut field = Field::new(stem, cx);
            field.light = light;
            field
        });
        cx.observe(&field, |this, _, cx| {
            if let Some(rename) = &mut this.gallery.rename {
                rename.error = None;
            }
            cx.notify();
        })
        .detach();
        field.update(cx, |field, cx| field.focus_all(window, cx));
        self.gallery.menu = None;
        self.gallery.toast = None;
        self.gallery.rename = Some(Rename {
            path: path.to_path_buf(),
            field,
            error: None,
        });
        cx.notify();
    }

    /// El nombre escrito, por qué no sirve y si es el que ya tiene.
    fn rename_state(&self, rename: &Rename, cx: &App) -> (String, Option<String>, bool) {
        let name = rename.field.read(cx).text().trim().to_string();
        // Windows quita los puntos del final del nombre.
        let name = name.trim_end_matches('.').to_string();
        let same = rename.path.file_stem().is_some_and(|stem| stem == &*name);
        let taken = || {
            let target = crate::clip_space::renamed(&rename.path, &name);
            let itself = target.to_string_lossy().to_lowercase()
                == rename.path.to_string_lossy().to_lowercase();
            (!itself && target.exists()).then(|| {
                tr!(
                    "Ya hay un archivo con ese nombre en la carpeta.",
                    "There's already a file with that name in the folder."
                )
                .to_string()
            })
        };
        let error = crate::clip_space::name_error(&name)
            .map(str::to_string)
            .or_else(|| rename.error.clone())
            .or_else(taken);
        (name, error, same)
    }

    fn apply_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = &self.gallery.rename else {
            return;
        };
        let (name, error, same) = self.rename_state(rename, cx);
        if error.is_some() || same {
            return;
        }
        let from = rename.path.clone();
        match crate::clip_space::rename(&from, &name) {
            Ok(to) => {
                crate::log_info!("Renombrado: {} → {}.", file_name(&from), file_name(&to));
                let g = &mut self.gallery;
                g.rename = None;
                g.hover = None;
                if let Some(poster) = g.posters.remove(&from) {
                    g.posters.insert(to.clone(), poster);
                }
                g.sel.retain(|path| *path != from);
                window.focus(&self.focus);
                let file = to.file_name().unwrap_or_default().to_string_lossy();
                self.say(trf!("Renombrado a {file}", "Renamed to {file}"), false, cx);
                self.rescan();
            }
            Err(error) => {
                crate::log_warn!("No se pudo renombrar {}: {error}", file_name(&from));
                if let Some(rename) = &mut self.gallery.rename {
                    rename.error = Some(trf!(
                        "No se pudo renombrar. {error}",
                        "Couldn't rename. {error}"
                    ));
                }
                cx.notify();
            }
        }
    }

    fn close_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.gallery.rename = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// Copia el clip entero o, desde Recorte rápido, solo el tramo de `trimmed`.
    fn copy_for_discord(&mut self, path: &PathBuf, trimmed: Option<Edit>, cx: &mut Context<Self>) {
        self.gallery.menu = None;
        let running = self.gallery.jobs.get(path).filter(|job| job.done.is_none());
        if running.is_some() && trimmed.is_none() {
            return;
        }
        let Some(clip) = self
            .gallery
            .find(path)
            .and_then(|entry| entry.clip().cloned())
        else {
            return;
        };
        // Un tramo nuevo reemplaza la copia que se estaba preparando de ese clip.
        if let Some(job) = running {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.gallery.toast = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.gallery.jobs.insert(
            path.clone(),
            Job {
                progress: 0.,
                done: None,
                cancel: cancel.clone(),
            },
        );
        self.gallery.share = Some(Share {
            clip: path.clone(),
            state: Shared::Working,
        });
        let (tx, path) = (self.gallery.steps_tx.clone(), path.clone());
        std::thread::spawn(move || {
            use crate::logs::tenths;
            let began = Instant::now();
            crate::log_info!(
                target: "discord",
                "Preparando {}{}.",
                file_name(&path),
                trimmed
                    .as_ref()
                    .map_or_else(String::new, |edit| format!(", {} s", tenths(edit.total())))
            );
            let mut last = began;
            let result = crate::discord::prepare(&clip, trimmed, &mut |value| {
                if last.elapsed() >= Duration::from_millis(120) {
                    last = Instant::now();
                    let _ = tx.send((path.clone(), cancel.clone(), Step::Progress(value)));
                }
                !cancel.load(Ordering::Relaxed)
            });
            let took = tenths(began.elapsed().as_secs_f64());
            match &result {
                Ok((file, bytes)) => crate::log_info!(
                    target: "discord",
                    "Listo para pegar: {} ({}) en {took} s.",
                    file_name(file),
                    crate::library::size(*bytes)
                ),
                Err(_) if cancel.load(Ordering::Relaxed) => {
                    crate::log_info!(target: "discord", "Copia cancelada tras {took} s.");
                }
                // El fallo se anota al recibirlo, junto con los del portapapeles.
                Err(_) => {}
            }
            if !cancel.load(Ordering::Relaxed) {
                let result = result.map_err(|error| error.to_string());
                let _ = tx.send((path, cancel, Step::Done(result)));
            }
        });
        cx.notify();
    }

    /// Avance de "Copiar para Discord"; sigue aunque se cambie de pestaña.
    pub(super) fn discord_poll(&mut self) -> bool {
        let before = self.gallery.jobs.len();
        self.gallery
            .jobs
            .retain(|_, job| job.done.is_none_or(|(_, at)| at.elapsed() < COPIED));
        let mut redraw = before != self.gallery.jobs.len();
        while let Ok((path, cancel, step)) = self.gallery.steps_rx.try_recv() {
            // Un aviso atrasado de una copia cancelada no es de la que la reemplazó.
            if cancel.load(Ordering::Relaxed) {
                continue;
            }
            redraw = true;
            match step {
                Step::Progress(value) => {
                    if let Some(job) = self.gallery.jobs.get_mut(&path) {
                        job.progress = value;
                    }
                }
                Step::Done(result) => {
                    let Some(job) = self.gallery.jobs.get_mut(&path) else {
                        continue;
                    };
                    let result = result.and_then(|(file, bytes)| {
                        library::copy(self.hwnd, std::slice::from_ref(&file))
                            .map(|()| (file, bytes))
                            .map_err(|error| error.to_string())
                    });
                    let state = match result {
                        Ok((file, bytes)) => {
                            job.done = Some((bytes, Instant::now()));
                            Shared::Ready(file, bytes)
                        }
                        Err(error) => {
                            crate::log_warn!(target: "discord", "No se pudo copiar: {error}");
                            self.gallery.jobs.remove(&path);
                            Shared::Failed(error)
                        }
                    };
                    // El portapapeles guarda la última que terminó.
                    self.gallery.share = Some(Share { clip: path, state });
                }
            }
        }
        redraw
    }

    fn reveal_files(&mut self, paths: Vec<PathBuf>) {
        std::thread::spawn(move || {
            let _com = crate::com::Mta::enter();
            if let Err(error) = library::reveal(&paths) {
                crate::log_warn!("No se pudo mostrar en la carpeta: {error}");
            }
        });
    }

    fn open_editor(&mut self, path: &Path, cx: &mut Context<Self>) {
        match super::editor::launch_clip(self.light, &self.state.directory, path) {
            Ok(()) => {
                let file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.say(
                    trf!(
                        "{file} se abre en Cut Editor.",
                        "Opening {file} in Cut Editor."
                    ),
                    false,
                    cx,
                );
            }
            Err(error) => {
                crate::log_error!("No se pudo abrir Cut Editor: {error}");
                self.say(
                    trf!(
                        "No se pudo abrir Cut Editor. {error}",
                        "Couldn't open Cut Editor. {error}"
                    ),
                    false,
                    cx,
                );
            }
        }
    }

    /// Abre el reproductor o, si es un pantallazo, su visor. `Mode::Trim` empieza por el
    /// recorte en los dos.
    fn open_viewer(
        &mut self,
        path: &PathBuf,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_viewer(path, mode, None, window, cx);
    }

    /// `from` llega al pasar de un clip a otro sin cerrar el visor.
    fn show_viewer(
        &mut self,
        path: &PathBuf,
        mode: Mode,
        from: Option<Handoff>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.gallery.find(path) else {
            return;
        };
        let near = self.near(path, cx);
        self.gallery.menu = None;
        self.gallery.toast = None;
        let light = self.light;
        let source = match &entry.media {
            Media::Clip(clip) => clip.clone(),
            Media::Photo(width, height) => {
                let (size, crop) = ((*width, *height), mode == Mode::Trim);
                let owner = self.hwnd;
                let photo = cx.new(|cx| {
                    let mut photo = PhotoViewer::new(entry, size, crop, light, owner, cx);
                    photo.set_near(near, cx);
                    if let Some(from) = from {
                        photo.take_over(from);
                    }
                    photo
                });
                cx.subscribe_in(&photo, window, |this, _, event: &PhotoEvent, window, cx| {
                    this.photo_event(event, window, cx)
                })
                .detach();
                window.focus(&photo.read(cx).focus.clone());
                self.gallery.photo = Some(photo);
                cx.notify();
                return;
            }
        };
        let directory = self.state.directory.clone();
        let viewer = cx.new(|cx| {
            let mut viewer = Viewer::new(entry, source, mode, light, directory, window, cx);
            viewer.set_near(near, cx);
            if let Some(from) = from {
                viewer.take_over(from);
            }
            viewer
        });
        cx.subscribe_in(
            &viewer,
            window,
            |this, _, event: &ViewerEvent, window, cx| {
                this.viewer_event(event, window, cx);
            },
        )
        .detach();
        window.focus(&viewer.read(cx).focus.clone());
        self.gallery.viewer = Some(viewer);
        cx.notify();
    }

    /// Lo que se recorre con las flechas, en el mismo orden en que se ve: la lista con sus
    /// filtros o, desde Captura, los clips del más nuevo al más antiguo.
    fn row_of_clips(&mut self, cx: &App) -> Vec<PathBuf> {
        if self.tab == Tab::Library {
            let view = self.library_view(cx);
            view.groups
                .iter()
                .flat_map(|(group, _)| &group.items)
                .map(|e| e.path.clone())
                .collect()
        } else {
            self.gallery.live().map(|e| e.path.clone()).collect()
        }
    }

    fn near(&mut self, path: &Path, cx: &App) -> Near {
        let row = self.row_of_clips(cx);
        Near {
            back: beside(&row, path, false).is_some(),
            ahead: beside(&row, path, true).is_some(),
        }
    }

    /// La lista cambió con un visor abierto: puede haber un clip nuevo al lado, o ninguno.
    pub(super) fn refresh_near(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = self.gallery.viewer.clone() {
            let path = viewer.read(cx).path().clone();
            let near = self.near(&path, cx);
            viewer.update(cx, |viewer, cx| viewer.set_near(near, cx));
        } else if let Some(photo) = self.gallery.photo.clone() {
            let path = photo.read(cx).path().clone();
            let near = self.near(&path, cx);
            photo.update(cx, |photo, cx| photo.set_near(near, cx));
        }
    }

    /// Cambia lo que se está viendo por lo anterior o lo siguiente, sin cerrar el visor.
    fn step_viewer(&mut self, ahead: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (path, mut from) = if let Some(viewer) = &self.gallery.viewer {
            let viewer = viewer.read(cx);
            (viewer.path().clone(), viewer.handoff())
        } else if let Some(photo) = &self.gallery.photo {
            let photo = photo.read(cx);
            (photo.path().clone(), photo.handoff())
        } else {
            return;
        };
        let row = self.row_of_clips(cx);
        let Some(next) = beside(&row, &path, ahead) else {
            return;
        };
        // La miniatura es de 16:9: en un video de otra forma saldría estirada.
        from.poster = self
            .gallery
            .find(next)
            .filter(|entry| wide(entry))
            .and_then(|_| self.gallery.posters.get(next).cloned());
        self.drop_viewer(cx);
        self.show_viewer(next, Mode::Play, Some(from), window, cx);
    }

    /// Suelta el visor abierto y deja sus imágenes listas para salir de la memoria.
    fn drop_viewer(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = self.gallery.viewer.take() {
            let images = viewer.update(cx, |viewer, _| viewer.take_images());
            self.gallery.trash.extend(images);
        }
        if let Some(photo) = self.gallery.photo.take() {
            let images = photo.update(cx, |photo, _| photo.take_images());
            self.gallery.trash.extend(images);
        }
    }

    fn viewer_event(&mut self, event: &ViewerEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let ViewerEvent::Step(ahead) = event {
            self.step_viewer(*ahead, window, cx);
            return;
        }
        self.drop_viewer(cx);
        window.focus(&self.focus);
        // Al cerrar el reproductor, la ventana vuelve a su tamaño.
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        match event {
            ViewerEvent::Close | ViewerEvent::Step(_) => {}
            ViewerEvent::Editor(path) => self.open_editor(&path.clone(), cx),
            ViewerEvent::Discord(path, trimmed) => {
                self.copy_for_discord(path, Some((**trimmed).clone()), cx);
            }
            ViewerEvent::Saved(path, muted) => {
                let file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let tail = if *muted {
                    tr!(" (con pistas silenciadas).", " (with muted tracks).")
                } else {
                    "."
                };
                let text = match path.parent() {
                    Some(folder) if !folder.starts_with(&self.state.directory) => {
                        trf!(
                            "Recorte guardado en {}: {file}{tail}",
                            "Trim saved to {}: {file}{tail}",
                            folder.display()
                        )
                    }
                    _ => trf!("Recorte guardado: {file}{tail}", "Trim saved: {file}{tail}"),
                };
                self.say(text, false, cx);
                self.rescan();
            }
        }
        cx.notify();
    }

    fn photo_event(&mut self, event: &PhotoEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PhotoEvent::Reveal(path) => {
                self.reveal_files(vec![path.clone()]);
                return;
            }
            PhotoEvent::Step(ahead) => {
                self.step_viewer(*ahead, window, cx);
                return;
            }
            _ => {}
        }
        self.drop_viewer(cx);
        window.focus(&self.focus);
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        match event {
            PhotoEvent::Delete(path) => self.ask_delete(vec![path.clone()], cx),
            PhotoEvent::Saved(path) => {
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(
                    trf!("Recorte guardado: {file}", "Crop saved: {file}"),
                    false,
                    cx,
                );
                self.rescan();
            }
            PhotoEvent::Close | PhotoEvent::Reveal(_) | PhotoEvent::Step(_) => {}
        }
        cx.notify();
    }

    fn toggle_sel(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        if let Some(i) = self.gallery.sel.iter().position(|p| p == path) {
            self.gallery.sel.remove(i);
        } else {
            self.gallery.sel.push(path.clone());
        }
        self.gallery.toast = None;
        cx.notify();
    }

    /// El clip al que apuntan los atajos: el único seleccionado o el que está bajo el mouse.
    fn target(&self) -> Option<PathBuf> {
        match self.gallery.sel.as_slice() {
            [one] => Some(one.clone()),
            [] => self.gallery.hover.clone(),
            _ => None,
        }
    }

    fn targets(&self) -> Vec<PathBuf> {
        if self.gallery.sel.is_empty() {
            self.gallery.hover.clone().into_iter().collect()
        } else {
            self.gallery.sel.clone()
        }
    }

    pub(super) fn gallery_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.welcome_key(event, cx) {
            return;
        }
        if self.tab == Tab::Settings {
            self.settings_key(event, window, cx);
            return;
        }
        if self.tab != Tab::Library
            || self.gallery.confirm.is_some()
            || self.gallery.rename.is_some()
            || self.gallery.viewer.is_some()
            || self.gallery.photo.is_some()
            || self.gallery.search.read(cx).focused(window)
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;
        match (key, ctrl) {
            ("enter", false) => {
                if let Some(path) = self.target() {
                    self.open_viewer(&path, Mode::Play, window, cx);
                }
            }
            ("f5", false) => self.rescan(),
            ("f", false) => {
                if let Some(path) = self.target() {
                    self.toggle_favorite(&path, cx);
                }
            }
            ("f2", false) => {
                if let Some(path) = self.target() {
                    self.ask_rename(&path, window, cx);
                }
            }
            ("r", false) => {
                if let Some(path) = self.target() {
                    self.open_viewer(&path, Mode::Trim, window, cx);
                }
            }
            ("e", false) => {
                if let Some(path) = self.target().filter(|path| !self.is_photo(path)) {
                    self.open_editor(&path, cx);
                }
            }
            ("c", true) => {
                let paths = self.targets();
                if !paths.is_empty() {
                    self.copy_any(paths, cx);
                }
            }
            ("delete", false) => {
                let paths = self.targets();
                self.ask_delete(paths, cx);
            }
            ("a", true) => {
                self.gallery.sel = self
                    .visible_entries(cx)
                    .into_iter()
                    .map(|e| e.path.clone())
                    .collect();
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Cierra un menú un instante después: un clic en su propio botón no lo reabre.
    fn dismiss_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.gallery.menu.as_ref() == Some(&menu) {
                    this.gallery.menu = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.gallery.menu = if self.gallery.menu.as_ref() == Some(&menu) {
            None
        } else {
            Some(menu)
        };
        cx.notify();
    }

    fn scrub_to(&mut self, entry: &Entry, x: f32, cx: &mut Context<Self>) {
        let path = &entry.path;
        // Sin la vista previa, el mouse solo resalta la tarjeta: no se abre el video. En
        // un pantallazo no hay nada que recorrer.
        if !self.prefs.hover_preview || entry.is_photo() {
            if self.gallery.hover.as_ref() != Some(path) {
                self.gallery.hover = Some(path.clone());
                cx.notify();
            }
            return;
        }
        let x = x.clamp(0., 1.);
        let moved = self.gallery.hover.as_ref() != Some(path) || (x - self.gallery.x).abs() > 0.004;
        if !moved {
            return;
        }
        self.gallery.hover = Some(path.clone());
        self.gallery.x = x;
        // Un cuadro cada 0,2 s del clip basta para recorrerlo.
        let step = (f64::from(x) * entry.dur() * 5.).round() as u64;
        if !self
            .gallery
            .scrub_asked
            .as_ref()
            .is_some_and(|(p, n)| p == path && *n == step)
        {
            self.gallery.scrub_asked = Some((path.clone(), step));
            self.gallery.scrub.show(shot(entry, step as f64 / 5.));
        }
        cx.notify();
    }

    // ---------- página ----------

    /// La medida de la fila de `key` y, si quedó lejos de la vista (más de una pantalla
    /// por encima o por debajo), el alto del hueco que la reemplaza.
    fn row_slot(&mut self, key: &Path) -> (RowSlot, Option<f32>) {
        let slot = self
            .gallery
            .rows
            .entry(key.to_path_buf())
            .or_default()
            .clone();
        let view = self.scroll.bounds();
        let (top, bottom) = (f32::from(view.top()), f32::from(view.bottom()));
        let margin = bottom - top;
        let offset = f32::from(self.scroll.offset().y);
        let spacer = slot.get().filter(|_| margin > 0.).and_then(|(at, height)| {
            let y = at + offset;
            (y + height < top - margin || y > bottom + margin).then_some(height)
        });
        (slot, spacer)
    }

    /// Mide la fila en cada dibujo, sin contar el desplazamiento de la página.
    fn measured(&self, row: Div, slot: RowSlot) -> Div {
        let scroll = self.scroll.clone();
        row.relative().child(
            canvas(
                move |bounds, _, _| {
                    let at = f32::from(bounds.top()) - f32::from(scroll.offset().y);
                    slot.set(Some((at, f32::from(bounds.size.height))));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    /// Las miniaturas que faltan en una fila que se dibuja entera.
    fn want_posters(&mut self, entries: &[Arc<Entry>]) {
        for entry in entries {
            self.gallery.drawn.insert(entry.path.clone());
            if !self.gallery.posters.contains_key(&entry.path) {
                self.gallery.wanted.push(shot(entry, entry.dur() * 0.35));
            }
        }
    }

    // El movimiento del mouse y la llegada de miniaturas no cambian la lista.
    // Un escaneo, borrar/deshacer o cambiar favoritos invalida la vista.
    fn library_view(&mut self, cx: &App) -> Rc<LibraryView> {
        let filters = Filters {
            day: Local::now().ordinal(),
            query: self.query(cx),
            kind: self.gallery.kind,
            sort: self.gallery.sort,
            game: self.gallery.game.clone(),
            only_favorites: self.gallery.only_favorites,
        };
        if let Some(view) = &self.gallery.view
            && view.filters == filters
        {
            return view.clone();
        }
        let live: Vec<_> = self.gallery.live().cloned().collect();
        let view = Rc::new(LibraryView {
            filters,
            empty: live.is_empty(),
            total: if live.is_empty() {
                tr!("Sin clips", "No clips").into()
            } else {
                summary(&live)
            },
            favorites: live
                .iter()
                .filter(|e| self.gallery.favorites.contains(&e.path))
                .count(),
            groups: self
                .groups(self.visible_entries(cx))
                .into_iter()
                .map(|group| {
                    let meta = summary(&group.items);
                    (group, meta)
                })
                .collect(),
        });
        self.gallery.view = Some(view.clone());
        view
    }

    pub(super) fn library(&mut self, th: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.gallery.posters_dirty = true;
        self.gallery.wanted.clear();
        self.gallery.drawn.clear();
        let view = self.library_view(cx);
        let mut out = vec![
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap(px(16.))
                .mb(px(28.))
                .child(widgets::h1(th, tr!("Biblioteca", "Library")))
                .child(
                    widgets::halo(th)
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .px(px(8.))
                        .py(px(4.))
                        .child(widgets::mono_text(view.total.clone(), 12., th.secondary))
                        .children(self.space_summary(th, cx))
                        .child(
                            ghost(th, "lib-folder")
                                .h(px(36.))
                                .pl(px(12.))
                                .pr(px(14.))
                                .rounded(px(12.))
                                .child(icon("folder", 16., th.secondary))
                                .child(tr!("Abrir carpeta", "Open folder"))
                                // La de lo que se está mirando.
                                .on_click(cx.listener(|this, _, _, _| {
                                    let _ = crate::export_folder::open(
                                        if this.gallery.kind == Kind::Photos {
                                            &this.state.photos
                                        } else {
                                            &this.state.directory
                                        },
                                    );
                                })),
                        ),
                )
                .into_any_element(),
        ];
        if !self.gallery.loaded && view.empty {
            out.push(
                widgets::backed(
                    th,
                    div().text_size(px(13.)).text_color(th.muted).child(tr!(
                        "Leyendo la carpeta de clips…",
                        "Reading the clips folder…"
                    )),
                )
                .into_any_element(),
            );
            return out;
        }
        if view.empty {
            out.push(self.empty_library(th, cx).into_any_element());
            return out;
        }
        out.push(self.toolbar(th, view.favorites, cx).into_any_element());
        if view.groups.is_empty() {
            out.push(self.no_results(th, cx).into_any_element());
            return out;
        }
        let list_view = self.prefs.library_list;
        if list_view {
            let head = |text: &'static str, w: Option<f32>| {
                let d = div().child(text);
                match w {
                    Some(w) => d.w(px(w)).flex_none(),
                    None => d.flex_1().min_w(px(0.)),
                }
            };
            out.push(
                // Alineado con las filas: 8 de la tarjeta, 1 de su borde y el relleno de la fila.
                widgets::halo(th)
                    .flex()
                    .gap(px(20.))
                    .pl(px(25.))
                    .pr(px(21.))
                    .py(px(6.))
                    .mb(px(6.))
                    .font_family(theme::mono())
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(th.muted)
                    .child(head("", Some(24.)))
                    .child(head("", Some(120.)))
                    .child(head(tr!("ARCHIVO", "FILE"), None))
                    .child(head(tr!("DURACIÓN", "LENGTH"), Some(64.)))
                    .child(head(tr!("CALIDAD", "QUALITY"), Some(112.)))
                    .child(head(tr!("TAMAÑO", "SIZE"), Some(76.)))
                    .child(head(tr!("HORA", "TIME"), Some(52.)))
                    // Estrella y tres puntos, con la separación de la fila entre ellos.
                    .child(head("", Some(88.)))
                    .into_any_element(),
            );
        }
        let width = self.gallery.width.clone();
        let measured = width.get();
        let scale = theme::scale();
        let card_min = if self.wide { WIDE_CARD_MIN } else { CARD_MIN };
        let columns = if measured > 0. {
            (((measured + GAP * scale) / ((card_min + GAP) * scale)).floor() as usize).max(1)
        } else {
            4
        };
        let card_w = if measured > 0. {
            (measured - GAP * scale * (columns as f32 - 1.)) / columns as f32
        } else {
            0.
        };
        // Con otro reparto de columnas o de ancho, las filas medidas ya no valen.
        let layout = (columns, list_view, card_w.round() as u32);
        if self.gallery.rows_layout != layout {
            self.gallery.rows_layout = layout;
            self.gallery.rows.clear();
        }
        let mut sections = div().relative().flex().flex_col().gap(px(44.)).child(
            canvas(
                move |bounds, window, _| {
                    let w = f32::from(bounds.size.width);
                    if (width.get() - w).abs() > 0.5 {
                        width.set(w);
                        widgets::redraw_measured(window);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(gpui::px(1.)),
        );
        for (gi, (group, meta)) in view.groups.iter().enumerate() {
            let header = div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.))
                .px(px(4.))
                .child(widgets::backed(
                    th,
                    div()
                        .flex()
                        .items_end()
                        .gap(px(12.))
                        .child(widgets::h2(group.title.clone()))
                        .when(!group.sub.is_empty(), |d| {
                            d.child(
                                div()
                                    .pb(px(2.))
                                    .text_size(px(14.))
                                    .text_color(th.muted)
                                    .child(group.sub.clone()),
                            )
                        }),
                ))
                .child(widgets::backed(
                    th,
                    widgets::mono_text(meta.clone(), 11., th.muted).whitespace_nowrap(),
                ));
            let body = if list_view {
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(24.))
                    .bg(th.card)
                    .border_1()
                    .border_color(th.card_border);
                for entry in &group.items {
                    let (slot, spacer) = self.row_slot(&entry.path);
                    let row = if let Some(height) = spacer {
                        div().h(gpui::px(height))
                    } else {
                        self.want_posters(std::slice::from_ref(entry));
                        div().flex().flex_col().child(self.clip_row(th, entry, cx))
                    };
                    rows = rows.child(self.measured(row, slot));
                }
                rows
            } else {
                let mut grid = div().flex().flex_col().gap(px(GAP));
                for chunk in group.items.chunks(columns) {
                    let (slot, spacer) = self.row_slot(&chunk[0].path);
                    let row = if let Some(height) = spacer {
                        div().h(gpui::px(height))
                    } else {
                        self.want_posters(chunk);
                        let mut row = div().flex().gap(px(GAP)).items_start();
                        for entry in chunk {
                            row = row.child(self.clip_card(th, entry, card_w, cx));
                        }
                        // Huecos del ancho exacto de una tarjeta: con `flex_1` la tarjeta
                        // sola de una fila incompleta salía más ancha por su borde y relleno.
                        for _ in chunk.len()..columns {
                            row = row.child(if card_w > 0. {
                                div().flex_none().w(gpui::px(card_w))
                            } else {
                                div().flex_1().min_w(px(0.))
                            });
                        }
                        row
                    };
                    grid = grid.child(self.measured(row, slot));
                }
                grid
            };
            sections = sections.child(
                div()
                    .id(("lib-group", gi))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(header)
                    .child(body),
            );
        }
        out.push(sections.into_any_element());
        // Espacio para la barra de selección y los avisos.
        out.push(div().flex_none().h(px(96.)).into_any_element());
        out
    }

    fn toolbar(&mut self, th: &Theme, count: usize, cx: &mut Context<Self>) -> Div {
        let kind = match self.gallery.kind {
            Kind::All => 0,
            Kind::Replays => 1,
            Kind::Cuts => 2,
            Kind::Photos => 3,
        };
        let kinds = self.segmented(
            th,
            "lib-kind",
            vec![
                tr!("Todo", "All").into(),
                "Replays".into(),
                tr!("Recortes", "Trims").into(),
                tr!("Pantallazos", "Screenshots").into(),
            ],
            kind,
            false,
            34.,
            12.,
            false,
            |this, i| {
                this.gallery.kind = [Kind::All, Kind::Replays, Kind::Cuts, Kind::Photos][i];
            },
            cx,
        );
        let field = self.gallery.search.clone();
        let search = self
            .search_box(
                th,
                "lib-search",
                &field,
                self.gallery.search_focused,
                tr!("Buscar por juego o archivo", "Search by game or file"),
                cx,
            )
            .flex_basis(px(340.))
            .min_w(px(200.));

        let open = self.gallery.menu.clone();
        let game_label = self
            .gallery
            .game
            .clone()
            .unwrap_or_else(|| tr!("Todos los juegos", "All games").into());
        let games_button = ghost(th, "lib-games")
            .h(px(44.))
            .pl(px(14.))
            .pr(px(12.))
            .gap(px(10.))
            .rounded(px(14.))
            .text_size(px(13.))
            .child(icon("game", 17., th.secondary))
            .child(div().max_w(px(200.)).truncate().child(game_label))
            .child(icon("chev", 15., th.muted))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Games, cx)));
        let mut games = div().relative().child(games_button);
        if open == Some(Menu::Games) {
            let mut counts: HashMap<String, usize> = HashMap::new();
            for e in self.gallery.live() {
                *counts.entry(e.game.clone()).or_default() += 1;
            }
            let mut names: Vec<_> = counts.into_iter().collect();
            names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let all = self.gallery.live().count();
            let mut menu = menu_box(th, 280.);
            let options =
                std::iter::once((None, tr!("Todos los juegos", "All games").to_string(), all))
                    .chain(names.into_iter().map(|(n, c)| (Some(n.clone()), n, c)));
            for (i, (value, label, count)) in options.enumerate() {
                let on = self.gallery.game == value;
                menu = menu.child(
                    menu_item(th, ("lib-game", i))
                        .child(div().flex_1().min_w(px(0.)).truncate().child(label))
                        .child(widgets::mono_text(count.to_string(), 11., th.muted))
                        .child(
                            div()
                                .opacity(if on { 1. } else { 0. })
                                .child(icon("check", 15., th.accent)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.gallery.game = value.clone();
                            this.gallery.menu = None;
                            cx.notify();
                        })),
                );
            }
            let menu = menu
                .id("lib-games-menu")
                .max_h(px(320.))
                .overflow_y_scroll()
                .on_mouse_down_out(
                    cx.listener(|this, _, _, cx| this.dismiss_menu(Menu::Games, cx)),
                );
            games = games.child(
                div().absolute().top(px(52.)).right_0().child(
                    deferred(
                        anchored()
                            .anchor(Corner::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(widgets::drop_in(menu)),
                    )
                    .with_priority(2),
                ),
            );
        }

        let sort_label = SORTS
            .iter()
            .find(|s| s.0 == self.gallery.sort)
            .map_or("", |s| s.1.get());
        let sort_button = ghost(th, "lib-sort")
            .h(px(44.))
            .pl(px(14.))
            .pr(px(12.))
            .gap(px(10.))
            .rounded(px(14.))
            .text_size(px(13.))
            .child(div().text_color(th.muted).child(tr!("Ordenar", "Sort")))
            .child(sort_label)
            .child(icon("chev", 15., th.muted))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Sort, cx)));
        let mut sort = div().relative().child(sort_button);
        if open == Some(Menu::Sort) {
            let mut menu = menu_box(th, 240.);
            for (i, (value, label)) in SORTS.iter().copied().enumerate() {
                let on = self.gallery.sort == value;
                menu = menu.child(
                    menu_item(th, ("lib-sort-item", i))
                        .child(div().flex_1().child(label.get()))
                        .child(
                            div()
                                .opacity(if on { 1. } else { 0. })
                                .child(icon("check", 15., th.accent)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.gallery.sort = value;
                            this.gallery.menu = None;
                            cx.notify();
                        })),
                );
            }
            sort = sort.child(
                div().absolute().top(px(52.)).right_0().child(
                    deferred(
                        anchored()
                            .anchor(Corner::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(widgets::drop_in(menu.on_mouse_down_out(
                                cx.listener(|this, _, _, cx| this.dismiss_menu(Menu::Sort, cx)),
                            ))),
                    )
                    .with_priority(2),
                ),
            );
        }

        let only = self.gallery.only_favorites;
        let favorites = ghost(th, "lib-favorites")
            .h(px(44.))
            .pl(px(12.))
            .pr(px(14.))
            .gap(px(8.))
            .rounded(px(14.))
            .text_size(px(13.))
            .when(only, |d| {
                d.border_color(th.accent)
                    .bg(th.accent_soft)
                    .text_color(th.accent_text)
            })
            .child(icon(
                if only { "star_on" } else { "star" },
                16.,
                if only { th.accent } else { th.secondary },
            ))
            .child(tr!("Favoritos", "Favorites"))
            .child(widgets::mono_text(
                count.to_string(),
                11.,
                if only { th.accent_text } else { th.muted },
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.gallery.only_favorites = !this.gallery.only_favorites;
                cx.notify();
            }));
        let view = self.view_toggle(th, cx);
        // Los controles son translúcidos: sin este fondo, el de la ventana tapa sus textos.
        let solid = || div().flex_none().rounded(px(14.)).bg(th.card);
        div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .mb(px(36.))
            .child(search)
            .child(solid().w(px(400.)).child(kinds))
            .child(solid().child(favorites))
            .child(solid().child(games))
            .child(div().flex_1())
            .child(solid().child(sort))
            .child(solid().child(view))
    }

    /// Cuadrícula o lista: dos iconos con el mismo indicador que los demás segmentos.
    fn view_toggle(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let list = self.prefs.library_list;
        let on = usize::from(list);
        let mark = self
            .seg
            .entry("lib-view")
            .or_insert_with(|| super::motion::Spring::new(on as f32));
        let at = mark.toward(on as f32, &mut self.beat);
        let button = |i: usize, name: &'static str, cx: &mut Context<Self>| {
            let active = i == on;
            let color = widgets::tint(th.secondary, th.chip_on_text, super::motion::near(at, i));
            let hover = th.text;
            div()
                .id(("lib-view", i))
                .tab_stop(true)
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h(px(34.))
                .cursor_pointer()
                .child(icon(name, 17., color))
                .when(!active, move |d| d.hover(move |s| s.text_color(hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.prefs.library_list = i == 1;
                    this.persist();
                    cx.notify();
                }))
        };
        div()
            .relative()
            .flex_none()
            .w(px(92.))
            .p(px(4.))
            .rounded(px(14.))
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
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .w(relative(0.5))
                            .left(relative(at / 2.))
                            .rounded(px(10.))
                            .bg(th.chip_on),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(button(0, "grid", cx))
                    .child(button(1, "list", cx)),
            )
    }

    fn clip_menu(&self, th: &Theme, path: &Path, cx: &mut Context<Self>) -> Div {
        let path = &path.to_path_buf();
        let photo = self.is_photo(path);
        let item =
            |id: &'static str, name: &'static str, label: &'static str, key: &'static str| {
                menu_item(th, id)
                    .child(icon(name, 16., th.secondary))
                    .child(div().flex_1().child(label))
                    .child(widgets::mono_text(key, 11., th.muted))
            };
        let p = path.clone();
        let play = if photo {
            item("lib-m-play", "expand", tr!("Ver", "View"), "Enter")
        } else {
            item("lib-m-play", "play", tr!("Reproducir", "Play"), "Enter")
        }
        .on_click(
            cx.listener(move |this, _, window, cx| this.open_viewer(&p, Mode::Play, window, cx)),
        );
        let p = path.clone();
        let trim = item(
            "lib-m-trim",
            "scissors",
            if photo {
                tr!("Recortar", "Crop")
            } else {
                tr!("Recorte rápido", "Quick trim")
            },
            "R",
        )
        .on_click(
            cx.listener(move |this, _, window, cx| this.open_viewer(&p, Mode::Trim, window, cx)),
        );
        let p = path.clone();
        let edit = item(
            "lib-m-editor",
            "external",
            tr!("Abrir en el editor", "Open in editor"),
            "E",
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.gallery.menu = None;
            this.open_editor(&p, cx);
        }));
        let p = path.clone();
        let on = self.gallery.favorites.contains(path);
        let favorite = menu_item(th, "lib-m-favorite")
            .child(icon(
                if on { "star_on" } else { "star" },
                16.,
                if on { th.accent } else { th.secondary },
            ))
            .child(div().flex_1().child(if on {
                tr!("Quitar de favoritos", "Remove from favorites")
            } else {
                tr!("Añadir a favoritos", "Add to favorites")
            }))
            .child(widgets::mono_text("F", 11., th.muted))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.gallery.menu = None;
                this.toggle_favorite(&p, cx);
            }));
        let p = path.clone();
        let rename = item("lib-m-rename", "pencil", tr!("Renombrar…", "Rename…"), "F2")
            .on_click(cx.listener(move |this, _, window, cx| this.ask_rename(&p, window, cx)));
        let p = path.clone();
        let discord = item(
            "lib-m-discord",
            "discord",
            tr!("Copiar para Discord", "Copy for Discord"),
            "20 MB",
        )
        .on_click(cx.listener(move |this, _, _, cx| this.copy_for_discord(&p, None, cx)));
        let p = path.clone();
        let copy = item(
            "lib-m-copy",
            "copy",
            tr!("Copiar archivo", "Copy file"),
            if photo { "" } else { "Ctrl C" },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.gallery.menu = None;
            this.copy_files(vec![p.clone()], cx);
        }));
        let p = path.clone();
        let image = item(
            "lib-m-image",
            "camera",
            tr!("Copiar imagen", "Copy image"),
            "Ctrl C",
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.gallery.menu = None;
            this.copy_photo(p.clone(), cx);
            cx.notify();
        }));
        let p = path.clone();
        let reveal = item(
            "lib-m-reveal",
            "folder",
            tr!("Mostrar en la carpeta", "Show in folder"),
            "",
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.gallery.menu = None;
            this.reveal_files(vec![p.clone()]);
            cx.notify();
        }));
        let p = path.clone();
        let danger_hover = th.danger_soft();
        let delete = div()
            .id("lib-m-delete")
            .flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(11.))
            .text_size(px(13.))
            .text_color(th.danger())
            .cursor_pointer()
            .hover(move |s| s.bg(danger_hover))
            .child(icon("trash", 16., th.danger()))
            .child(div().flex_1().child(tr!("Eliminar", "Delete")))
            .child(widgets::mono_text(tr!("Supr", "Del"), 11., th.muted))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.ask_delete(vec![p.clone()], cx);
            }));
        let menu = Menu::Clip(path.clone());
        menu_box(th, 264.)
            .child(play)
            .child(trim)
            .when(!photo, |d| d.child(edit))
            .child(menu_line(th))
            .child(favorite)
            .child(rename)
            .child(menu_line(th))
            .when(photo, |d| d.child(image))
            .child(copy)
            .when(!photo, |d| d.child(discord))
            .child(reveal)
            .child(menu_line(th))
            .child(delete)
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                this.dismiss_menu(menu.clone(), cx);
            }))
    }

    /// Estrella de favorito: en la cuadrícula aparece con el mouse encima o si ya lo es.
    fn star(&self, th: &Theme, path: &Path, shown: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.gallery.favorites.contains(path);
        let hover = th.ink(0.06);
        let p = path.to_path_buf();
        div()
            .id(SharedString::from(format!("lib-star-{}", path.display())))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(34.))
            .h(px(34.))
            .rounded(px(11.))
            .cursor_pointer()
            .opacity(if on || shown { 1. } else { 0. })
            .hover(move |s| s.bg(hover))
            .child(icon(
                if on { "star_on" } else { "star" },
                18.,
                if on { th.accent } else { th.muted },
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_favorite(&p, cx);
            }))
    }

    fn kebab(&self, th: &Theme, path: &Path, open: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = &path.to_path_buf();
        let hover = th.ink(0.06);
        let p = path.clone();
        div()
            .id(SharedString::from(format!("lib-kebab-{}", path.display())))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(34.))
            .h(px(34.))
            .rounded(px(11.))
            .cursor_pointer()
            .when(open, |d| d.bg(th.ink(0.08)))
            .hover(move |s| s.bg(hover))
            .child(icon("dots", 18., if open { th.text } else { th.muted }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_menu(Menu::Clip(p.clone()), cx);
            }))
    }

    /// El menú de un clip, anclado bajo los tres puntos. Si no cabe abajo, GPUI lo
    /// abre hacia arriba.
    fn anchored_menu(
        &self,
        th: &Theme,
        path: &Path,
        right: f32,
        lift: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .absolute()
            .right(px(right))
            .top(relative(1.))
            .mt(px(lift))
            .child(
                deferred(
                    anchored()
                        .anchor(Corner::TopRight)
                        .child(widgets::drop_in(self.clip_menu(th, path, cx))),
                )
                .with_priority(2),
            )
    }

    /// Mouse sobre la miniatura: recorre el clip.
    fn thumb_events(
        &mut self,
        el: Stateful<Div>,
        entry: &Arc<Entry>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let path = &entry.path;
        let area = self.gallery.areas.entry(path.clone()).or_default().clone();
        let measure = area.clone();
        let p = entry.clone();
        let q = path.clone();
        el.child(
            canvas(move |bounds, _, _| measure.set(bounds), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
            let b = area.get();
            if b.contains(&ev.position) && f32::from(b.size.width) > 0. {
                let x = f32::from(ev.position.x - b.left()) / f32::from(b.size.width);
                this.scrub_to(&p, x, cx);
            }
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.gallery.sel.is_empty() {
                this.open_viewer(&q, Mode::Play, window, cx);
            } else {
                this.toggle_sel(&q, cx);
            }
        }))
    }

    fn clip_card(
        &mut self,
        th: &Theme,
        entry: &Arc<Entry>,
        card_w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = entry.path.clone();
        let sel = self.gallery.sel.contains(&path);
        let selecting = !self.gallery.sel.is_empty();
        let menu_open = self.gallery.menu == Some(Menu::Clip(path.clone()));
        let hover = self.gallery.hover.as_ref() == Some(&path) || menu_open;
        let photo = entry.is_photo();
        let scrubbing = hover && !menu_open && !photo && self.prefs.hover_preview;
        let x = if scrubbing { self.gallery.x } else { 0.35 };
        let image = self
            .gallery
            .scrubbed
            .as_ref()
            .filter(|(p, _)| scrubbing && p == &path)
            .map(|(_, i)| i.clone())
            .or_else(|| self.gallery.posters.get(&path).cloned());
        let border = if sel {
            hexa(theme::ACCENT, 0.65)
        } else if hover {
            th.ink(0.16)
        } else {
            th.card_border
        };
        let thumb_h = if card_w > 0. {
            gpui::px(((card_w - 2. * 10. * theme::scale() - 2.) * 9. / 16.).max(40.))
        } else {
            px(150.)
        };
        let primary = if selecting {
            if sel {
                tr!("Quitar de la selección", "Deselect")
            } else {
                tr!("Seleccionar", "Select")
            }
        } else if photo {
            tr!("Ver", "View")
        } else {
            tr!("Reproducir", "Play")
        };
        let label = scrubbing || (photo && hover && !menu_open);
        let time_text = if scrubbing {
            format!(
                "{} / {}",
                library::clock(f64::from(x) * entry.dur()),
                library::clock(entry.dur())
            )
        } else {
            library::clock(entry.dur())
        };
        let p = path.clone();
        let job = self.gallery.jobs.get(&path).map(|job| {
            let white = hex(0xF2F2EF);
            div()
                .absolute()
                .left(px(10.))
                .right(px(10.))
                .bottom(px(10.))
                .flex()
                .flex_col()
                .gap(px(9.))
                .pt(px(11.))
                .px(px(12.))
                .pb(px(12.))
                .rounded(px(12.))
                .bg(hexa(0x080808, 0.84))
                .border_1()
                .border_color(hexa(0xFAFAF7, 0.12))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white)
                        .child(if job.done.is_some() {
                            icon("check", 15., th.accent)
                        } else {
                            icon("discord", 15., white)
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .child(job.short_text()),
                        )
                        .child(widgets::mono_text(job.amount(), 11., hex(0xD6D6D2)).flex_none()),
                )
                .child(job.bar(hexa(0xFAFAF7, 0.14), th.accent))
        });
        let thumb = div()
            .id(SharedString::from(format!("lib-thumb-{}", path.display())))
            .relative()
            .w_full()
            .h(thumb_h)
            .rounded(px(14.))
            .overflow_hidden()
            .bg(hex(0x050505))
            .cursor_pointer()
            .child(frame(image, 14.))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hexa(0x080808, if hover { 0.28 } else { 0. }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(34.))
                            .px(px(14.))
                            .rounded(px(11.))
                            .bg(hexa(0x080808, 0.8))
                            .border_1()
                            .border_color(hexa(0xFAFAF7, 0.14))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex(0xF2F2EF))
                            .opacity(if label { 1. } else { 0. })
                            .mt(px(if label { 0. } else { 6. }))
                            .when(!selecting, |d| {
                                let name = if photo { "expand" } else { "play" };
                                d.child(icon(name, 13., hex(0xF2F2EF)))
                            })
                            .child(primary),
                    ),
            )
            .when(scrubbing, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(x))
                        .ml(gpui::px(-1.))
                        .w(gpui::px(2.))
                        .bg(th.accent),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("lib-chk-{}", path.display())))
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .opacity(if selecting || hover { 1. } else { 0. })
                    .child(checkbox(th, sel, true, false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_sel(&p, cx);
                    })),
            )
            .when(photo, |d| {
                d.child(
                    div().absolute().top(px(12.)).right(px(12.)).child(
                        chip(tr!("Pantallazo", "Screenshot"), false)
                            .px(px(9.))
                            .child(icon("camera", 12., hex(0xF2F2EF))),
                    ),
                )
            })
            .when(entry.cut, |d| {
                d.child(div().absolute().top(px(12.)).right(px(12.)).child(
                    chip(tr!("Recorte", "Trim"), false).px(px(9.)).child(icon(
                        "scissors",
                        12.,
                        hex(0xF2F2EF),
                    )),
                ))
            })
            .when(job.is_none(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .bottom(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        // Al recorrer el clip, la hora ocupa más ancho: la resolución se
                        // oculta para que no se salga de la miniatura.
                        .when(!scrubbing, |d| {
                            d.child(chip(entry.quality(), true).text_color(hex(0xD6D6D2)))
                        })
                        .when(!photo, |d| {
                            d.child(
                                chip(time_text, true)
                                    .ml_auto()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(scrubbing, |d| d.bg(th.accent).text_color(hex(0x0A0A0B))),
                            )
                        }),
                )
            })
            .children(job);
        let thumb = self.thumb_events(thumb, entry, cx);
        let meta = format!(
            "{:02}:{:02} · {}",
            entry.when.hour,
            entry.when.minute,
            library::size(entry.bytes)
        );
        let fresh = self.gallery.is_new(entry);
        let info = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(6.))
            .pr(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w(px(0.))
                            .when(fresh, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .w(px(7.))
                                        .h(px(7.))
                                        .rounded_full()
                                        .bg(th.accent),
                                )
                            })
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.game.clone()),
                            ),
                    )
                    .child(widgets::mono_text(meta, 11., th.muted).truncate()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(self.star(th, &path, hover, cx))
                    .child(self.kebab(th, &path, menu_open, cx)),
            );
        let hp = path.clone();
        div()
            .id(SharedString::from(format!("lib-card-{}", path.display())))
            .relative()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(10.))
            .px(px(10.))
            .pb(px(14.))
            .rounded(px(22.))
            .border_1()
            .border_color(border)
            .bg(if sel {
                hexa(theme::ACCENT, 0.07)
            } else {
                th.card
            })
            .when(hover, |d| d.shadow_lg())
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside {
                    if this.gallery.hover.as_ref() != Some(&hp) {
                        this.gallery.hover = Some(hp.clone());
                        this.gallery.x = 0.35;
                        cx.notify();
                    }
                } else if this.gallery.hover.as_ref() == Some(&hp) {
                    this.gallery.hover = None;
                    cx.notify();
                }
            }))
            .child(thumb)
            .child(info)
            .when(menu_open, |d| {
                d.child(self.anchored_menu(th, &path, 8., -10., cx))
            })
            .into_any_element()
    }

    fn clip_row(&mut self, th: &Theme, entry: &Arc<Entry>, cx: &mut Context<Self>) -> AnyElement {
        let path = entry.path.clone();
        let sel = self.gallery.sel.contains(&path);
        let selecting = !self.gallery.sel.is_empty();
        let menu_open = self.gallery.menu == Some(Menu::Clip(path.clone()));
        let hover = self.gallery.hover.as_ref() == Some(&path) || menu_open;
        let photo = entry.is_photo();
        let scrubbing = hover && !menu_open && !photo && self.prefs.hover_preview;
        let x = if scrubbing { self.gallery.x } else { 0.35 };
        let image = self
            .gallery
            .scrubbed
            .as_ref()
            .filter(|(p, _)| scrubbing && p == &path)
            .map(|(_, i)| i.clone())
            .or_else(|| self.gallery.posters.get(&path).cloned());
        // La columna es angosta: al recorrer muestra solo el punto, en naranja.
        let time_text = if photo {
            "—".into()
        } else if scrubbing {
            library::clock(f64::from(x) * entry.dur())
        } else {
            library::clock(entry.dur())
        };
        let p = path.clone();
        let thumb = div()
            .id(SharedString::from(format!("lib-rthumb-{}", path.display())))
            .relative()
            .flex_none()
            .w(px(120.))
            .h(px(67.5))
            .rounded(px(10.))
            .overflow_hidden()
            .bg(hex(0x050505))
            .cursor_pointer()
            .child(frame(image, 10.))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hexa(0x080808, if hover { 0.35 } else { 0. }))
                    .when(scrubbing && !selecting, |d| {
                        d.child(icon("play", 15., hex(0xF2F2EF)))
                    }),
            )
            .when(scrubbing, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(x))
                        .ml(gpui::px(-1.))
                        .w(gpui::px(2.))
                        .bg(th.accent),
                )
            });
        let thumb = self.thumb_events(thumb, entry, cx);
        let fresh = self.gallery.is_new(entry);
        let detail = match self.gallery.jobs.get(&path) {
            Some(job) => div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_w(px(0.))
                .child(if job.done.is_some() {
                    icon("check", 14., th.accent)
                } else {
                    icon("discord", 14., th.secondary)
                })
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(th.body())
                        .child(job.text()),
                )
                .child(job.bar(th.ink(0.10), th.accent).w(px(120.)).flex_none())
                .child(widgets::mono_text(job.amount(), 11., th.muted).flex_none()),
            None => widgets::mono_text(entry.file.clone(), 11., th.muted).truncate(),
        };
        let tag = if photo {
            Some(("camera", tr!("Pantallazo", "Screenshot")))
        } else {
            entry.cut.then_some(("scissors", tr!("Recorte", "Trim")))
        };
        let cell = |text: String, w: f32, color: Hsla| {
            widgets::mono_text(text, 12., color)
                .w(px(w))
                .flex_none()
                .whitespace_nowrap()
        };
        let hp = path.clone();
        div()
            .id(SharedString::from(format!("lib-row-{}", path.display())))
            .relative()
            .flex()
            .items_center()
            .gap(px(20.))
            .py(px(10.))
            .pl(px(16.))
            .pr(px(12.))
            .rounded(px(18.))
            .border_1()
            .border_color(if sel {
                hexa(theme::ACCENT, 0.65)
            } else if hover {
                th.ink(0.10)
            } else {
                hexa(0, 0.)
            })
            .bg(if sel {
                hexa(theme::ACCENT, 0.07)
            } else if hover {
                th.ink(0.03)
            } else {
                hexa(0, 0.)
            })
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside {
                    if this.gallery.hover.as_ref() != Some(&hp) {
                        this.gallery.hover = Some(hp.clone());
                        this.gallery.x = 0.35;
                        cx.notify();
                    }
                } else if this.gallery.hover.as_ref() == Some(&hp) {
                    this.gallery.hover = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id(SharedString::from(format!("lib-rchk-{}", path.display())))
                    .flex_none()
                    .cursor_pointer()
                    .child(checkbox(th, sel, false, selecting || hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_sel(&p, cx))),
            )
            .child(thumb)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w(px(0.))
                            .when(fresh, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .w(px(7.))
                                        .h(px(7.))
                                        .rounded_full()
                                        .bg(th.accent),
                                )
                            })
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.game.clone()),
                            )
                            .when_some(tag, |d, (name, text)| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(5.))
                                        .h(px(20.))
                                        .px(px(7.))
                                        .rounded(px(7.))
                                        .bg(th.ink(0.06))
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(th.secondary)
                                        .child(icon(name, 11., th.secondary))
                                        .child(text),
                                )
                            }),
                    )
                    .child(detail),
            )
            .child(cell(
                time_text,
                64.,
                if scrubbing {
                    th.accent_text
                } else if photo {
                    th.muted
                } else {
                    th.body()
                },
            ))
            .child(cell(entry.quality(), 112., th.secondary))
            .child(cell(library::size(entry.bytes), 76., th.secondary))
            .child(cell(
                format!("{:02}:{:02}", entry.when.hour, entry.when.minute),
                52.,
                th.secondary,
            ))
            .child(self.star(th, &path, true, cx))
            .child(self.kebab(th, &path, menu_open, cx))
            .when(menu_open, |d| {
                d.child(self.anchored_menu(th, &path, 10., -6., cx))
            })
            .into_any_element()
    }

    fn no_results(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let q = self.gallery.search.read(cx).text().trim().to_string();
        let no_favorites = self.gallery.only_favorites && self.gallery.favorites.is_empty();
        let photos = self.gallery.kind == Kind::Photos;
        let no_photos = photos && !self.gallery.live().any(|e| e.is_photo());
        let what = if photos {
            tr!("pantallazo", "screenshot")
        } else {
            "clip"
        };
        let title = if no_photos {
            tr!(
                "Todavía no tienes pantallazos",
                "You don't have any screenshots yet"
            )
            .to_string()
        } else if no_favorites {
            tr!(
                "Todavía no tienes favoritos",
                "You don't have any favorites yet"
            )
            .to_string()
        } else if q.is_empty() {
            trf!(
                "Ningún {what} con estos filtros",
                "No {what}s match these filters"
            )
        } else {
            trf!("Ningún {what} coincide con «{q}»", "No {what}s match “{q}”")
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .py(px(88.))
            .px(px(24.))
            .child(
                widgets::halo(th)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .p(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(52.))
                            .h(px(52.))
                            .rounded(px(16.))
                            .bg(th.ghost_bg)
                            .border_1()
                            .border_color(th.ink(0.08))
                            .child(icon(
                                if no_photos {
                                    "camera"
                                } else if no_favorites {
                                    "star"
                                } else {
                                    "search"
                                },
                                22.,
                                th.secondary,
                            )),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_center()
                            .text_size(px(14.))
                            .line_height(relative(1.6))
                            .text_color(th.secondary)
                            .child(if no_photos {
                                tr!("Activa el atajo de pantallazos en Ajustes › Atajos, dentro de la ventana principal, y los que saques aparecen aquí.", "Turn on the screenshot shortcut in Settings › Shortcuts, in the main window, and the ones you take will show up here.")
                            } else if no_favorites {
                                tr!("Marca la estrella de un clip para tenerlo a mano aquí. Los favoritos no se borran al llegar al límite de espacio.", "Star a clip to keep it handy here. Favorites aren't deleted when you reach the storage limit.")
                            } else {
                                tr!("Prueba con otro nombre de juego o de archivo, o quita los filtros para ver toda la biblioteca.", "Try another game or file name, or clear the filters to see your whole library.")
                            }),
                    )
                    .child(
                        ghost(th, "lib-clear")
                            .mt(px(8.))
                            .h(px(42.))
                            .px(px(16.))
                            .rounded(px(13.))
                            .text_size(px(13.))
                            .child(icon("x", 14., th.secondary))
                            .child(tr!("Quitar filtros", "Clear filters"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.gallery.search.update(cx, |f, cx| f.set(String::new(), cx));
                                this.gallery.kind = Kind::All;
                                this.gallery.game = None;
                                this.gallery.only_favorites = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn empty_library(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let slot = self.tape_slot.clone();
        let key = self.state.hotkey.label();
        let folder = widgets::short_path(&self.state.directory, 64);
        div().flex().justify_center().pt(px(24.)).child(
            widgets::card(th)
                .w_full()
                .max_w(px(640.))
                .p(px(32.))
                .gap(px(14.))
                .child(
                    div()
                        .relative()
                        .h(px(112.))
                        .mb(px(14.))
                        .rounded(px(16.))
                        .overflow_hidden()
                        .bg(th.field)
                        .border_1()
                        .border_color(th.field_border)
                        .child(
                            canvas(
                                move |bounds, window, _| {
                                    if slot.get() != Some(bounds) {
                                        slot.set(Some(bounds));
                                        window.refresh();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                )
                .child(
                    widgets::mono_text(tr!("REPLAY GRABANDO", "REPLAY RECORDING"), 11., th.muted)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    div()
                        .text_size(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.15))
                        .child(tr!("Tu biblioteca está vacía", "Your library is empty")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(14.))
                        .line_height(relative(1.6))
                        .text_color(th.secondary)
                        .child(tr!("Cut ya está guardando los últimos minutos en segundo plano. Pulsa", "Cut is already keeping the last few minutes in the background. Press"))
                        .child(
                            div()
                                .font_family(theme::mono())
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .px(px(7.))
                                .py(px(1.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(th.cap_border)
                                .text_color(th.text)
                                .child(key),
                        )
                        .child(tr!("después de una buena jugada y el clip aparece aquí en cuanto termina de escribirse.", "after a great play and the clip shows up here as soon as it's written.")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .mt(px(12.))
                        .child(
                            cta(th, "lib-go-capture")
                                .gap(px(10.))
                                .h(px(46.))
                                .px(px(18.))
                                .rounded(px(14.))
                                .text_size(px(14.))
                                .child(icon("wave", 17., th.on_accent))
                                .child(tr!("Ir a Captura", "Go to Capture"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_tab(Tab::Capture, cx);
                                })),
                        )
                        .child(
                            ghost(th, "lib-open-folder")
                                .gap(px(10.))
                                .h(px(46.))
                                .px(px(16.))
                                .rounded(px(14.))
                                .text_size(px(13.))
                                .child(icon("folder", 17., th.secondary))
                                .child(tr!("Abrir carpeta de clips", "Open clips folder"))
                                .on_click(cx.listener(|this, _, _, _| {
                                    let _ = crate::export_folder::open(&this.state.directory);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .mt(px(10.))
                        .pt(px(20.))
                        .border_t_1()
                        .border_color(th.line)
                        .child(icon("folder", 15., th.muted))
                        .child(widgets::mono_text(folder, 11., th.muted).truncate()),
                ),
        )
    }

    // ---------- fuera de la Biblioteca ----------

    /// La página actual muestra clips: la Biblioteca o Captura en una ventana ancha.
    pub(super) fn gallery_shown(&self) -> bool {
        self.tab == Tab::Library || (self.tab == Tab::Capture && self.wide)
    }

    /// Los últimos clips, en Captura cuando sobra ancho.
    pub(super) fn recent_clips(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        const SHOWN: usize = library::RECENT;
        self.gallery.posters_dirty = true;
        self.gallery.wanted.clear();
        self.gallery.drawn.clear();
        let recent: Vec<_> = self.gallery.live().take(SHOWN).cloned().collect();
        self.want_posters(&recent);
        let more = th.text;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(widgets::h2(tr!("Últimos clips", "Latest clips")))
            .child(
                div()
                    .id("recent-all")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(more))
                    .child(tr!("Ver la Biblioteca", "View Library"))
                    .child(icon("chevr", 13., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Library, cx))),
            );
        let base = widgets::card(th).flex_none().p(px(24.)).gap(px(18.));
        if recent.is_empty() {
            let text = if self.gallery.loaded {
                trf!(
                    "Todavía no hay ninguno. Pulsa {} después de una buena jugada y aparece aquí.",
                    "Nothing here yet. Press {} after a great play and it will show up here.",
                    self.state.hotkey.label()
                )
            } else {
                tr!("Leyendo tus clips…", "Reading your clips…").to_string()
            };
            return base.child(header).child(
                div()
                    .py(px(28.))
                    .text_size(px(13.))
                    .text_color(th.muted)
                    .child(text),
            );
        }
        let empty = SHOWN - recent.len();
        let today = Local::now();
        let cards = recent.into_iter().enumerate().map(|(i, entry)| {
            let path = entry.path.clone();
            let edge = th.ink(0.3);
            let image = self.gallery.posters.get(&path).cloned();
            div()
                .id(("recent-clip", i))
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .cursor_pointer()
                .child(
                    // Alto de 16:9: el relleno es relativo al ancho.
                    div()
                        .relative()
                        .w_full()
                        .pb(relative(9. / 16.))
                        .rounded(px(14.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(th.card_border)
                        .hover(move |s| s.border_color(edge))
                        .bg(hex(0x050505))
                        .child(frame(image, 14.))
                        .child(
                            div().absolute().right(px(10.)).bottom(px(10.)).child(
                                chip(library::clock(entry.dur()), true)
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                        ),
                )
                .child(
                    div()
                        .px(px(2.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(entry.game.clone()),
                        )
                        .child(
                            widgets::mono_text(
                                format!(
                                    "{} · {}",
                                    library::when_label(entry.when, today),
                                    library::size(entry.bytes)
                                ),
                                11.,
                                th.muted,
                            )
                            .truncate(),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_viewer(&path, Mode::Play, window, cx);
                }))
        });
        let row = div()
            .flex()
            .gap(px(16.))
            .children(cards)
            .children((0..empty).map(|_| div().flex_1().min_w(px(0.))));
        base.child(header).child(row)
    }

    /// Qué está pasando con "Copiar para Discord" y qué hacer al terminar. Se ve en todas
    /// las pestañas y se queda hasta cerrarla.
    pub(super) fn share_card(&mut self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let share = self.gallery.share.as_ref()?;
        let progress = self
            .gallery
            .jobs
            .get(&share.clip)
            .map_or(0., |job| job.progress);
        let failed = matches!(share.state, Shared::Failed(_));
        let (title, detail): (String, String) = match &share.state {
            Shared::Working => (
                tr!("Preparando la copia para Discord", "Preparing the copy for Discord").into(),
                tr!("Es una copia de menos de 20 MB; tu clip original no cambia. Puedes seguir usando Cut.", "It's a copy under 20 MB; your original clip doesn't change. You can keep using Cut.")
                    .into(),
            ),
            Shared::Ready(_, _) => (
                tr!("Copia lista: pégala en Discord", "Copy ready: paste it in Discord").into(),
                tr!("Ya está en el portapapeles. Abre el chat y pulsa:", "It's on your clipboard. Open the chat and press:").into(),
            ),
            Shared::Failed(error) => (tr!("No se pudo preparar la copia", "Couldn't prepare the copy").into(), error.clone()),
        };
        let button = |id: &'static str, name: &'static str, text: &'static str| {
            ghost(th, id)
                .flex_1()
                .justify_center()
                .h(px(38.))
                .rounded(px(12.))
                .text_size(px(12.))
                .child(icon(name, 14., th.secondary))
                .child(text)
        };
        let body = match &share.state {
            Shared::Working => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(th.ink(0.10))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((progress as f32).clamp(0.03, 1.)))
                                    .rounded_full()
                                    .bg(th.accent),
                            ),
                    )
                    .child(
                        widgets::mono_text(
                            trf!("{:.0} %", "{:.0}%", progress * 100.),
                            12.,
                            th.text,
                        )
                        .w(px(42.))
                        .text_right(),
                    )
                    .child(
                        div()
                            .id("share-cancel")
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(th.secondary)
                            .underline()
                            .child(tr!("Cancelar", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_share(cx))),
                    ),
            ),
            Shared::Ready(file, bytes) => {
                let (again, shown) = (file.clone(), file.clone());
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(widgets::kbd(th, "Ctrl", false))
                                .child(div().text_color(th.muted).child("+"))
                                .child(widgets::kbd(th, "V", false))
                                .child(
                                    widgets::mono_text(small_size(*bytes), 12., th.muted).ml_auto(),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    button(
                                        "share-again",
                                        "copy",
                                        tr!("Copiar otra vez", "Copy again"),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.copy_files(vec![again.clone()], cx);
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        "share-file",
                                        "folder",
                                        tr!("Ver el archivo", "Show file"),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, _| {
                                            this.reveal_files(vec![shown.clone()]);
                                        },
                                    )),
                                ),
                        ),
                )
            }
            Shared::Failed(_) => None,
        };
        let ready = matches!(share.state, Shared::Ready(..));
        let tile = if ready { th.accent } else { th.ink(0.08) };
        let sign = match (ready, failed) {
            (true, _) => icon("check", 18., th.on_accent),
            (_, true) => icon("alert", 18., th.danger()),
            _ => icon("discord", 18., th.text),
        };
        Some(
            div()
                .id("share-card")
                .occlude()
                .absolute()
                // A la derecha taparía Guardar clip.
                .left(px(112.))
                .bottom(px(24.))
                .w(px(400.))
                .p(px(18.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .rounded(px(20.))
                .bg(th.menu)
                .border_1()
                .border_color(if ready { th.accent } else { th.ghost_border })
                .shadow_2xl()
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
                                .size(px(36.))
                                .rounded(px(11.))
                                .bg(tile)
                                .child(sign),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(relative(1.5))
                                        .text_color(th.secondary)
                                        .child(detail),
                                ),
                        )
                        .when(ready || failed, |d| {
                            let hover = th.ghost_hover;
                            d.child(
                                div()
                                    .id("share-close")
                                    .flex_none()
                                    .p(px(5.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover))
                                    .child(icon("x", 13., th.muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.gallery.share = None;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .children(body)
                .with_animation(
                    "share-in",
                    Animation::new(Duration::from_millis(320)),
                    |el, d| {
                        let k = widgets::ease_out(d);
                        el.opacity(k).mb(px(-14. * (1. - k)))
                    },
                )
                .into_any_element(),
        )
    }

    fn cancel_share(&mut self, cx: &mut Context<Self>) {
        if let Some(share) = self.gallery.share.take()
            && let Some(job) = self.gallery.jobs.remove(&share.clip)
        {
            job.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    // ---------- capas sobre la página ----------

    pub(super) fn gallery_overlays(
        &mut self,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if self.tab != Tab::Library {
            return out;
        }
        let selecting = !self.gallery.sel.is_empty();
        let viewer = self.gallery.viewer.is_some() || self.gallery.photo.is_some();
        let confirm = self.gallery.confirm.is_some() || self.gallery.rename.is_some();
        let dock = || {
            div()
                .absolute()
                .left(px(98. + 14.))
                .right(px(40.))
                .bottom(px(28.))
                .flex()
                .justify_center()
        };
        if selecting && !confirm && !viewer {
            out.push(dock().child(self.selection_bar(th, cx)).into_any_element());
        } else if let Some(toast) = self.gallery.toast.as_ref().filter(|_| !viewer) {
            let undo = toast.undo;
            out.push(
                dock()
                    .child(
                        div()
                            .id("lib-toast")
                            .occlude()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .min_h(px(52.))
                            .py(px(10.))
                            .pl(px(18.))
                            .pr(px(12.))
                            .rounded(px(18.))
                            .bg(th.menu)
                            .border_1()
                            .border_color(th.ink(0.10))
                            .shadow_lg()
                            .text_size(px(13.))
                            .text_color(th.body())
                            .child(icon("check", 16., th.accent))
                            .child(toast.text.clone())
                            .when(undo, |d| {
                                d.child(
                                    div()
                                        .id("lib-undo")
                                        .px(px(6.))
                                        .cursor_pointer()
                                        .text_color(th.accent_text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .underline()
                                        .child(tr!("Deshacer", "Undo"))
                                        .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
                                )
                            })
                            .with_animation(
                                ("lib-toast-in", self.gallery.toast_gen as usize),
                                Animation::new(Duration::from_millis(450)),
                                |el, d| {
                                    let k = widgets::ease_out(d);
                                    el.opacity(k).mb(px(-16. * (1. - k)))
                                },
                            ),
                    )
                    .into_any_element(),
            );
        }
        if self.gallery.confirm.is_some() {
            out.push(self.confirm_dialog(th, cx).into_any_element());
        }
        if self.gallery.rename.is_some() {
            out.push(self.rename_dialog(th, cx).into_any_element());
        }
        out
    }

    fn rename_dialog(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(rename) = &self.gallery.rename else {
            return div();
        };
        let (_, error, same) = self.rename_state(rename, cx);
        let ready = error.is_none() && !same;
        let field = rename.field.clone();
        let photo = self.is_photo(&rename.path);
        let extension = rename
            .path
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_default();
        let edge = if error.is_some() {
            th.danger()
        } else {
            th.accent
        };
        let hint_color = if error.is_some() {
            th.danger()
        } else {
            th.muted
        };
        let hint = error.unwrap_or_else(|| {
            if same {
                tr!("Es el nombre actual.", "That's the current name.")
            } else {
                tr!("Enter guarda · Esc cancela", "Enter saves · Esc cancels")
            }
            .into()
        });
        let modal = div()
            .id("lib-rename")
            .occlude()
            .w_full()
            .max_w(px(520.))
            .p(px(28.))
            .rounded(px(26.))
            .bg(th.dialog())
            .border_1()
            .border_color(th.ghost_border)
            .shadow_lg()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.apply_rename(window, cx),
                    "escape" => this.close_rename(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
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
                            .size(px(46.))
                            .rounded(px(14.))
                            .bg(th.ink(0.05))
                            .border_1()
                            .border_color(th.ink(0.10))
                            .child(icon("pencil", 22., th.text)),
                    )
                    .child(
                        ghost(th, "lib-rename-x")
                            .size(px(34.))
                            .px(px(0.))
                            .justify_center()
                            .rounded(px(11.))
                            .child(icon("x", 15., th.secondary))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_rename(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.2))
                    .child(if photo {
                        tr!("Renombrar pantallazo", "Rename screenshot")
                    } else {
                        tr!("Renombrar clip", "Rename clip")
                    }),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(13.))
                    .line_height(relative(1.6))
                    .text_color(th.secondary)
                    .child(if photo {
                        tr!("El archivo también cambia de nombre en la carpeta. Los recortes que ya hiciste de este pantallazo no cambian.", "The file is renamed in its folder too. Crops you've already made from this screenshot don't change.")
                    } else {
                        tr!("El archivo también cambia de nombre en la carpeta. Los recortes que ya hiciste de este clip no cambian.", "The file is renamed in its folder too. Trims you've already made from this clip don't change.")
                    }),
            )
            .child(
                div()
                    .mt(px(24.))
                    .text_size(px(13.))
                    .text_color(th.secondary)
                    .child(tr!("Nombre del archivo", "File name")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(48.))
                    .mt(px(10.))
                    .px(px(16.))
                    .rounded(px(14.))
                    .bg(th.field)
                    .border_1()
                    .border_color(edge)
                    .font_family(theme::mono())
                    .text_size(px(13.))
                    .child(div().flex_1().min_w(px(0.)).h(px(22.)).child(field))
                    .child(div().text_color(th.muted).child(extension)),
            )
            .child(
                div()
                    .mt(px(10.))
                    .min_h(px(18.))
                    .text_size(px(12.))
                    .text_color(hint_color)
                    .child(hint),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(18.))
                    .child(
                        ghost(th, "lib-rename-cancel")
                            .flex_1()
                            .justify_center()
                            .h(px(46.))
                            .rounded(px(14.))
                            .text_size(px(13.))
                            .child(tr!("Cancelar", "Cancel"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_rename(window, cx)),
                            ),
                    )
                    .child(
                        cta(th, "lib-rename-ok")
                            .flex_1()
                            .h(px(46.))
                            .rounded(px(14.))
                            .text_size(px(13.))
                            .opacity(if ready { 1. } else { 0.45 })
                            .child(tr!("Renombrar", "Rename"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_rename(window, cx)),
                            ),
                    ),
            )
            .with_animation(
                "lib-rename-in",
                Animation::new(Duration::from_millis(450)),
                |el, d| {
                    let k = widgets::ease_out(d);
                    el.opacity(k).mt(px(16. * (1. - k)))
                },
            );
        div()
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

    fn selection_bar(&mut self, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.gallery.sel.len();
        let view = self.library_view(cx);
        let selected: HashSet<_> = self.gallery.sel.iter().collect();
        let entries = self
            .gallery
            .entries
            .iter()
            .filter(|e| selected.contains(&e.path));
        let (one, many) = noun(entries.clone());
        let bytes: u64 = entries.map(|e| e.bytes).sum();
        let all = !view.groups.is_empty()
            && view
                .groups
                .iter()
                .flat_map(|(group, _)| &group.items)
                .all(|e| selected.contains(&e.path));
        let tool = |id: &'static str, name: &'static str, label: &'static str| {
            ghost(th, id)
                .h(px(38.))
                .px(px(12.))
                .rounded(px(12.))
                .child(icon(name, 15., th.secondary))
                .child(label)
        };
        let danger_hover = th.danger_soft();
        let close_hover = th.ink(0.06);
        div()
            .id("lib-selbar")
            .occlude()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .py(px(10.))
            .pr(px(10.))
            .pl(px(20.))
            .rounded(px(20.))
            .bg(th.menu)
            .border_1()
            .border_color(th.ink(0.10))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(10.))
                    .mr(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(plural(
                                n,
                                &trf!("{one} seleccionado", "{one} selected"),
                                &trf!("{many} seleccionados", "{many} selected"),
                            )),
                    )
                    .child(widgets::mono_text(library::size(bytes), 11., th.muted).pb(px(1.))),
            )
            .child(
                div()
                    .id("lib-selall")
                    .flex()
                    .items_center()
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(th.secondary)
                    .hover(move |s| s.bg(close_hover))
                    .child(if all {
                        tr!("Quitar todos", "Clear all")
                    } else {
                        tr!("Seleccionar todo", "Select all")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.gallery.sel = if all {
                            Vec::new()
                        } else {
                            view.groups
                                .iter()
                                .flat_map(|(group, _)| &group.items)
                                .map(|e| e.path.clone())
                                .collect()
                        };
                        cx.notify();
                    })),
            )
            .child(div().w(px(1.)).h(px(22.)).bg(th.ink(0.08)))
            .child(
                tool("lib-sel-copy", "copy", tr!("Copiar", "Copy")).on_click(cx.listener(
                    |this, _, _, cx| {
                        let paths = this.gallery.sel.clone();
                        this.copy_any(paths, cx);
                    },
                )),
            )
            .child(
                tool(
                    "lib-sel-reveal",
                    "folder",
                    tr!("Mostrar en la carpeta", "Show in folder"),
                )
                .on_click(cx.listener(|this, _, _, _| {
                    let paths = this.gallery.sel.clone();
                    this.reveal_files(paths);
                })),
            )
            .child(
                div()
                    .id("lib-sel-delete")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(th.danger_edge())
                    .bg(th.danger_tint())
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(th.danger())
                    .hover(move |s| s.bg(danger_hover))
                    .child(icon("trash", 15., th.danger()))
                    .child(tr!("Eliminar", "Delete"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let paths = this.gallery.sel.clone();
                        this.ask_delete(paths, cx);
                    })),
            )
            .child(
                div()
                    .id("lib-sel-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(38.))
                    .h(px(38.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(close_hover))
                    .child(icon("x", 15., th.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.gallery.sel.clear();
                        cx.notify();
                    })),
            )
            .with_animation(
                "lib-selbar-in",
                Animation::new(Duration::from_millis(450)),
                |el, d| {
                    let k = widgets::ease_out(d);
                    el.opacity(k).mb(px(-16. * (1. - k)))
                },
            )
    }

    fn confirm_dialog(&mut self, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let paths = self.gallery.confirm.clone().unwrap_or_default();
        let items: Vec<_> = paths.iter().filter_map(|p| self.gallery.find(p)).collect();
        let n = items.len();
        let bytes: u64 = items.iter().map(|e| e.bytes).sum();
        let (one, many) = noun(&items);
        let title = if n == 1 {
            trf!("¿Eliminar este {one}?", "Delete this {one}?")
        } else {
            trf!("¿Eliminar {n} {many}?", "Delete {n} {many}?")
        };
        let body = trf!(
            "{} Liberas {} en el disco.",
            "{} This frees up {} on your disk.",
            if n == 1 {
                tr!(
                    "Va a la Papelera de reciclaje y sale de la biblioteca.",
                    "It goes to the Recycle Bin and leaves your library."
                )
            } else {
                tr!(
                    "Van a la Papelera de reciclaje y salen de la biblioteca.",
                    "They go to the Recycle Bin and leave your library."
                )
            },
            library::size(bytes)
        );
        let mut list = div()
            .mt(px(22.))
            .rounded(px(16.))
            .border_1()
            .border_color(th.card_border)
            .bg(th.field)
            .overflow_hidden();
        for (i, e) in items.iter().take(3).enumerate() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(13.))
                    .px(px(16.))
                    .when(i > 0, |d| d.border_t_1().border_color(th.line))
                    .child(icon(
                        if e.is_photo() { "camera" } else { "film" },
                        17.,
                        th.muted,
                    ))
                    .child(
                        widgets::mono_text(e.file.clone(), 12., th.body())
                            .flex_1()
                            .min_w(px(0.))
                            .truncate(),
                    )
                    .child(widgets::mono_text(library::size(e.bytes), 11., th.muted)),
            );
        }
        if n > 3 {
            list = list.child(
                div()
                    .py(px(12.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(th.line)
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child(trf!(
                        "y {}",
                        "and {}",
                        plural(
                            n - 3,
                            &trf!("{one} más", "more {one}"),
                            &trf!("{many} más", "more {many}"),
                        )
                    )),
            );
        }
        let danger = th.danger_fill();
        let danger_hover = th.danger_fill_hover();
        let modal = div()
            .id("lib-confirm")
            .occlude()
            .relative()
            .w_full()
            .max_w(px(480.))
            .p(px(28.))
            .rounded(px(26.))
            .bg(th.dialog())
            .border_1()
            .border_color(th.ghost_border)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(46.))
                            .h(px(46.))
                            .rounded(px(14.))
                            .bg(th.danger_tint())
                            .border_1()
                            .border_color(th.danger_edge())
                            .child(icon("trash", 22., th.danger())),
                    )
                    .child(
                        ghost(th, "lib-confirm-x")
                            .w(px(34.))
                            .h(px(34.))
                            .px(px(0.))
                            .justify_center()
                            .rounded(px(11.))
                            .child(icon("x", 15., th.secondary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.gallery.confirm = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.2))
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
            .child(list)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(22.))
                    .child(
                        ghost(th, "lib-confirm-cancel")
                            .flex_1()
                            .justify_center()
                            .h(px(46.))
                            .rounded(px(14.))
                            .text_size(px(13.))
                            .child(tr!("Cancelar", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.gallery.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("lib-confirm-ok")
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .h(px(46.))
                            .rounded(px(14.))
                            .bg(danger)
                            .cursor_pointer()
                            .hover(move |s| s.bg(danger_hover))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex(0xFFFFFF))
                            .child(icon("trash", 16., hex(0xFFFFFF)))
                            .child(tr!("Enviar a la papelera", "Move to Recycle Bin"))
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(th.muted)
                    .child(if n == 1 {
                        tr!(
                            "Esc cancela. Puedes recuperarlo desde la Papelera de reciclaje.",
                            "Esc cancels. You can restore it from the Recycle Bin."
                        )
                    } else {
                        tr!(
                            "Esc cancela. Puedes recuperarlos desde la Papelera de reciclaje.",
                            "Esc cancels. You can restore them from the Recycle Bin."
                        )
                    }),
            )
            .with_animation(
                "lib-confirm-in",
                Animation::new(Duration::from_millis(450)),
                |el, d| {
                    let k = widgets::ease_out(d);
                    el.opacity(k).mt(px(16. * (1. - k)))
                },
            );
        div()
            .id("lib-confirm-scrim")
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

#[cfg(test)]
mod tests {
    use super::beside;
    use std::path::{Path, PathBuf};

    #[test]
    fn arrows_follow_the_list_and_stop_at_its_ends() {
        let row: Vec<PathBuf> = ["a.mp4", "b.png", "c.mp4"].map(PathBuf::from).into();
        let go = |from: &str, ahead| beside(&row, Path::new(from), ahead).and_then(|p| p.to_str());
        assert_eq!(go("a.mp4", true), Some("b.png"));
        assert_eq!(go("c.mp4", false), Some("b.png"));
        assert_eq!(go("a.mp4", false), None);
        assert_eq!(go("c.mp4", true), None);
        assert_eq!(go("borrado.mp4", true), None);
    }
}
