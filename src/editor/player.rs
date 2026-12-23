//! Preview of the edit: decoded pictures, thumbnails and sound, each on its own thread.
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::{
    audio::{Bank, RATE},
    clip::Clip,
    compose::{Compositor, View},
    helper,
    items::Text,
    model::Edit,
    overlay::Overlay,
    video::{self, Picture, Reader},
};
use crate::replay::Result;

/// A picture in BGRA, as GPUI wants it.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// Dónde quedó cada texto, en fracciones de la imagen.
    pub boxes: Vec<(f64, f64, f64, f64)>,
}

/// What a thread has to draw.
#[derive(Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Shot {
    pub path: PathBuf,
    pub time: f64,
    pub view: View,
    pub size: (u32, u32),
    pub texts: Vec<Text>,
    /// Las teclas pulsadas y cómo mostrarlas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<(Overlay, u32)>,
    /// Adónde salta la reproducción enseguida, para tener lista esa imagen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soon: Option<(PathBuf, f64)>,
}

/// One box for the newest request: older ones that nobody started are dropped.
struct Latest<T> {
    value: Mutex<(Option<T>, bool)>,
    wake: Condvar,
}

impl<T> Latest<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            value: Mutex::new((None, false)),
            wake: Condvar::new(),
        })
    }

    fn set(&self, value: T) {
        self.value.lock().unwrap().0 = Some(value);
        self.wake.notify_one();
    }

    fn close(&self) {
        self.value.lock().unwrap().1 = true;
        self.wake.notify_one();
    }

    fn pending(&self) -> bool {
        let held = self.value.lock().unwrap();
        held.0.is_some() || held.1
    }

    #[cfg(test)]
    fn wait(&self) -> Option<T> {
        loop {
            match self.wait_for(Duration::from_secs(3600)) {
                Wait::Value(value) => return Some(value),
                Wait::Closed => return None,
                Wait::Idle => {}
            }
        }
    }

    /// Espera el próximo pedido; avisa si pasa `idle` sin ninguno.
    fn wait_for(&self, idle: Duration) -> Wait<T> {
        let mut held = self.value.lock().unwrap();
        let deadline = Instant::now() + idle;
        loop {
            if held.1 {
                return Wait::Closed;
            }
            if let Some(value) = held.0.take() {
                return Wait::Value(value);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Wait::Idle;
            }
            held = self.wake.wait_timeout(held, left).unwrap().0;
        }
    }
}

enum Wait<T> {
    Value(T),
    Idle,
    Closed,
}

/// Tiempo sin pedidos tras el que se suelta el dispositivo D3D y el decodificador:
/// juntos retienen más de 100 MB aunque la ventana esté en la bandeja.
const RELEASE_AFTER: Duration = Duration::from_secs(10);

/// Dibuja los pedidos de `inbox` hasta que se cierre, con un pintor que solo existe
/// mientras hay trabajo.
fn work<T>(inbox: &Latest<T>, mut each: impl FnMut(&mut Option<Artist>, T)) {
    let Ok(_com) = crate::com::Mta::enter() else {
        return;
    };
    let mut painter = None;
    loop {
        match inbox.wait_for(RELEASE_AFTER) {
            Wait::Value(value) => each(&mut painter, value),
            Wait::Idle => painter = None,
            Wait::Closed => return,
        }
    }
}

fn paint_with(painter: &mut Option<Artist>, shot: &Shot, helper: bool) -> Result<Image> {
    let result = match painter {
        Some(artist) => artist.paint(shot),
        None => painter.insert(Artist::new(helper)?).paint(shot),
    };
    // Un auxiliar que falló puede no volver a responder: el próximo pedido abre otro.
    if result.is_err() {
        *painter = None;
    }
    result
}

/// El reproductor y el Editor dibujan aquí. Para miniaturas y vistas
/// al pasar el mouse se puede liberar todo el proceso auxiliar en reposo.
enum Artist {
    Here(Box<Painter>),
    Helper(helper::Helper),
}

