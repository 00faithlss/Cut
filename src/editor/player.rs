//! Preview of the edit: decoded pictures, thumbnails and sound, each on its own thread.
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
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
        let source = self
            .source
            .as_mut()
            .ok_or(tr!("No hay video.", "There's no video."))?;
        source.go(shot.time)?;
        let picture = source.current.as_ref().ok_or(tr!(
            "No se pudo leer el fotograma.",
            "Couldn't read the frame."
        ))?;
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

/// Un pedido y su turno: solo suena el del último turno.
struct Order {
    turn: u64,
    play: Option<Play>,
}

pub struct Sound {
    orders: mpsc::Sender<Order>,
    turn: Arc<AtomicU64>,
}

impl Sound {
    pub fn new() -> Self {
        let (orders, inbox) = mpsc::channel();
        let turn = Arc::new(AtomicU64::new(0));
        let latest = turn.clone();
        std::thread::spawn(move || {
            if let Ok(_com) = crate::com::Mta::enter() {
                speaker(&inbox, &latest);
            }
        });
        Self { orders, turn }
    }

    /// `None` goes silent.
    pub fn play(&self, play: Option<Play>) {
        let turn = self.turn.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.orders.send(Order { turn, play });
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // Lo que esté sonando deja de ser el último turno; sin más pedidos, el hilo termina.
        self.turn.fetch_add(1, Ordering::Relaxed);
    }
}

fn speaker(inbox: &mpsc::Receiver<Order>, latest: &AtomicU64) {
    let mut open: Option<(Play, Bank)> = None;
    while let Ok(order) = inbox.recv() {
        let wanted = || latest.load(Ordering::Relaxed) == order.turn;
        // Al recorrer el video se juntan pedidos: los que ya tienen otro detrás se saltan.
        let Some(play) = order.play.filter(|_| wanted()) else {
            continue;
        };
        let mut bank = match open.take() {
            Some((known, bank)) if known.same_lanes(&play) => bank,
            _ => Bank::open(&play.clip, &play.sources, &play.edit),
        };
        perform(&play, &mut bank, &wanted);
        open = Some((play, bank));
    }
}

/// Segundos de sonido listos de antemano. Leer y decodificar puede demorarse si el disco
/// está ocupado, y la salida solo guarda una décima de segundo.
const AHEAD: f64 = 2.;
/// Muestras de cada bloque: 20 ms.
const BLOCK: usize = 960;
/// Muestras que el sonido puede alejarse de la imagen antes de corregirlo: 60 ms.
const DRIFT: f64 = 0.06 * RATE as f64;
/// Muestras en que el sonido vuelve a su volumen tras un salto, para que no chasquee.
const FADE: usize = 240;

