use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde::Deserialize;
use win_native_media::{CaptureTarget, VideoConfig, encoder::EncodedSample};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Graphics::{
            Direct3D11::{ID3D11Device, ID3D11Texture2D},
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12},
        },
        System::SystemInformation::GetTickCount64,
        System::Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE,
            SYNCHRONIZATION_SYNCHRONIZE, SetWaitableTimer, TIMER_MODIFY_STATE, WaitForSingleObject,
        },
    },
    core::PCWSTR,
};

use crate::{
    audio,
    capture_gpu::Capture,
    clip_name,
    codec::{Codec, Parameters},
    cursor::Cursor,
    editor::{compose::Compositor, overlay::Overlay},
    gpu::Encoder,
    keys, mp4,
    scale::Scaler,
    screenshot,
    wave::{Tape, Wave},
};

#[path = "replay_store.rs"]
pub(crate) mod storage;
use storage::{Buffer, Frame};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_FRAME_DELAY: Duration = Duration::from_secs(3);

fn check_freshness(latest: Duration, now: Duration) -> Result<()> {
    if now.saturating_sub(latest) > MAX_FRAME_DELAY {
        return Err(tr!(
            "La captura se interrumpió. Espera a que el replay reciba video reciente.",
            "Capture was interrupted. Wait for the replay to receive recent video."
        )
        .into());
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub monitor: bool,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub seconds: u64,
    #[serde(default)]
    pub cursor: bool,
    #[serde(default)]
    pub codec: Codec,
    /// Dónde se guarda el historial mientras se captura.
    #[serde(default)]
    pub storage: Storage,
}

/// Dónde vive el historial. La calidad es la misma: cambia la RAM que usa Cut y si
/// escribe en el disco mientras captura.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
pub enum Storage {
    /// En memoria mientras el historial es chico; en el disco si pasaría de
    /// [`AUTO_DISK_MB`].
    #[default]
    Auto,
    Memory,
    Disk,
}

/// Desde este tamaño de historial, el modo automático lo guarda en el disco.
pub const AUTO_DISK_MB: f64 = 500.;

impl Profile {
    /// Lo que ocupa el historial lleno, en MB y sin contar el audio.
    pub fn history_mb(&self) -> f64 {
        f64::from(self.bitrate * self.codec.percent()) / 100. * self.seconds as f64 / 8.
    }

    pub fn on_disk(&self) -> bool {
        match self.storage {
            Storage::Auto => self.history_mb() >= AUTO_DISK_MB,
            Storage::Memory => false,
            Storage::Disk => true,
        }
    }

    pub fn dimensions(&self) -> Result<(u32, u32)> {
        if ![720, 1080, 1440, 2160].contains(&self.height)
            || ![30, 60, 90, 120].contains(&self.fps)
            || ![10, 20, 40, 80].contains(&self.bitrate)
            || ![15, 30, 60, 120, 300, 600].contains(&self.seconds)
        {
            return Err(tr!("Perfil de captura inválido.", "Invalid capture profile.").into());
        }
        Ok((self.height * 16 / 9, self.height))
    }

    pub fn target(&self) -> Result<CaptureTarget> {
        if self.monitor {
            Ok(CaptureTarget::Monitor(self.id.parse()?))
        } else {
            Ok(CaptureTarget::Window(self.id.parse()?))
        }
    }
}

#[cfg(test)]
mod profile_tests {
    use super::{Codec, Profile};

    #[test]
    fn admite_diez_minutos_y_conserva_duraciones_anteriores() {
        let mut profile = Profile {
            id: "1".into(),
            monitor: true,
            height: 1080,
            fps: 60,
            bitrate: 20,
            seconds: 600,
            cursor: true,
            codec: Codec::H264,
            storage: super::Storage::Memory,
        };
        for seconds in [15, 30, 60, 120, 300, 600] {
            profile.seconds = seconds;
            assert_eq!(profile.dimensions().unwrap(), (1920, 1080));
        }
        for seconds in [0, 599, 601, u64::MAX] {
            profile.seconds = seconds;
            assert!(profile.dimensions().is_err());
        }
    }

    #[test]
    fn el_historial_automatico_pasa_al_disco_desde_500_mb() {
        use super::Storage;
        let mut profile = Profile {
            id: "0".into(),
            monitor: true,
            height: 1080,
            fps: 60,
            bitrate: 20,
            seconds: 120,
            cursor: false,
            codec: Codec::H264,
            storage: Storage::default(),
        };
        assert_eq!(profile.storage, Storage::Auto);
        // 2 min a 20 Mb/s: 300 MB, en memoria.
        assert!(!profile.on_disk());
        // 5 min: 750 MB, al disco.
        profile.seconds = 300;
        assert!(profile.on_disk());
        // HEVC usa el 60 % del bitrate: 450 MB, en memoria.
        profile.codec = Codec::Hevc;
        assert!(!profile.on_disk());
        profile.storage = Storage::Disk;
        assert!(profile.on_disk());
        profile.codec = Codec::H264;
        profile.storage = Storage::Memory;
        assert!(!profile.on_disk());
        // Configuraciones guardadas antes de esta opción quedan en automático.
        let old: Profile = serde_json::from_str(
            r#"{"id":"0","monitor":true,"height":1080,"fps":60,"bitrate":20,"seconds":30}"#,
        )
        .unwrap();
        assert_eq!(old.storage, Storage::Auto);
    }
}

pub struct Replay {
    pub profile: Profile,
    pub software_encoding: bool,
    /// Ventana capturada; con pantalla completa se usa la que está delante al guardar.
    window: Option<isize>,
    stop: Arc<AtomicBool>,
    clock: Arc<audio::Clock>,
    data: Arc<Mutex<Buffer>>,
    audio: audio::Tracks,
    meters: Arc<audio::Meters>,
    notices: audio::Notices,
    settings: audio::SharedSettings,
    shots: mpsc::Sender<screenshot::Request>,
    keys: keys::Shared,
    worker: Option<JoinHandle<()>>,
    audio_worker: Option<JoinHandle<()>>,
}

impl Replay {
    pub fn start(profile: Profile, settings: audio::SharedSettings) -> Result<Self> {
        Self::start_with_encoder(
            profile,
            settings,
            std::env::var_os("CUT_FORCE_SOFTWARE_ENCODER").is_some(),
        )
    }

    fn start_with_encoder(
        mut profile: Profile,
        settings: audio::SharedSettings,
        force_software: bool,
    ) -> Result<Self> {
        let (width, height) = profile.dimensions()?;
        let target = profile.target()?;
        if matches!(target, CaptureTarget::Window(_)) {
            crate::compat::Capabilities::current()?.check_window_capture(profile.cursor)?;
        }
        let watched = profile.target()?;
        let live = Arc::new(keys::Live::default());
        let window = match target {
            CaptureTarget::Window(handle) => Some(handle),
            CaptureTarget::Monitor(_) => None,
        };
        let config = VideoConfig {
            width,
            height,
            fps: profile.fps,
            bitrate: profile.bitrate * 1_000_000,
            keyframe_interval: profile.fps,
        };
        let data = Arc::new(Mutex::new(Buffer::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(audio::Clock::new()?);
        let history: audio::Tracks = Default::default();
        let notices: audio::Notices = Default::default();
        let retain = Duration::from_secs(profile.seconds);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (shots, shot_requests) = mpsc::channel();
        let worker = thread::Builder::new().name("cut-capture".into()).spawn({
            let data = Arc::clone(&data);
            let stop = Arc::clone(&stop);
            let clock = Arc::clone(&clock);
            let include_cursor = profile.cursor;
            let disk = profile.on_disk();
            let codec = profile.codec;
            let live = Arc::clone(&live);
            move || {
                if let Err(error) = record(
                    RecordingRequest {
                        target,
                        config,
                        retain,
                        disk,
                        include_cursor,
                        codec,
                        force_software,
                        shots: shot_requests,
                        keys: live,
                    },
                    &stop,
                    &data,
                    &clock,
                    // Conserva el emisor hasta publicar un posible error de inicio.
                    ready_tx.clone(),
                ) {
                    data.lock().unwrap().error = Some(error.to_string());
                }
                stop.store(true, Ordering::Relaxed);
            }
        })?;
        let (effective, codec, software_encoding) =
            match ready_rx.recv_timeout(Duration::from_secs(15)) {
                Ok(format) => format,
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    return Err(data
                        .lock()
                        .unwrap()
                        .error
                        .clone()
                        .unwrap_or_else(|| {
                            tr!(
                                "El codificador no pudo iniciar a tiempo.",
                                "The encoder couldn't start in time."
                            )
                            .into()
                        })
                        .into());
                }
            };
        profile.height = effective.height;
        profile.fps = effective.fps;
        profile.bitrate = effective.bitrate / 1_000_000;
        profile.codec = codec;
        // Sin las teclas, el clip se graba igual.
        // El margen cubre el fotograma clave anterior al historial, donde empieza el clip.
        let kept = retain + Duration::from_secs(5);
        let keys =
            keys::watch(watched, clock.clone(), stop.clone(), kept, live).unwrap_or_default();
        let meters = Arc::new(audio::Meters {
            live: AtomicBool::new(false),
            tape: Mutex::new(Wave::replay(retain)),
        });
        let audio_start = thread::Builder::new().name("cut-audio".into()).spawn({
            let meters = Arc::clone(&meters);
            let stop = Arc::clone(&stop);
            let clock = Arc::clone(&clock);
            let history = Arc::clone(&history);
            let notices = Arc::clone(&notices);
            let settings = Arc::clone(&settings);
            move || {
                if let Err(error) = audio::run(
                    &stop, &meters, &clock, retain, &settings, &history, &notices,
                ) {
                    notices
                        .lock()
                        .unwrap()
                        .insert("mic".into(), error.to_string());
                }
            }
        });
        let audio_worker = match audio_start {
            Ok(handle) => handle,
            Err(error) => {
                stop.store(true, Ordering::Relaxed);
                let _ = worker.join();
                return Err(error.into());
            }
        };
        Ok(Self {
            profile,
            software_encoding,
            window,
            stop,
            clock,
            data,
            audio: history,
            meters,
            notices,
            settings,
            shots,
            keys,
            worker: Some(worker),
            audio_worker: Some(audio_worker),
        })
    }

    pub fn audio_notices(&self) -> std::collections::HashMap<String, String> {
        self.notices.lock().unwrap().clone()
    }

    pub fn set_meters(&self, visible: bool) {
        self.meters.live.store(visible, Ordering::Relaxed);
    }

    /// Lo último que sonó en cada fuente.
    pub fn waves(&self) -> std::collections::HashMap<String, Vec<u8>> {
        let now = self.clock.now().unwrap_or_default();
        let audio = self.audio.lock().unwrap();
        audio
            .iter()
            .filter(|(id, _)| *id != "mix")
            .map(|(id, track)| (id.clone(), track.wave.recent(now)))
            .collect()
    }

    /// El audio de todo el replay, también el de mientras la ventana estaba cerrada.
    pub fn tape(&self) -> Tape {
        self.meters.tape.lock().unwrap().tape(self.profile.seconds)
    }

    pub fn metrics(&self) -> (usize, Option<u32>) {
        let data = self.data.lock().unwrap();
        (data.bytes(), data.fresh_fps)
    }

    pub fn status(&self) -> (u64, Option<String>) {
        let data = self.data.lock().unwrap();
        let seconds = data.timestamps().map_or(0, |(a, b)| {
            (b.saturating_sub(a) + Duration::from_millis(1000 / u64::from(self.profile.fps)))
                .as_secs()
        });
        (seconds.min(self.profile.seconds), data.error.clone())
    }

    /// El clip que se guarda ahora: todo el historial o solo sus últimos segundos.
    pub fn snapshot(&self, last: Option<Duration>) -> Result<Snapshot> {
        // La carpeta se decide en el instante en que se pulsa guardar.
        let folder = crate::clip_folder::current(self.window);
        let (width, height) = self.profile.dimensions()?;
        let data = self.data.lock().unwrap();
        if let Some(error) = &data.error {
            return Err(trf!(
                "La captura se interrumpió. {error}",
                "Capture was interrupted. {error}"
            )
            .into());
        }
        if data.frames().take(2).count() < 2 || !data.parameters.ready() {
            return Err(tr!(
                "Todavía no hay suficientes fotogramas para guardar un clip.",
                "There aren't enough frames yet to save a clip."
            )
            .into());
        }
        let (_, latest) = data
            .timestamps()
            .ok_or(tr!("El replay está vacío.", "The replay is empty."))?;
        check_freshness(latest, self.clock.now()?)?;
        let parameters = data.parameters.clone();
        let samples: Vec<_> = data.last_frames(last).cloned().collect();
        let origin = samples[0].timestamp;
        drop(data);
        Ok(Snapshot {
            folder: folder.clone(),
            name: clip_name::new_name(Some(&folder)),
            video: mp4::Video {
                width,
                height,
                fps: self.profile.fps,
                parameters,
            },
            samples,
            audio: {
                let settings = self.settings.lock().unwrap();
                let history = self.audio.lock().unwrap();
                match settings.clip_audio {
                    audio::ClipAudio::Mixed => {
                        mp4::Audio::Mixed(history.get("mix").map(|t| t.since(origin)))
                    }
                    audio::ClipAudio::Separate => mp4::Audio::Separate(
                        history
                            .iter()
                            .filter(|(id, _)| settings.gain(id).include)
                            .map(|(id, track)| (id.clone(), track.since(origin)))
                            .collect(),
                    ),
                }
            },
            keys: self.keys.lock().unwrap().since(origin),
            audio_history: Arc::clone(&self.audio),
            audio_ready_at: std::time::Instant::now() + Duration::from_millis(250),
        })
    }

    /// Empieza una grabación manual desde el último fotograma clave. `None` si el
    /// historial todavía no tiene ninguno.
    pub fn start_recording(
        &self,
        directory: &Path,
        done: impl FnOnce(std::result::Result<Option<crate::recording::Finished>, String>)
        + Send
        + 'static,
    ) -> Result<Option<crate::recording::Recording>> {
        let (width, height) = self.profile.dimensions()?;
        let (tx, frames) = mpsc::channel();
        let parameters = {
            let mut data = self.data.lock().unwrap();
            if data.current_group().is_empty() || !data.parameters.ready() {
                return Ok(None);
            }
            for frame in data.current_group() {
                let _ = tx.send(frame.clone());
            }
            data.sink = Some(tx);
            data.parameters.clone()
        };
        let source = crate::recording::Source {
            frames,
            video: mp4::Video {
                width,
                height,
                fps: self.profile.fps,
                parameters,
            },
            audio: Arc::clone(&self.audio),
            settings: Arc::clone(&self.settings),
            keys: Arc::clone(&self.keys),
            window: self.window,
        };
        crate::recording::start(source, directory, done)
            .map(Some)
            .inspect_err(|_| self.stop_recording())
    }

    /// Pide la siguiente imagen de la captura; `None` si está detenida.
    pub fn screenshot(
        &self,
    ) -> Option<mpsc::Receiver<std::result::Result<screenshot::Pending, String>>> {
        let (request, answer) = screenshot::request();
        (self.active() && self.shots.send(request).is_ok()).then_some(answer)
    }

    /// Cierra el archivo con lo grabado hasta ahora.
    pub fn stop_recording(&self) {
        self.data.lock().unwrap().sink = None;
    }

    pub fn active(&self) -> bool {
        !self.stop.load(Ordering::Relaxed) && self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }

    pub fn stalled(&self) -> bool {
        if !self.active() {
            return true;
        }
        self.data
            .lock()
            .unwrap()
            .timestamps()
            .is_some_and(|(_, latest)| {
                self.clock
                    .now()
                    .is_ok_and(|now| check_freshness(latest, now).is_err())
            })
    }

    pub fn pause(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.pause();
        // DXGI necesita que la sesión anterior suelte la salida antes de abrir otra.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(worker) = self.audio_worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct Snapshot {
    /// Subcarpeta según el juego o "Escritorio".
    folder: String,
    name: String,
    video: mp4::Video,
    samples: Vec<Frame>,
    audio: mp4::Audio,
    keys: keys::Record,
    audio_history: audio::Tracks,
    audio_ready_at: std::time::Instant,
}

impl Snapshot {
    /// "28 s de Hades, 1680 fotogramas" para los registros.
    pub fn describe(&self) -> String {
        let first = self.samples.first().map_or(Duration::ZERO, |s| s.timestamp);
        let last = self.samples.last().map_or(first, |s| s.timestamp);
        format!(
            "{:.0} s de {}, {} fotogramas",
            last.saturating_sub(first).as_secs_f64(),
            self.folder,
            self.samples.len()
        )
    }

    pub fn save(mut self, directory: &Path) -> Result<PathBuf> {
        // El hilo de exportación espera al audio pendiente del instante en que se pulsó guardar.
        thread::sleep(
            self.audio_ready_at
                .saturating_duration_since(std::time::Instant::now()),
        );
        let live = self.audio_history.lock().unwrap();
        let origin = self.samples[0].timestamp;
        let end = self.samples.last().unwrap().timestamp
            + Duration::from_nanos(1_000_000_000 / u64::from(self.video.fps));
        let extend = |id: &str, track: &mut audio::History| {
            if let Some(current) = live.get(id) {
                let last = track.packets.back().map(|packet| packet.timestamp);
                track.packets.extend(
                    current
                        .pending(origin, last)
                        .take_while(|packet| packet.timestamp < end)
                        .cloned(),
                );
            }
        };
        match &mut self.audio {
            mp4::Audio::Mixed(mix) => {
                if let Some(track) = mix {
                    extend("mix", track);
                } else {
                    *mix = live.get("mix").map(|t| t.since(origin));
                }
            }
            mp4::Audio::Separate(tracks) => {
                for (id, track) in tracks {
                    extend(id, track);
                }
            }
        }
        drop(live);
        let directory = &crate::native_ui::preferences::Preferences::load()
            .capture_directory(directory, &self.folder);
        fs::create_dir_all(directory)?;
        let (temp, file) = clip_name::create_temporary(directory, &self.name)?;
        let keys = self.keys.presses(end - origin);
        let result = mp4::write(&temp, file, &self.video, &self.samples, &self.audio, &keys)
            .and_then(|_| clip_name::publish(&temp, directory, &self.name).map_err(Into::into));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}

struct RecordingRequest {
    target: CaptureTarget,
    config: VideoConfig,
    retain: Duration,
    /// El historial va a archivos temporales en lugar de la memoria.
    disk: bool,
    include_cursor: bool,
    codec: Codec,
    force_software: bool,
    shots: mpsc::Receiver<screenshot::Request>,
    keys: Arc<keys::Live>,
}

fn record(
    request: RecordingRequest,
    stop: &AtomicBool,
    data: &Mutex<Buffer>,
    clock: &audio::Clock,
    ready: mpsc::SyncSender<(VideoConfig, Codec, bool)>,
) -> Result<()> {
    // Una espera breve del historial no debe consumir el tiempo del siguiente fotograma.
    thread::scope(|scope| {
        // Absorbe hasta un cuarto de segundo de escritura lenta sin bloquear
        // al codificador. Solo se encolan paquetes ya comprimidos.
        let capacity = request.config.fps.div_ceil(4).clamp(8, 60) as usize;
        let (tx, rx) = mpsc::sync_channel::<(EncodedSample, Option<Parameters>)>(capacity);
        let (retain, disk) = (request.retain, request.disk);
        let history = thread::Builder::new()
            .name("cut-replay-history".into())
            .spawn_scoped(scope, move || -> std::io::Result<()> {
                let mut writer = storage::Writer::new(disk);
                for (packet, parameters) in rx {
                    let frame = writer.append(packet)?;
                    let mut history = data.lock().unwrap();
                    if let Some(parameters) = parameters {
                        history.parameters = parameters;
                    }
                    history.push(frame, retain);
                }
                Ok(())
            })?;
        let result = record_frames(request, stop, tx, clock, ready, data);
        history.join().map_err(|_| {
            tr!(
                "Se interrumpió el historial de video.",
                "The video history was interrupted."
            )
        })??;
        result
    })
}

// El servicio y la interfaz viven en procesos distintos. El servicio solo
// comunica los cambios de estado, nunca bloquea la captura por la interfaz.
static PRESSURE_UNTIL: AtomicU64 = AtomicU64::new(0);

fn signal_pressure() {
    PRESSURE_UNTIL.store(unsafe { GetTickCount64() } + 3000, Ordering::Relaxed);
}

pub fn under_pressure() -> bool {
    (unsafe { GetTickCount64() }) < PRESSURE_UNTIL.load(Ordering::Relaxed)
}

fn record_frames(
    request: RecordingRequest,
    stop: &AtomicBool,
    tx: mpsc::SyncSender<(EncodedSample, Option<Parameters>)>,
    clock: &audio::Clock,
    ready: mpsc::SyncSender<(VideoConfig, Codec, bool)>,
    data: &Mutex<Buffer>,
) -> Result<()> {
    let RecordingRequest {
        target,
        config,
        retain: _,
        disk: _,
        include_cursor,
        codec,
        force_software,
        shots,
        keys,
    } = request;
    // El hilo posee la sesión de captura, las texturas y el codificador.
    let _apartment = crate::com::Mta::enter()?;
    let _boost = crate::priority::boost_thread(
        "Capture",
        windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
    );
    let mut capture = Capture::open(target, include_cursor, config.fps)
        .map_err(|error| trf!("Captura: {error}", "Capture: {error}"))?;
    crate::priority::boost_gpu(capture.device());
    let (mut encoder, config, software) =
        Encoder::select(capture.device(), config, codec, force_software)?;
    let codec = encoder.parameters.codec;
    let mut source_size = capture.size();
    let mut turns = capture.turns();
    let mut generation = capture.generation();
    crate::log_info!(
        "Captura abierta: {} de {}x{} → {}x{} a {} FPS",
        match target {
            CaptureTarget::Monitor(_) => "pantalla",
            CaptureTarget::Window(_) => "ventana",
        },
        source_size.0,
        source_size.1,
        config.width,
        config.height,
        config.fps
    );
    let (mut nv12, mut layer) = scaling(&capture, source_size, include_cursor, target, &config)?;
    let mut painter = Painter::new(capture.device(), &config);
    let timer = FrameTimer::new();
    ready.send((config, codec, software)).map_err(|_| {
        tr!(
            "Se canceló el inicio de la captura.",
            "Capture startup was canceled."
        )
    })?;
    let mut packets = Vec::new();
    let interval = Duration::from_nanos(1_000_000_000 / u64::from(config.fps));
    let mut next = Duration::ZERO;
    let initial = std::time::Instant::now();
    let mut has_output = false;
    let mut last_frame = None;
    // Prepara las superficies mientras el MFT termina el fotograma anterior.
    // Serializar conversión y codificación reduce la cadencia con la GPU ocupada.
    let mut prepared = std::collections::VecDeque::new();
    // Deja cuatro de las doce muestras del pool para el MFT y la imagen retenida.
    // CPU sólo dispone de dos texturas alternadas: no preparar varias por delante.
    let capacity = if software { 1 } else { 8 };
    let mut stats = CaptureStats::new(config.fps);
    while !stop.load(Ordering::Relaxed) {
        stats.report(data);
        encoder.poll(&mut packets).map_err(|error| {
            trf!(
                "Salida del codificador {}: {error}",
                "{} encoder output: {error}",
                codec.name()
            )
        })?;
        for packet in packets.drain(..) {
            let parameters = packet.is_keyframe.then(|| encoder.parameters.clone());
            tx.send((packet, parameters)).map_err(|_| {
                tr!(
                    "Se cerró el historial de video.",
                    "The video history closed."
                )
            })?;
            has_output = true;
        }
        if !has_output && initial.elapsed() > Duration::from_secs(8) {
            return Err(trf!(
                "El codificador no entregó fotogramas {}.",
                "The encoder didn't deliver any {} frames.",
                codec.name()
            )
            .into());
        }
        while encoder.accepts_input() {
            let Some((frame, timestamp)) = prepared.pop_front() else {
                break;
            };
            encoder.submit(&frame, timestamp).map_err(|error| {
                trf!(
                    "Entrada del codificador {}: {error}",
                    "{} encoder input: {error}",
                    codec.name()
                )
            })?;
        }
        let now = clock.now()?;
        let mut advanced = false;
        if now >= next && prepared.len() < capacity {
            let Some(input) = encoder.input_frame()? else {
                // Deja que el codificador recupere todas las superficies si se saturó.
                stats.busy += 1;
                signal_pressure();
                last_frame = None;
                timer.wait(Duration::from_millis(1));
                continue;
            };
            painter.follow(&keys);
            if capture.generation() != generation {
                // Windows reabrió la duplicación, quizá con otra resolución o giro: el
                // codificador, el reloj y el historial siguen; el escalado se rehace.
                generation = capture.generation();
                let size = capture.size();
                (nv12, layer) = scaling(&capture, size, include_cursor, target, &config)
                    .map_err(|error| trf!("Captura: {error}", "Capture: {error}"))?;
                crate::log_info!(
                    "Captura: origen {}x{} → {}x{} tras reabrir la pantalla.",
                    source_size.0,
                    source_size.1,
                    size.0,
                    size.1
                );
                source_size = size;
                turns = capture.turns();
            }
            if painter.overlay.is_some() && layer.is_none() {
                match Layer::new(&capture, source_size, false, &config) {
                    Ok(created) => layer = Some(created),
                    Err(error) => painter.fail(&*error),
                }
            }
            let mut grab = || {
                let (mut flat, cursor) = match &mut layer {
                    Some(Layer {
                        bgra,
                        target,
                        cursor,
                        shown,
                    }) => (Some((bgra, target, shown)), cursor.as_mut()),
                    None => (None, None),
                };
                capture.with_frame(clock, cursor, |frame, cursor| {
                    screenshot::serve(&shots, frame, turns);
                    // Conserva el cursor como capa independiente durante la captura del monitor.
                    let cursor = cursor.filter(|cursor| cursor.needs_composition());
                    if let Some((_, _, shown)) = &mut flat {
                        **shown = None;
                    }
                    let Some((bgra, target, shown)) = flat
                        .as_mut()
                        .filter(|_| cursor.is_some() || painter.overlay.is_some())
                    else {
                        painter.drawn = None;
                        return Ok(nv12.stretch(frame, &input.texture, input.index)?);
                    };
                    bgra.stretch(frame, target, 0)?;
                    if let Some(cursor) = cursor {
                        cursor.render();
                    }
                    **shown = Some(target.clone());
                    nv12.stretch_texture(
                        &painter.paint(target),
                        config.width,
                        config.height,
                        &input.texture,
                        input.index,
                    )?;
                    Ok(())
                })
            };
            let mut source = grab()?;
            // DXGI ya espera una presentación. La captura de ventana es inmediata.
            // Dale una segunda oportunidad solo si queda margen, sin mover el reloj
            // del clip ni sondear continuamente mientras la pantalla está quieta.
            if !source
                && matches!(target, CaptureTarget::Window(_))
                && config.fps >= 60
                && last_frame.is_some()
                && clock.now()? < next + interval / 4
            {
                timer.wait(interval / 6);
                source = grab()?;
            }
            if source || last_frame.is_some() {
                if let Some(previous) = last_frame.as_ref().filter(|_| !source) {
                    // Con la pantalla quieta también se pulsan teclas.
                    let still = layer.as_ref().and_then(|layer| layer.shown.as_ref());
                    if let Some(image) = still.filter(|_| painter.outdated()) {
                        nv12.stretch_texture(
                            &painter.paint(image),
                            config.width,
                            config.height,
                            &input.texture,
                            input.index,
                        )?;
                        last_frame = Some(input.clone());
                    } else {
                        encoder.repeat(previous, &input);
                    }
                }
                let behind = now.saturating_sub(next);
                if next.is_zero() {
                    // No contar el arranque del dispositivo como fotogramas perdidos.
                    next = now;
                } else if behind >= interval {
                    signal_pressure();
                    let missed = behind.as_nanos() / interval.as_nanos();
                    stats.late += missed as u64;
                    next += Duration::from_nanos((missed * interval.as_nanos()) as u64);
                }
                // Retiene la muestra para que el pool no recicle la imagen que se repite.
                if source {
                    stats.fresh += 1;
                    last_frame = Some(input.clone());
                } else {
                    stats.repeated += 1;
                }
                if prepared.is_empty() && encoder.accepts_input() {
                    encoder.submit(&input, next).map_err(|error| {
                        trf!(
                            "Entrada del codificador {}: {error}",
                            "{} encoder input: {error}",
                            codec.name()
                        )
                    })?;
                } else {
                    prepared.push_back((input, next));
                }
                next += interval;
                advanced = true;
            }
        }
        if prepared.len() == capacity {
            signal_pressure();
        }
        let until_frame = next.saturating_sub(clock.now()?);
        // Si ya vence el siguiente cuadro, vuelve a consultar al codificador.
        // Sin imagen o con la cola llena se mantiene la espera para no girar en vacío.
        if advanced && until_frame.is_zero() && prepared.len() < capacity {
            continue;
        }
        timer.wait(if until_frame.is_zero() {
            Duration::from_millis(1)
        } else if !prepared.is_empty() {
            until_frame.min(Duration::from_millis(1))
        } else {
            until_frame
        });
    }
    drop(capture);
    let _ = encoder.finish();
    Ok(())
}

/// La imagen en color, antes de pasar a NV12, para dibujarle encima.
struct Layer {
    bgra: Scaler,
    target: ID3D11Texture2D,
    cursor: Option<Cursor>,
    /// La última imagen, todavía sin las teclas.
    shown: Option<ID3D11Texture2D>,
}

impl Layer {
    fn new(
        capture: &Capture,
        source_size: (u32, u32),
        include_cursor: bool,
        config: &VideoConfig,
    ) -> Result<Self> {
        let (width, height) = (config.width, config.height);
        let bgra = Scaler::new(
            capture.device(),
            source_size,
            width,
            height,
            config.fps,
            DXGI_FORMAT_B8G8R8A8_UNORM,
        )?;
        let target = bgra.create_target()?;
        let cursor = include_cursor
            .then(|| Cursor::new(capture.device(), &target, width, height))
            .transpose()?;
        Ok(Self {
            bgra,
            target,
            cursor,
            shown: None,
        })
    }
}

/// Dibuja las teclas en los fotogramas. Si falla, el clip se graba igual, sin ellas.
struct Painter {
    device: ID3D11Device,
    size: (u32, u32),
    compositor: Option<Compositor>,
    failed: bool,
    /// Lo que hay que dibujar ahora y lo que lleva el último fotograma.
    overlay: Option<(Overlay, u32)>,
    drawn: Option<(Overlay, u32)>,
}

impl Painter {
    fn new(device: &ID3D11Device, config: &VideoConfig) -> Self {
        let mut painter = Self {
            device: device.clone(),
            size: (config.width, config.height),
            compositor: None,
            failed: false,
            overlay: None,
            drawn: None,
        };
        if keys::painted().is_some() {
            painter.prepare();
        }
        painter
    }

    fn prepare(&mut self) {
        if self.compositor.is_none() && !self.failed {
            match Compositor::new(&self.device) {
                Ok(compositor) => self.compositor = Some(compositor),
                Err(error) => self.fail(&*error),
            }
        }
    }

    fn fail(&mut self, error: &dyn std::error::Error) {
        crate::log_warn!("No se pudieron dibujar las teclas en el video: {error}");
        self.failed = true;
        self.overlay = None;
    }

    fn follow(&mut self, live: &keys::Live) {
        self.overlay = live
            .get()
            .filter(|_| !self.failed)
            .and_then(|pressed| Some((keys::painted()?, pressed)));
    }

    fn outdated(&self) -> bool {
        self.overlay != self.drawn
    }

    fn paint(&mut self, image: &ID3D11Texture2D) -> ID3D11Texture2D {
        if self.overlay.is_some() {
            self.prepare();
        }
        self.drawn = self.overlay;
        if let (Some(keys), Some(compositor)) = (self.overlay, &mut self.compositor) {
            match compositor.over(image, self.size, keys) {
                Ok(painted) => return painted,
                Err(error) => self.fail(&*error),
            }
        }
        image.clone()
    }
}

/// Escalado a NV12 y, si se pide el cursor en una pantalla, la capa donde se dibuja, para
/// el tamaño de origen actual.
fn scaling(
    capture: &Capture,
    source_size: (u32, u32),
    include_cursor: bool,
    target: CaptureTarget,
    config: &VideoConfig,
) -> Result<(Scaler, Option<Layer>)> {
    let nv12 = Scaler::new(
        capture.device(),
        source_size,
        config.width,
        config.height,
        config.fps,
        DXGI_FORMAT_NV12,
    )?;
    let layer = (include_cursor && matches!(target, CaptureTarget::Monitor(_)))
        .then(|| Layer::new(capture, source_size, true, config))
        .transpose()?;
    Ok((nv12, layer))
}

/// Cuenta lo que realmente entra al replay para el registro de diagnóstico: un clip
/// "a 120 FPS" con 60 imágenes nuevas por segundo se ve como uno a 60.
struct CaptureStats {
    fps: u32,
    since: std::time::Instant,
    sampled: std::time::Instant,
    previous: u64,
    fresh: u64,
    repeated: u64,
    late: u64,
    busy: u64,
}

impl CaptureStats {
    const PERIOD: Duration = Duration::from_secs(30);

    fn new(fps: u32) -> Self {
        Self {
            fps,
            since: std::time::Instant::now(),
            sampled: std::time::Instant::now(),
            previous: 0,
            fresh: 0,
            repeated: 0,
            late: 0,
            busy: 0,
        }
    }

    fn report(&mut self, data: &Mutex<Buffer>) {
        let sample = self.sampled.elapsed();
        if sample >= Duration::from_secs(2) {
            let rate = (self.fresh - self.previous) as f64 / sample.as_secs_f64();
            // La lectura de la interfaz nunca debe detener la captura.
            if let Ok(mut buffer) = data.try_lock() {
                buffer.fresh_fps = Some((rate.round() as u32).min(self.fps));
                self.sampled = std::time::Instant::now();
                self.previous = self.fresh;
            }
        }
        let elapsed = self.since.elapsed();
        if elapsed < Self::PERIOD {
            return;
        }
        let seconds = elapsed.as_secs_f64();
        crate::log_detail!(
            "Captura, últimos {seconds:.0} s: {} imágenes nuevas/s y {} repetidas/s (objetivo {} FPS); {} huecos por retraso; {} esperas del codificador.",
            crate::logs::tenths(self.fresh as f64 / seconds),
            crate::logs::tenths(self.repeated as f64 / seconds),
            self.fps,
            self.late,
            self.busy
        );
        *self = Self::new(self.fps);
    }
}

struct FrameTimer(Option<HANDLE>);

impl FrameTimer {
    fn new() -> Self {
        Self(unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE.0 | SYNCHRONIZATION_SYNCHRONIZE.0,
            )
            .ok()
        })
    }

    fn wait(&self, delay: Duration) {
        let due = -(delay.as_nanos().div_ceil(100) as i64);
        let waited = self.0.is_some_and(|timer| unsafe {
            SetWaitableTimer(timer, &due, 0, None, None, false).is_ok()
                && WaitForSingleObject(timer, INFINITE) == WAIT_OBJECT_0
        });
        if !waited {
            thread::sleep(delay);
        }
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        if let Some(timer) = self.0 {
            unsafe {
                let _ = CloseHandle(timer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Parameters;
    use win_native_media::encoder::EncodedSample;
    use windows_capture::window::Window;

    #[test]
    fn exporta_una_pista_mezclada_o_pistas_separadas() -> Result<()> {
        use win_native_media::audio::EncodedAudio;

        let old: audio::Settings = serde_json::from_str(r#"{"tracks":{}}"#)?;
        assert_eq!(old.clip_audio, audio::ClipAudio::Separate);

        let mut spool = storage::Writer::default();
        let frames = [spool.append(EncodedSample {
            timestamp: Duration::from_secs(1),
            is_keyframe: true,
            data: vec![0, 0, 0, 1, 0x65, 0x80],
        })?];
        let video = mp4::Video {
            width: 1280,
            height: 720,
            fps: 30,
            parameters: Parameters {
                sps: vec![0x67, 0x64, 0, 0x1f],
                pps: vec![0x68, 0xce, 0x3c, 0x80],
                ..Default::default()
            },
        };
        let track = |name: &str| audio::History {
            name: name.into(),
            channels: 2,
            packets: [Arc::new(EncodedAudio {
                timestamp: Duration::from_secs(1),
                data: vec![0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c],
            })]
            .into(),
            wave: Default::default(),
        };
        let cases = [
            (mp4::Audio::Mixed(Some(track("Mezcla"))), 1),
            (mp4::Audio::Mixed(None), 1),
            (
                mp4::Audio::Separate(
                    [
                        ("mix".into(), track("Mezcla")),
                        ("app:discord".into(), track("Discord")),
                    ]
                    .into(),
                ),
                2,
            ),
        ];
        for (index, (audio, expected)) in cases.into_iter().enumerate() {
            let path = std::env::temp_dir().join(format!(
                "cut-audio-export-{}-{index}.mp4",
                std::process::id()
            ));
            let result = (|| -> Result<_> {
                mp4::write(
                    &path,
                    fs::File::create(&path)?,
                    &video,
                    &frames,
                    &audio,
                    &[],
                )?;
                assert!(
                    fs::read(&path)?
                        .windows(15)
                        .any(|bytes| bytes == b"colrnclx\0\x01\0\x01\0\x01\0"),
                    "El MP4 debe declarar BT.709 limitado"
                );
                let file = fs::File::open(&path)?;
                let len = file.metadata()?.len();
                let reader = ::mp4::Mp4Reader::read_header(std::io::BufReader::new(file), len)?;
                let count = reader
                    .tracks()
                    .values()
                    .filter(|track| matches!(track.track_type(), Ok(::mp4::TrackType::Audio)))
                    .count();
                let mut audio: Vec<_> = reader
                    .tracks()
                    .values()
                    .filter(|track| matches!(track.track_type(), Ok(::mp4::TrackType::Audio)))
                    .collect();
                audio.sort_by_key(|track| track.track_id());
                for (i, track) in audio.iter().enumerate() {
                    assert_eq!(track.trak.tkhd.alternate_group, 1);
                    assert_eq!(track.trak.tkhd.flags & 1, u32::from(i == 0));
                }
                Ok(count)
            })();
            let _ = fs::remove_file(path);
            assert_eq!(result?, expected);
        }
        Ok(())
    }

    #[test]
    fn rechaza_historial_congelado() {
        let last = Duration::from_secs(120);
        assert!(check_freshness(last, Duration::from_secs(121)).is_ok());
        assert!(check_freshness(last, Duration::from_secs(129)).is_err());
    }

    #[test]
    fn exportacion_conserva_diez_minutos_en_pelicula_y_pistas() -> Result<()> {
        let mut spool = storage::Writer::default();
        let frames = (0..18000)
            .map(|i| {
                spool.append(EncodedSample {
                    timestamp: Duration::from_nanos(i * 1_000_000_000 / 30),
                    is_keyframe: i % 30 == 0,
                    data: vec![0, 0, 0, 1, 0x65, 0x80],
                })
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        let video = mp4::Video {
            width: 1280,
            height: 720,
            fps: 30,
            parameters: Parameters {
                sps: vec![0x67, 0x64, 0, 0x1f],
                pps: vec![0x68, 0xce, 0x3c, 0x80],
                ..Default::default()
            },
        };
        let path = std::env::temp_dir().join(format!(
            "cut-duration-regression-{}.mp4",
            std::process::id()
        ));
        let pressed = [(0., 1), (0.25, 3), (0.5, 0)];
        mp4::write(
            &path,
            fs::File::create(&path)?,
            &video,
            &frames,
            &mp4::Audio::Mixed(None),
            &pressed,
        )?;
        assert_eq!(mp4::presses(&path), pressed);
        let file = fs::File::open(&path)?;
        let reader = ::mp4::Mp4Reader::read_header(
            std::io::BufReader::new(file),
            fs::metadata(&path)?.len(),
        )?;
        let movie = reader.duration();
        let tracks: Vec<_> = reader
            .tracks()
            .values()
            .map(|track| track.duration())
            .collect();
        drop(reader);
        fs::remove_file(path)?;
        assert_eq!(movie, Duration::from_secs(600));
        assert!(
            tracks
                .iter()
                .all(|duration| *duration == Duration::from_secs(600))
        );
        Ok(())
    }

    #[test]
    #[ignore = "Reutiliza un MP4 real indicado en CUT_VERIFY_MP4 sin volver a capturar"]
    fn reexporta_material_real_y_verifica_duracion() -> Result<()> {
        let input = std::env::var_os("CUT_VERIFY_MP4").ok_or("Falta CUT_VERIFY_MP4")?;
        let file = fs::File::open(&input)?;
        let mut reader = ::mp4::Mp4Reader::read_header(
            std::io::BufReader::new(file),
            fs::metadata(&input)?.len(),
        )?;
        let track = reader
            .tracks()
            .values()
            .find(|track| matches!(track.track_type(), Ok(::mp4::TrackType::Video)))
            .ok_or("Falta video")?;
        let (id, scale, count) = (track.track_id(), track.timescale(), track.sample_count());
        let video = mp4::Video {
            width: track.width() as u32,
            height: track.height() as u32,
            fps: track.frame_rate().round() as u32,
            parameters: Parameters {
                sps: track.sequence_parameter_set()?.to_vec(),
                pps: track.picture_parameter_set()?.to_vec(),
                ..Default::default()
            },
        };
        let to_time = |ticks: u64, scale: u32| {
            Duration::from_nanos((u128::from(ticks) * 1_000_000_000 / u128::from(scale)) as u64)
        };
        let mut spool = storage::Writer::default();
        let mut frames = Vec::new();
        for i in 1..=count {
            let sample = reader.read_sample(id, i)?.ok_or("Falta muestra de video")?;
            let mut data = Vec::new();
            let mut avcc = sample.bytes.as_ref();
            while !avcc.is_empty() {
                let prefix: [u8; 4] = avcc.get(..4).ok_or("NAL incompleta")?.try_into()?;
                let length = u32::from_be_bytes(prefix) as usize;
                let nalu = avcc.get(4..4 + length).ok_or("NAL truncada")?;
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(nalu);
                avcc = &avcc[4 + length..];
            }
            frames.push(spool.append(EncodedSample {
                timestamp: to_time(sample.start_time, scale),
                is_keyframe: sample.is_sync,
                data,
            })?);
        }
        let track = reader
            .tracks()
            .values()
            .filter(|track| matches!(track.track_type(), Ok(::mp4::TrackType::Audio)))
            .min_by_key(|track| track.track_id())
            .ok_or("Falta audio")?;
        let (id, scale, count) = (track.track_id(), track.timescale(), track.sample_count());
        let channels = if track.channel_config()? == ::mp4::ChannelConfig::Mono {
            1
        } else {
            2
        };
        let mut history = audio::History {
            name: "Mezcla".into(),
            channels,
            packets: Default::default(),
            wave: Default::default(),
        };
        for i in 1..=count {
            let sample = reader.read_sample(id, i)?.ok_or("Falta muestra de audio")?;
            history
                .packets
                .push_back(Arc::new(win_native_media::audio::EncodedAudio {
                    timestamp: to_time(sample.start_time, scale),
                    data: sample.bytes.to_vec(),
                }));
        }
        let path = std::env::temp_dir()
            .join("cut-verificacion")
            .join(format!("Cut-10min-corregido-{}.mp4", std::process::id()));
        mp4::write(
            &path,
            fs::File::create(&path)?,
            &video,
            &frames,
            &mp4::Audio::Mixed(Some(history)),
            &[],
        )?;
        let file = fs::File::open(&path)?;
        let reader = ::mp4::Mp4Reader::read_header(
            std::io::BufReader::new(file),
            fs::metadata(&path)?.len(),
        )?;
        assert!(reader.duration() >= Duration::from_secs(598));
        let video = reader
            .tracks()
            .values()
            .find(|track| matches!(track.track_type(), Ok(::mp4::TrackType::Video)))
            .unwrap();
        assert_eq!(video.sample_count() as usize, frames.len());
        assert!(reader.duration().abs_diff(video.duration()) < Duration::from_millis(25));
        println!(
            "{}: {:?}, {} fotogramas preservados",
            path.display(),
            reader.duration(),
            frames.len()
        );
        Ok(())
    }

    #[test]
    #[ignore = "Requiere Windows interactivo y más de dos minutos de captura real"]
    fn historial_sigue_avanzando_despues_de_llenarse() -> Result<()> {
        let replay = Replay::start(
            Profile {
                id: "0".into(),
                monitor: true,
                height: 1080,
                fps: 120,
                bitrate: 40,
                seconds: 120,
                cursor: false,
                codec: Codec::H264,
                storage: Storage::Memory,
            },
            Default::default(),
        )?;
        espera_frames(&replay, 120)?;
        let first = replay.snapshot(None)?;
        thread::sleep(Duration::from_secs(12));
        let second = replay.snapshot(None)?;
        let advance = |a: &Frame, b: &Frame| b.timestamp.saturating_sub(a.timestamp);
        assert!(advance(&first.samples[0], &second.samples[0]) >= Duration::from_secs(9));
        assert!(
            advance(
                first.samples.last().unwrap(),
                second.samples.last().unwrap()
            ) >= Duration::from_secs(11)
        );
        Ok(())
    }

    #[test]
    #[ignore = "Requiere Windows interactivo, GPU y más de diez minutos de captura real"]
    fn retiene_y_exporta_diez_minutos_reales() -> Result<()> {
        let codec = match std::env::var("CUT_TEST_CODEC").as_deref() {
            Ok("hevc") => Codec::Hevc,
            Ok("av1") => Codec::Av1,
            Ok("h264") | Err(_) => Codec::H264,
            _ => return Err("CUT_TEST_CODEC debe ser h264, hevc o av1".into()),
        };
        let replay = Replay::start(
            Profile {
                id: "0".into(),
                monitor: true,
                height: 720,
                fps: 30,
                bitrate: 20,
                seconds: 600,
                cursor: true,
                codec,
                storage: if codec == Codec::H264 {
                    Storage::Memory
                } else {
                    Storage::Auto
                },
            },
            Default::default(),
        )?;
        assert_eq!(replay.profile.codec, codec);
        println!("Replay largo {codec:?}, disco={}", replay.profile.on_disk());
        espera_frames(&replay, 600)?;
        let before = replay.snapshot(None)?;
        let last = before.samples.last().unwrap().timestamp;
        drop(before);
        let recovered = crate::capture_gpu::RECOVERED.load(Ordering::Relaxed);
        crate::capture_gpu::SIMULATE_ACCESS_LOST.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_secs(4));
        assert!(crate::capture_gpu::RECOVERED.load(Ordering::Relaxed) > recovered);
        let snapshot = replay.snapshot(None)?;
        assert!(snapshot.samples.iter().any(|f| f.timestamp == last));
        assert!(snapshot.samples.last().unwrap().timestamp >= last + Duration::from_secs(3));
        let elapsed = snapshot
            .samples
            .last()
            .unwrap()
            .timestamp
            .saturating_sub(snapshot.samples.first().unwrap().timestamp);
        assert!(
            elapsed >= Duration::from_secs(598),
            "Historial incompleto: {elapsed:?}"
        );
        drop(replay);
        let root = std::env::temp_dir().join(format!("cut-long-{}", std::process::id()));
        let path = snapshot.save(&root)?;
        let written = mp4::parameters(&path).map(|p| p.codec);
        let file = fs::File::open(&path)?;
        let length = file.metadata()?.len();
        let duration = ::mp4::Mp4Reader::read_header(std::io::BufReader::new(file), length)
            .map(|r| r.duration());
        fs::remove_file(&path)?;
        if path.parent() != Some(root.as_path()) {
            let _ = fs::remove_dir(path.parent().unwrap());
        }
        let _ = fs::remove_dir(root);
        let duration = duration?;
        assert_eq!(written, (codec != Codec::H264).then_some(codec));
        assert!((Duration::from_secs(598)..Duration::from_secs(603)).contains(&duration));
        println!("Replay real de diez minutos: {codec:?} {duration:?}");
        Ok(())
    }

    #[test]
    #[ignore = "Requiere una ventana de prueba 4:3 visible en Windows"]
    fn captura_ventana_y_guarda_mp4() -> Result<()> {
        let title = "Cut WGC 4x3 test pattern";
        let window = Window::from_name(title)?;
        prueba_clipear((window.as_raw_hwnd() as isize).to_string(), false)
    }

    #[test]
    #[ignore = "Requiere una sesión interactiva de Windows"]
    fn captura_monitor_y_guarda_mp4() -> Result<()> {
        prueba_clipear("0".into(), true)
    }

    #[test]
    #[ignore = "Requiere escritorio Windows y encoder H.264 de Windows; fuerza CPU sin desactivar la GPU"]
    fn respaldo_cpu_captura_y_exporta_1080p30_en_ram() -> Result<()> {
        let capture = Replay::start_with_encoder(
            Profile {
                id: "0".into(),
                monitor: true,
                height: 2160,
                fps: 120,
                bitrate: 80,
                seconds: 15,
                cursor: false,
                codec: Codec::H264,
                storage: Storage::Memory,
            },
            Default::default(),
            true,
        )?;
        assert!(capture.software_encoding);
        assert_eq!(
            (
                capture.profile.height,
                capture.profile.fps,
                capture.profile.bitrate
            ),
            (1080, 30, 20)
        );
        espera_frames(&capture, 4)?;
        assert!(capture.metrics().0 > 0);
        let snapshot = capture.snapshot(None)?;
        assert_eq!(
            (
                snapshot.video.width,
                snapshot.video.height,
                snapshot.video.fps
            ),
            (1920, 1080, 30)
        );
        let path = snapshot.save(&std::env::temp_dir().join("cut-cpu-verificacion"))?;
        let file = fs::File::open(&path)?;
        let reader = ::mp4::Mp4Reader::read_header(
            std::io::BufReader::new(file),
            fs::metadata(&path)?.len(),
        )?;
        assert!(reader.duration() >= Duration::from_secs(3));
        println!(
            "Respaldo Windows H.264 CPU: {} ({:?})",
            path.display(),
            reader.duration()
        );
        Ok(())
    }

    #[test]
    #[ignore = "Requiere escritorio Windows, GPU y unos 42 segundos; verifica ventana móvil real en GPU/CPU"]
    fn replay_ram_exporta_ultimos_quince_segundos_y_sigue_capturando() -> Result<()> {
        // También con el historial en archivos temporales.
        for (force_software, disk) in [(false, false), (true, false), (false, true)] {
            let capture = Replay::start_with_encoder(
                Profile {
                    id: "0".into(),
                    monitor: true,
                    height: 720,
                    fps: 30,
                    bitrate: 10,
                    seconds: 15,
                    cursor: false,
                    codec: Codec::H264,
                    storage: if disk { Storage::Disk } else { Storage::Memory },
                },
                Default::default(),
                force_software,
            )?;
            espera_frames(&capture, 15)?;
            let first = capture.snapshot(None)?;
            let initial_start = first.samples.first().unwrap().timestamp;
            let initial_end = first.samples.last().unwrap().timestamp;
            let directory = std::env::temp_dir().join("cut-ram-verificacion");
            let saved_directory = directory.clone();
            let export =
                thread::spawn(move || first.save(&saved_directory).map_err(|e| e.to_string()));
            thread::sleep(Duration::from_secs(5));
            let second = capture.snapshot(None)?;
            let start = second.samples.first().unwrap().timestamp;
            let end = second.samples.last().unwrap().timestamp;
            assert!(
                start >= initial_start + Duration::from_secs(3),
                "El inicio no avanzó: {initial_start:?} -> {start:?}"
            );
            assert!(
                end >= initial_end + Duration::from_secs(4),
                "La captura se detuvo al guardar"
            );
            assert!(
                end - start <= Duration::from_secs(17),
                "Se acumuló video desde el inicio"
            );
            let first_path = export
                .join()
                .map_err(|_| "Falló el hilo de exportación")??;
            let second_path = second.save(&directory)?;
            assert_ne!(first_path, second_path);
            let file = fs::File::open(&second_path)?;
            let reader = ::mp4::Mp4Reader::read_header(
                std::io::BufReader::new(file),
                fs::metadata(&second_path)?.len(),
            )?;
            assert!(
                (Duration::from_secs(14)..Duration::from_secs(17)).contains(&reader.duration())
            );
            // El segundo atajo guarda solo los últimos segundos, con su audio alineado.
            let short = capture
                .snapshot(Some(Duration::from_secs(5)))?
                .save(&directory)?;
            let reader = ::mp4::Mp4Reader::read_header(
                std::io::BufReader::new(fs::File::open(&short)?),
                fs::metadata(&short)?.len(),
            )?;
            assert!(
                (Duration::from_millis(4900)..Duration::from_secs(8)).contains(&reader.duration()),
                "El clip corto dura {:?}",
                reader.duration()
            );
            println!(
                "{}: {:?}, sesión {:?}, inicio {:?}, {} bytes RAM",
                if capture.software_encoding {
                    "CPU"
                } else {
                    "GPU"
                },
                reader.duration(),
                end,
                start,
                capture.metrics().0
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requiere la ventana de prueba visible y mueve temporalmente el cursor"]
    fn capturar_cursor_en_monitor_y_ventana() -> Result<()> {
        use windows::Win32::{
            Foundation::POINT,
            UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos},
        };
        let window = Window::from_name("Cut WGC 4x3 test pattern")?;
        let rect = window.rect()?;
        let mut previous = POINT::default();
        unsafe { GetCursorPos(&mut previous)? };
        let result = (|| {
            for monitor in [true, false] {
                for cursor in [false, true] {
                    let profile = Profile {
                        id: if monitor {
                            "0".into()
                        } else {
                            (window.as_raw_hwnd() as isize).to_string()
                        },
                        monitor,
                        height: 720,
                        fps: 30,
                        bitrate: 10,
                        seconds: 15,
                        cursor,
                        codec: Codec::H264,
                        storage: Storage::Memory,
                    };
                    let replay = Replay::start(profile, Default::default())?;
                    thread::sleep(Duration::from_millis(700));
                    unsafe {
                        SetCursorPos(rect.left + 100, rect.top + 110)?;
                        SetCursorPos(rect.left + 110, rect.top + 120)?;
                    }
                    espera_frames(&replay, 2)?;
                    let path = replay
                        .snapshot(None)?
                        .save(&std::env::temp_dir().join("cut-verificacion"))?;
                    println!("monitor={monitor} cursor={cursor} {}", path.display());
                }
            }
            Ok(())
        })();
        let _ = unsafe { SetCursorPos(previous.x, previous.y) };
        result
    }

    #[test]
    #[ignore = "Requiere una sesión interactiva de Windows y codificador H.264 por GPU"]
    fn captura_monitor_120fps_reanuda_y_supera_dos_segundos() -> Result<()> {
        let mut profile = Profile {
            id: "0".into(),
            monitor: true,
            height: 1080,
            fps: 60,
            bitrate: 20,
            seconds: 120,
            cursor: false,
            codec: Codec::H264,
            storage: Storage::Memory,
        };
        let capture = Replay::start(profile.clone(), Default::default())?;
        espera_frames(&capture, 3)?;
        println!("Captura inicial: más de 2 s");
        capture.pause();
        drop(capture);
        println!("Sesión anterior liberada");
        profile.fps = 120;
        profile.bitrate = 80;
        let capture = Replay::start(profile, Default::default())?;
        assert!(
            !capture.software_encoding,
            "Esta prueba requiere un encoder por hardware disponible."
        );
        espera_frames(&capture, 6)?;
        let output = std::env::temp_dir().join("cut-verificacion");
        let first = capture.snapshot(None)?.save(&output)?;
        espera_frames(&capture, 7)?;
        let second = capture.snapshot(None)?.save(&output)?;
        assert_ne!(first, second);
        println!("{}\n{}", first.display(), second.display());
        Ok(())
    }

    #[test]
    #[ignore = "Requiere una sesión interactiva de Windows con la pantalla 0"]
    fn pantalla_perdida_se_retoma_sin_reiniciar_el_replay() -> Result<()> {
        for codec in Codec::ALL {
            let support = crate::codec::support(codec);
            println!("{codec:?} {support:?}");
            if !support.records {
                println!("Sin codificador {codec:?}, se comprueba el respaldo por separado");
            }
            prueba_recuperacion(codec, support.records)?;
        }
        Ok(())
    }

    fn prueba_recuperacion(codec: Codec, supported: bool) -> Result<()> {
        use std::sync::atomic::Ordering;
        for (storage, cursor, seconds, fps, bitrate, cpu) in [
            (Storage::Memory, false, 15, 30, 10, false),
            (Storage::Memory, true, 15, 30, 10, true),
            (Storage::Disk, false, 15, 30, 10, true),
            (Storage::Disk, true, 15, 30, 10, false),
            (Storage::Auto, false, 15, 30, 10, false),
            (Storage::Auto, true, 600, 120, 20, false),
        ] {
            // El codificador de respaldo por CPU solo produce H.264.
            if cpu && codec != Codec::H264 {
                continue;
            }
            let settings = audio::Settings {
                clip_audio: audio::ClipAudio::Mixed,
                ..Default::default()
            };
            let replay = Replay::start_with_encoder(
                Profile {
                    id: "0".into(),
                    monitor: true,
                    height: 720,
                    fps,
                    bitrate,
                    seconds,
                    cursor,
                    codec,
                    storage,
                },
                Arc::new(Mutex::new(Arc::new(settings))),
                cpu,
            )?;
            let actual = replay.profile.codec;
            if supported {
                assert_eq!(actual, codec, "El codificador solicitado no se abrió");
            }
            let disk = replay.profile.on_disk();
            println!(
                "Pedido={codec:?} efectivo={actual:?} {storage:?} disco={disk} cursor={cursor} CPU={} fps={fps}",
                replay.software_encoding
            );
            espera_frames(&replay, 2)?;
            let before = replay.snapshot(None)?;
            let first = before.samples.first().unwrap().timestamp;
            let last = before.samples.last().unwrap().timestamp;
            let recovered = crate::capture_gpu::RECOVERED.load(Ordering::Relaxed);
            crate::capture_gpu::SIMULATE_ACCESS_LOST.store(true, Ordering::Relaxed);
            espera_frames(&replay, 5)?;
            assert!(
                crate::capture_gpu::RECOVERED.load(Ordering::Relaxed) > recovered,
                "La pantalla no se reabrió (cursor={cursor})"
            );
            assert!(
                !crate::capture_gpu::SIMULATE_ACCESS_LOST.load(Ordering::Relaxed),
                "La captura no pasó por la pérdida simulada"
            );
            assert!(replay.active() && !replay.stalled());
            let after = replay.snapshot(None)?;
            assert!(after.samples.len() > before.samples.len());
            for (old, new) in before.samples.iter().zip(&after.samples) {
                assert_eq!(old.timestamp, new.timestamp);
                assert!(old.bytes()? == new.bytes()?, "Cambió un fotograma anterior");
            }
            for frame in [&after.samples[0], after.samples.last().unwrap()] {
                assert_eq!(matches!(frame.bytes()?, std::borrow::Cow::Owned(_)), disk);
            }
            let mp4::Audio::Mixed(Some(track)) = &after.audio else {
                return Err("Falta el historial de audio".into());
            };
            assert!(track.packets.front().unwrap().timestamp < last);
            assert!(track.packets.back().unwrap().timestamp > last + Duration::from_secs(1));
            assert_eq!(
                after.samples.first().unwrap().timestamp,
                first,
                "Se perdió el historial anterior al corte"
            );
            assert!(after.samples.last().unwrap().timestamp >= last + Duration::from_secs(2));
            assert!(
                replay.metrics().1.is_some_and(|fps| fps > 0),
                "Sin video nuevo tras la recuperación (cursor={cursor})"
            );
            drop(before);
            // Con el historial lleno solo deben salir los grupos que ya caducaron.
            let after = if !cpu && storage != Storage::Auto {
                drop(after);
                espera_frames(&replay, seconds)?;
                let full = replay.snapshot(None)?;
                let previous = full.samples.last().unwrap();
                let recovered = crate::capture_gpu::RECOVERED.load(Ordering::Relaxed);
                crate::capture_gpu::SIMULATE_ACCESS_LOST.store(true, Ordering::Relaxed);
                thread::sleep(Duration::from_secs(3));
                let rolling = replay.snapshot(None)?;
                assert!(crate::capture_gpu::RECOVERED.load(Ordering::Relaxed) > recovered);
                assert!(rolling.samples[0].timestamp > full.samples[0].timestamp);
                let kept = rolling
                    .samples
                    .iter()
                    .find(|f| f.timestamp == previous.timestamp)
                    .ok_or("Se perdió el último fotograma anterior al segundo corte")?;
                assert!(kept.bytes()? == previous.bytes()?);
                assert!(
                    rolling.samples.last().unwrap().timestamp
                        > previous.timestamp + Duration::from_secs(2)
                );
                rolling
            } else {
                after
            };
            let count = after.samples.len();
            let expected = after.samples.last().unwrap().timestamp - after.samples[0].timestamp
                + Duration::from_secs_f64(1. / fps as f64);
            if !cpu && storage != Storage::Auto {
                assert!((Duration::from_secs(14)..Duration::from_secs(17)).contains(&expected));
            }
            drop(replay);
            let root = std::env::temp_dir().join(format!("cut-recovery-{}", std::process::id()));
            let path = after.save(&root)?;
            let written = mp4::parameters(&path).map(|p| p.codec);
            let file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            let reader = ::mp4::Mp4Reader::read_header(std::io::BufReader::new(file), len);
            let tracks = reader.map(|r| {
                r.tracks()
                    .values()
                    .map(|t| (t.track_type().unwrap(), t.sample_count(), t.duration()))
                    .collect::<Vec<_>>()
            });
            fs::remove_file(&path)?;
            if path.parent() != Some(root.as_path()) {
                let _ = fs::remove_dir(path.parent().unwrap());
            }
            let _ = fs::remove_dir(root);
            let tracks = tracks?;
            assert_eq!(written, (actual != Codec::H264).then_some(actual));
            println!("{tracks:?}");
            assert!(tracks.iter().any(
                |(kind, n, _)| matches!(kind, ::mp4::TrackType::Video) && *n as usize == count
            ));
            assert!(
                tracks
                    .iter()
                    .any(|(kind, _, _)| matches!(kind, ::mp4::TrackType::Audio))
            );
            assert!(
                tracks
                    .iter()
                    .all(|(_, _, duration)| duration.abs_diff(expected) < Duration::from_millis(50))
            );
        }
        Ok(())
    }

    fn prueba_clipear(id: String, monitor: bool) -> Result<()> {
        let replay = Replay::start(
            Profile {
                id,
                monitor,
                height: 720,
                fps: 30,
                bitrate: 10,
                seconds: 15,
                cursor: false,
                codec: Codec::H264,
                storage: Storage::Memory,
            },
            Default::default(),
        )?;
        espera_frames(&replay, 4)?;
        let path = replay
            .snapshot(None)?
            .save(&std::env::temp_dir().join("cut-verificacion"))?;
        println!("{}", path.display());
        Ok(())
    }

    fn espera_frames(replay: &Replay, expected: u64) -> Result<()> {
        let limit = std::time::Instant::now() + Duration::from_secs(expected + 10);
        loop {
            let (seconds, error) = replay.status();
            if let Some(error) = error {
                return Err(error.into());
            }
            if seconds >= expected {
                break;
            }
            if std::time::Instant::now() >= limit {
                return Err(format!(
                    "El replay se quedó en {seconds} s cuando se esperaban {expected} s."
                )
                .into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}