impl Artist {
    fn new(helper: bool) -> Result<Self> {
        Ok(if helper {
            Self::Helper(helper::Helper::start()?)
        } else {
            Self::Here(Box::new(Painter::new()?))
        })
    }

    fn paint(&mut self, shot: &Shot) -> Result<Image> {
        match self {
            Self::Here(painter) => painter.paint(shot),
            Self::Helper(helper) => helper.paint(shot),
        }
    }
}

/// Fotogramas que se adelantan del próximo corte por cada imagen dibujada.
const PREPARED: usize = 3;

/// Decodes one file and stays near the last position.
struct Source {
    path: PathBuf,
    reader: Reader,
    current: Option<Picture>,
    next: Option<Picture>,
    /// El instante que se está preparando.
    goal: Option<f64>,
}

impl Source {
    fn open(path: &std::path::Path, device: &ID3D11Device) -> Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            reader: Reader::open(path, device)?,
            current: None,
            next: None,
            goal: None,
        })
    }

    fn near(&self, time: f64) -> bool {
        self.current
            .as_ref()
            .is_some_and(|p| time >= p.time - 1e-4 && time < p.time + 0.6)
    }

    /// Avanza unos fotogramas hacia `time`. Llegar de una vez obligaría a decodificar hasta
    /// un segundo de video, y se notaría en la imagen que se está viendo.
    fn prepare(&mut self, time: f64) -> Result<()> {
        if self.goal != Some(time) {
            self.reader.seek(time)?;
            self.current = self.reader.read()?;
            self.next = self.reader.read()?;
            self.goal = Some(time);
        }
        for _ in 0..PREPARED {
            if self.next.as_ref().is_none_or(|p| p.time > time + 1e-4) {
                break;
            }
            self.current = self.next.take();
            self.next = self.reader.read()?;
        }
        Ok(())
    }

    /// Leave `current` on the picture shown at `time`.
    fn go(&mut self, time: f64) -> Result<()> {
        self.goal = None;
        if !self.near(time) {
            self.reader.seek(time)?;
            self.current = self.reader.read()?;
            self.next = self.reader.read()?;
        }
        while self.next.as_ref().is_some_and(|p| p.time <= time + 1e-4) {
            self.current = self.next.take();
            self.next = self.reader.read()?;
        }
        Ok(())
    }
}

pub(super) struct Painter {
    device: ID3D11Device,
    compositor: Compositor,
    source: Option<Source>,
    /// Otro lector, ya puesto en el próximo corte.
    spare: Option<Source>,
}

impl Painter {
    pub(super) fn new() -> Result<Self> {
        let device = video::device()?;
        Ok(Self {
            compositor: Compositor::new(&device)?,
            device,
            source: None,
            spare: None,
        })
    }

    pub(super) fn paint(&mut self, shot: &Shot) -> Result<Image> {
        let result = self.draw(shot);
        if result.is_err() {
            self.source = None;
        }
        result
    }

    fn prepare(&mut self, path: &std::path::Path, time: f64) -> Result<()> {
        if self.spare.as_ref().is_none_or(|s| s.path != path) {
            self.spare = None;
            self.spare = Some(Source::open(path, &self.device)?);
        }
        self.spare
            .as_mut()
            .map_or(Ok(()), |spare| spare.prepare(time))
    }

    fn draw(&mut self, shot: &Shot) -> Result<Image> {
        let ready = |source: &Option<Source>| {
            source
                .as_ref()
                .is_some_and(|s| s.path == shot.path && s.near(shot.time))
        };
        if !ready(&self.source) && ready(&self.spare) {
            std::mem::swap(&mut self.source, &mut self.spare);
        }
        if self.source.as_ref().is_none_or(|s| s.path != shot.path) {
            self.source = None;
            self.source = Some(Source::open(&shot.path, &self.device)?);
        }
        let source = self.source.as_mut().ok_or("No hay video.")?;
        source.go(shot.time)?;
        let picture = source
            .current
            .as_ref()
            .ok_or("No se pudo leer el fotograma.")?;
        self.compositor.draw(
            source.reader.upload(picture)?,
            source.reader.coded,
            source.reader.size,
            &shot.view,
            shot.size,
        )?;
        if let Some(keys) = shot.keys {
            self.compositor.keys(keys, shot.view.black)?;
        }
        let boxes = self.compositor.write(&shot.texts, shot.view.black)?;
        let (width, height, data) = self.compositor.pixels()?;
        // Si no se puede preparar, el corte se ve igual, con una pequeña espera.
        if let Some((path, time)) = &shot.soon
            && self.prepare(path, *time).is_err()
        {
            self.spare = None;
        }
        Ok(Image {
            width,
            height,
            data,
            boxes,
        })
    }
}