/// Mezcla por adelantado mientras otro hilo alimenta la salida, hasta que llegue otro pedido.
fn perform(play: &Play, bank: &mut Bank, wanted: &(impl Fn() -> bool + Sync)) {
    let ready = Mutex::new(Ready::default());
    std::thread::scope(|scope| {
        // Sin salida de sonido, la vista previa sigue en silencio.
        let output = scope.spawn(|| feed(play, &ready, wanted).is_ok());
        let step = play.speed / f64::from(RATE);
        let end = play.edit.span().1;
        let mut at = play.now();
        while wanted() && !output.is_finished() {
            let now = play.now();
            // Lo que ya debería haber sonado no se recupera.
            at = at.max(now);
            if at >= end || at - now >= AHEAD * play.speed {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let mut sound = vec![[0.; 2]; BLOCK];
            if bank
                .mix(&play.edit, play.solo, at, step, &mut sound)
                .is_err()
            {
                sound.fill([0.; 2]);
            }
            ready.lock().unwrap().blocks.push_back((at, sound));
            at += step * BLOCK as f64;
        }
    });
}

/// Entrega a la salida lo mezclado, cada muestra en su momento.
fn feed(play: &Play, ready: &Mutex<Ready>, wanted: &impl Fn() -> bool) -> Result<()> {
    let _com = crate::com::Mta::enter()?;
    let _boost = crate::priority::boost_thread(
        "Audio",
        windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
    );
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
    let size = client.get_buffer_size()? as usize;
    let step = play.speed / f64::from(RATE);
    let (mut sound, mut bytes) = (Vec::new(), VecDeque::new());
    let mut started = false;
    while wanted() {
        let space = client.get_available_space_in_frames()? as usize;
        // Lo que se entregue ahora se oye después de lo que la salida ya tiene.
        let due = play.now() + size.saturating_sub(space) as f64 * step;
        sound.clear();
        let mut queue = ready.lock().unwrap();
        if space == size {
            // La salida se quedó sin nada: lo que siga empieza de nuevo junto a la imagen.
            queue.since = 0;
        }
        queue.take(due, step, space, &mut sound);
        drop(queue);
        if !sound.is_empty() {
            for sample in sound.iter().flatten() {
                bytes.extend(sample.clamp(-1., 1.).to_le_bytes());
            }
            render.write_to_device_from_deque(sound.len(), &mut bytes, None)?;
            if !started {
                client.start_stream()?;
                started = true;
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    if started {
        client.stop_stream()?;
    }
    Ok(())
}

/// Lo mezclado que falta entregar: bloques seguidos, cada uno con su lugar en el montaje.
#[derive(Default)]
struct Ready {
    blocks: VecDeque<(f64, Vec<[f32; 2]>)>,
    /// Muestras del primer bloque que ya se entregaron.
    used: usize,
    /// Muestras entregadas desde el último salto. En cero, lo que siga se alinea justo.
    since: usize,
}

impl Ready {
    /// Pasa a `out` hasta `room` muestras; la primera se oirá en el tiempo `due`. Si el
    /// sonido se atrasó, se salta lo que ya pasó en vez de seguir atrás de la imagen.
    fn take(&mut self, due: f64, step: f64, room: usize, out: &mut Vec<[f32; 2]>) {
        while out.len() < room {
            let Some((at, block)) = self.blocks.front() else {
                return;
            };
            // Muestras que faltan para que le toque: negativo si ya pasó.
            let early = (at - due) / step + self.used as f64 - out.len() as f64;
            let limit = if self.since == 0 { 1. } else { DRIFT };
            if early < -limit {
                let late = (-early).round() as usize;
                self.used = (self.used + late).min(block.len());
                self.since = 0;
            } else if early > limit {
                let wait = (early.round() as usize).min(room - out.len());
                out.resize(out.len() + wait, [0.; 2]);
                self.since = 0;
                continue;
            }
            for sample in block.iter().skip(self.used).take(room - out.len()) {
                let volume = (self.since as f32 / FADE as f32).min(1.);
                out.push(sample.map(|v| v * volume));
                self.used += 1;
                self.since += 1;
            }
            if self.used >= block.len() {
                self.used = 0;
                self.blocks.pop_front();
            }
        }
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

    const STEP: f64 = 1. / RATE as f64;

    /// Un segundo de sonido desde `at`; cada muestra vale su propio tiempo.
    fn mixed(at: f64) -> Ready {
        let blocks = (0..50).map(|n| {
            let at = at + (n * BLOCK) as f64 * STEP;
            let sound = (0..BLOCK).map(|i| [(at + i as f64 * STEP) as f32; 2]);
            (at, sound.collect())
        });
        Ready {
            blocks: blocks.collect(),
            ..Ready::default()
        }
    }

    fn taken(ready: &mut Ready, due: f64, room: usize) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        ready.take(due, STEP, room, &mut out);
        out
    }

    #[test]
    fn el_sonido_sale_seguido_aunque_la_medida_varie_un_poco() {
        let mut ready = mixed(5.);
        let mut out = taken(&mut ready, 5., 4800);
        // El reloj de la salida avanza de a 10 ms: no es motivo para saltar.
        for (n, noise) in [0.01, -0.02, 0.03].into_iter().enumerate() {
            let due = 5. + (n + 1) as f64 * 0.1 + noise;
            out.extend(taken(&mut ready, due, 4800));
        }
        assert_eq!(out.len(), 4 * 4800);
        for (i, sample) in out.iter().enumerate().skip(FADE) {
            let time = 5. + i as f64 * STEP;
            assert!((f64::from(sample[0]) - time).abs() < 1e-5, "muestra {i}");
        }
    }

    #[test]
    fn tras_una_demora_el_sonido_alcanza_a_la_imagen() {
        let mut ready = mixed(5.);
        taken(&mut ready, 5., 4800);
        // Se entrega medio segundo tarde: sigue desde donde va la imagen.
        let out = taken(&mut ready, 5.6, 4800);
        assert_eq!(out.len(), 4800);
        assert_eq!(out[0], [0.; 2]);
        assert!((out[4799][0] - 5.7).abs() < 1e-3);
        // Lo que ya pasó por completo no se oye.
        assert!(taken(&mut ready, 7., 4800).is_empty());
        assert!(ready.blocks.is_empty());
    }

    #[test]
    fn el_sonido_que_llega_antes_espera_su_momento() {
        let mut ready = mixed(5.1);
        let out = taken(&mut ready, 5., 9600);
        assert!(out[..4800].iter().all(|sample| *sample == [0.; 2]));
        assert!((out[9599][0] - 5.2).abs() < 1e-3);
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