/// The preview: draws the newest shot.
pub struct Screen(Arc<Latest<Shot>>);

impl Screen {
    pub fn new(ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        Self::start(helper::enabled(), ready)
    }

    /// El reproductor ya vive en un proceso de ventana. Mantener aquí su
    /// decodificador evita pasar 8 MB por la tubería por cada imagen a 1080p.
    pub fn playback(ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        Self::start(false, ready)
    }

    fn start(helper: bool, ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        let latest = Latest::<Shot>::new();
        let inbox = latest.clone();
        std::thread::spawn(move || {
            work(&inbox, |painter, shot| {
                let image = paint_with(painter, &shot, helper);
                ready(shot, image);
            });
        });
        Self(latest)
    }

    pub fn show(&self, shot: Shot) {
        self.0.set(shot);
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// La miniatura de un pantallazo, que no necesita el decodificador de video.
fn poster(shot: &Shot) -> Result<Image> {
    let image = crate::photo::Photo::open(&shot.path)?.poster(shot.size);
    let (width, height) = image.dimensions();
    Ok(Image {
        width,
        height,
        data: image.into_raw(),
        boxes: Vec::new(),
    })
}

pub const THUMB_WIDTH: u32 = 142;

/// Frames of the timeline: draws the ones in sight and forgets the previous request.
pub struct Thumbs(Arc<Latest<Vec<Shot>>>);

impl Thumbs {
    pub fn new(ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        Self::start(false, ready)
    }

    /// Como `new`, pero guarda lo dibujado en el disco y lo lee de ahí la próxima vez:
    /// para las miniaturas de la Biblioteca, que se repiten cada vez que se abre.
    pub fn cached(ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        Self::start(true, ready)
    }

    fn start(keep: bool, ready: impl Fn(Shot, Result<Image>) + Send + 'static) -> Self {
        let latest = Latest::<Vec<Shot>>::new();
        let inbox = latest.clone();
        std::thread::spawn(move || {
            if keep {
                crate::priority::raise_thread(
                    windows::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL,
                );
            }
            work(&inbox.clone(), |painter, shots| {
                for shot in shots {
                    if inbox.pending() {
                        break;
                    }
                    // Una miniatura ya dibujada se lee del disco: sin abrir el video ni
                    // el proceso auxiliar.
                    let image = match keep.then(|| cache::load(&shot)).flatten() {
                        Some(image) => Ok(image),
                        None => {
                            // Espaciar solo las miniaturas sin caché. La reproducción
                            // y las vistas previas solicitadas con el mouse siguen igual.
                            if keep && crate::link::capture_pressure() {
                                std::thread::sleep(Duration::from_millis(80));
                                if inbox.pending() {
                                    break;
                                }
                            }
                            if crate::photo::is_photo(&shot.path) {
                                poster(&shot)
                            } else {
                                paint_with(painter, &shot, helper::enabled())
                            }
                        }
                        .inspect(|image| {
                            if keep {
                                cache::store(&shot, image);
                            }
                        }),
                    };
                    ready(shot, image);
                }
            });
        });
        Self(latest)
    }

    pub fn want(&self, mut shots: Vec<Shot>) {
        // En orden de archivo y tiempo, cada miniatura sigue decodificando desde la
        // anterior en vez de volver al fotograma clave (hasta 1 s de video por miniatura).
        shots.sort_by(|a, b| a.path.cmp(&b.path).then(a.time.total_cmp(&b.time)));
        self.0.set(shots);
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// What has to be heard: the edit from `at`, which sounds at the instant `since`.
#[derive(Clone)]
pub struct Play {
    pub clip: Arc<Clip>,
    pub sources: Vec<Arc<Clip>>,
    pub edit: Edit,
    pub solo: Option<usize>,
    pub at: f64,
    pub speed: f64,
    pub since: Instant,
}

impl Play {
    /// Timeline time that should be sounding now.
    pub fn now(&self) -> f64 {
        self.at + self.since.elapsed().as_secs_f64() * self.speed
    }

    /// Whether `other` can use the decoders already open.
    fn same_lanes(&self, other: &Self) -> bool {
        let (a, b) = (&self.edit.tracks, &other.edit.tracks);
        Arc::ptr_eq(&self.clip, &other.clip)
            && a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| a.origin == b.origin)
    }
}

pub struct Sound {
    orders: mpsc::Sender<Option<Play>>,
    stop: Arc<AtomicBool>,
}

impl Sound {
    pub fn new() -> Self {
        let (orders, inbox) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let ended = stop.clone();
        std::thread::spawn(move || {
            if let Ok(_com) = crate::com::Mta::enter() {
                speaker(&inbox, &ended);
            }
        });
        Self { orders, stop }
    }

    /// `None` goes silent.
    pub fn play(&self, play: Option<Play>) {
        let _ = self.orders.send(play);
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.orders.send(None);
    }
}

fn speaker(inbox: &mpsc::Receiver<Option<Play>>, stop: &AtomicBool) {
    let mut open: Option<(Play, Bank)> = None;
    let mut order = None;
    while !stop.load(Ordering::Relaxed) {
        let Some(play) = order.take() else {
            match inbox.recv() {
                Ok(next) => order = next,
                Err(_) => return,
            }
            continue;
        };
        let mut bank = match open.take() {
            Some((known, bank)) if known.same_lanes(&play) => bank,
            _ => Bank::open(&play.clip, &play.sources, &play.edit),
        };
        // Sin salida de sonido, la vista previa sigue en silencio.
        order = sound(&play, &mut bank, inbox, stop).unwrap_or(None);
        open = Some((play, bank));
    }
}

/// Plays until another order arrives and returns it.
fn sound(
    play: &Play,
    bank: &mut Bank,
    inbox: &mpsc::Receiver<Option<Play>>,
    stop: &AtomicBool,
) -> Result<Option<Play>> {
    let mut client = DeviceEnumerator::new()?
        .get_default_device(Direction::Render)?
        .get_iaudioclient()?;
    client.initialize_client(
        &WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None),
        Direction::Render,
        StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: 1_000_000,
        },
        None,
    )?;
    let render = client.get_audiorenderclient()?;
    let step = play.speed / f64::from(RATE);
    let end = play.edit.span().1;
    // Lo que tardó en abrirse la salida ya pasó en pantalla.
    let mut at = play.now();
    let mut queue = VecDeque::new();
    let mut block = vec![[0f32; 2]; 960];
    let mut started = false;
    loop {
        match inbox.try_recv() {
            Ok(next) => {
                let _ = client.stop_stream();
                return Ok(next);
            }
            Err(mpsc::TryRecvError::Disconnected) => return Ok(None),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let space = client.get_available_space_in_frames()? as usize;
        while queue.len() / 8 < space {
            let mixed = at < end
                && bank
                    .mix(&play.edit, play.solo, at, step, &mut block)
                    .is_ok();
            if !mixed {
                block.fill([0.; 2]);
            }
            for sample in block.iter().flatten() {
                queue.extend(sample.clamp(-1., 1.).to_le_bytes());
            }
            at += step * block.len() as f64;
        }
        if space > 0 {
            render.write_to_device_from_deque(space, &mut queue, None)?;
        }
        if !started {
            client.start_stream()?;
            started = true;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_queda_el_ultimo_pedido() {
        let latest = Latest::new();
        latest.set(1);
        latest.set(2);
        assert!(latest.pending());
        assert_eq!(latest.wait(), Some(2));
        assert!(!latest.pending());
        latest.close();
        assert_eq!(latest.wait(), None);
    }

    #[test]
    fn avisa_cuando_no_llegan_pedidos() {
        let latest = Latest::<u8>::new();
        assert!(matches!(
            latest.wait_for(Duration::from_millis(20)),
            Wait::Idle
        ));
        latest.set(7);
        assert!(matches!(
            latest.wait_for(Duration::from_millis(20)),
            Wait::Value(7)
        ));
        latest.close();
        assert!(matches!(
            latest.wait_for(Duration::from_millis(20)),
            Wait::Closed
        ));
    }
}

/// Miniaturas sin textos guardadas en PNG, para no volver a decodificar el video cada vez
/// que se abre la Biblioteca. La clave incluye el tamaño y la fecha del archivo: un clip
/// recortado o reemplazado se vuelve a dibujar.
mod cache {
    use super::{Image, Shot};
    use std::{fs, io::BufWriter, path::PathBuf, time::UNIX_EPOCH};

    /// Cuántas miniaturas se conservan; las más antiguas se borran.
    const KEEP: usize = 600;

    fn directory() -> PathBuf {
        crate::mixer_cache::MixerCache::path().with_file_name("miniaturas")
    }

    /// FNV-1a: estable entre versiones de Rust, a diferencia del hash de la biblioteca.
    fn hash(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    fn file(shot: &Shot) -> Option<PathBuf> {
        if !shot.texts.is_empty() || shot.keys.is_some() {
            return None;
        }
        let meta = fs::metadata(&shot.path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let mut key = serde_json::to_vec(shot).ok()?;
        key.extend_from_slice(&meta.len().to_le_bytes());
        key.extend_from_slice(&modified.as_nanos().to_le_bytes());
        Some(directory().join(format!("{:016x}.png", hash(&key))))
    }

    pub(super) fn load(shot: &Shot) -> Option<Image> {
        let path = file(shot)?;
        let mut reader = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).ok()?))
            .read_info()
            .ok()?;
        let info = reader.info();
        if (info.width, info.height) != shot.size
            || info.color_type != png::ColorType::Rgba
            || info.bit_depth != png::BitDepth::Eight
        {
            return None;
        }
        let mut data = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut data).ok()?;
        if info.color_type != png::ColorType::Rgba || (info.width, info.height) != shot.size {
            return None;
        }
        data.truncate(info.buffer_size());
        Some(Image {
            width: info.width,
            height: info.height,
            data,
            boxes: Vec::new(),
        })
    }

    pub(super) fn store(shot: &Shot, image: &Image) {
        let Some(path) = file(shot) else { return };
        if image.data.len() != (image.width * image.height * 4) as usize
            || fs::create_dir_all(directory()).is_err()
        {
            return;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let written = fs::File::create(&temporary).ok().and_then(|out| {
            let mut encoder = png::Encoder::new(BufWriter::new(out), image.width, image.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().ok()?;
            writer.write_image_data(&image.data).ok()?;
            writer.finish().ok()
        });
        if written.is_some() && fs::rename(&temporary, &path).is_ok() {
            // Amortizar el recorrido de la caché cuando llegan muchas imágenes juntas.
            use std::sync::atomic::{AtomicUsize, Ordering};
            static WRITES: AtomicUsize = AtomicUsize::new(0);
            if WRITES.fetch_add(1, Ordering::Relaxed).is_multiple_of(32) {
                prune();
            }
        } else {
            let _ = fs::remove_file(&temporary);
        }
    }

    /// Borra las miniaturas más antiguas cuando hay demasiadas.
    fn prune() {
        let Ok(entries) = fs::read_dir(directory()) else {
            return;
        };
        let mut files: Vec<_> = entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "png"))
            .filter_map(|entry| {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            })
            .collect();
        if files.len() <= KEEP {
            return;
        }
        files.sort();
        for (_, path) in &files[..files.len() - KEEP] {
            let _ = fs::remove_file(path);
        }
    }
}
