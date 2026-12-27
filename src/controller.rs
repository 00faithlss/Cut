use crate::{
    audio,
    export_folder::Folder,
    mixer_cache::MixerCache,
    replay::{Profile, Replay, Snapshot},
    updates::Check,
};

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_capture::{monitor::Monitor, window::Window};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Source {
    pub id: String,
    pub label: String,
    /// Ejecutable de la ventana, sin extensión; vacío en las pantallas.
    pub process: String,
}

/// Cómo reconocer una ventana aunque Windows le asigne otro HWND o cambie su título
/// (FiveM, por ejemplo, pone el nombre del servidor en el título).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct WindowIdentity {
    pub label: String,
    #[serde(default)]
    pub process: String,
}

// Conserva el JSON anterior (Profile) y añade la identidad de la ventana para
// recuperarla cuando Windows le asigne otro HWND.
#[derive(serde::Deserialize, serde::Serialize)]
struct StoredCapture {
    #[serde(flatten)]
    profile: Profile,
    #[serde(default)]
    source_label: Option<String>,
    #[serde(default)]
    source_process: Option<String>,
    /// Última ventana elegida, aunque ahora se capture la pantalla completa.
    #[serde(default)]
    last_window: Option<WindowIdentity>,
}

fn unique(sources: &[Source], matches: impl Fn(&Source) -> bool) -> Option<&Source> {
    let mut found = sources.iter().filter(|source| matches(source));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn resolve_source<'a>(
    profile: &Profile,
    label: Option<&str>,
    process: Option<&str>,
    sources: &'a [Source],
) -> Option<&'a Source> {
    let by_id = sources.iter().find(|source| source.id == profile.id);
    let process = process.filter(|process| !process.is_empty());
    if let Some(label) = label {
        if let Some(source) = by_id.filter(|source| source.label == label) {
            return Some(source);
        }
        if let Some(source) = unique(sources, |source| source.label == label) {
            return Some(source);
        }
        if !profile.monitor {
            // Mismo HWND y mismo programa: sólo cambió el título.
            if let Some(process) = process {
                if let Some(source) = by_id.filter(|source| source.process == process) {
                    return Some(source);
                }
                return unique(sources, |source| source.process == process);
            }
            return None;
        }
    }
    by_id.or_else(|| profile.monitor.then(|| sources.first()).flatten())
}

/// La ventana que conviene ofrecer al pasar a "Ventana del juego": la última usada si
/// sigue abierta, si no la primera de la lista.
pub fn preferred_window<'a>(
    windows: &'a [Source],
    last: Option<&WindowIdentity>,
) -> Option<&'a Source> {
    last.and_then(|last| {
        unique(windows, |source| source.label == last.label).or_else(|| {
            (!last.process.is_empty())
                .then(|| unique(windows, |source| source.process == last.process))
                .flatten()
        })
    })
    .or_else(|| windows.first())
}

/// Por qué no se puede capturar una ventana en este Windows; `None` si se puede.
fn window_capture() -> Option<String> {
    crate::compat::Capabilities::current()
        .map_err(|error| error.to_string())
        .and_then(|cap| cap.check_window_capture(false).map_err(str::to_owned))
        .err()
}

fn describe(profile: &Profile, label: Option<&str>) -> String {
    format!(
        "{} «{}» · {}p · {} FPS · {} Mb/s · {} · {} s · cursor {} · historial en {}",
        if profile.monitor {
            "pantalla"
        } else {
            "ventana"
        },
        label.unwrap_or("?"),
        profile.height,
        profile.fps,
        profile.bitrate,
        profile.codec.name(),
        profile.seconds,
        if profile.cursor { "sí" } else { "no" },
        match (profile.storage, profile.on_disk()) {
            (crate::replay::Storage::Auto, true) => "disco (automático)",
            (crate::replay::Storage::Auto, false) => "memoria (automático)",
            (_, true) => "disco",
            (_, false) => "memoria",
        }
    )
}

fn yes(on: bool) -> &'static str {
    if on { "sí" } else { "no" }
}

fn keys_label(mode: crate::keys::Mode) -> &'static str {
    match mode {
        crate::keys::Mode::Off => "no",
        crate::keys::Mode::Apart => "aparte de la imagen",
        crate::keys::Mode::Painted(_) => "en la imagen",
    }
}

fn shortcuts(keys: crate::hotkey::Keys) -> [(&'static str, Option<crate::hotkey::Binding>); 4] {
    [
        ("guardar", Some(keys.save)),
        ("clip corto", keys.short),
        ("grabar", keys.record),
        ("pantallazo", keys.shot),
    ]
}

fn note_keys(old: crate::hotkey::Keys, new: crate::hotkey::Keys) {
    for ((name, old), (_, new)) in shortcuts(old).into_iter().zip(shortcuts(new)) {
        if old != new {
            crate::log_info!(target: "atajos", "Atajo de {name}: {}.", key_label(new));
        }
    }
}

fn key_label(key: Option<crate::hotkey::Binding>) -> String {
    key.map_or_else(|| "desactivado".into(), crate::hotkey::Binding::label)
}

/// Anota lo que cambió del audio entre dos momentos.
fn note_audio(
    old: &audio::Settings,
    new: &audio::Settings,
    names: &std::collections::HashMap<String, String>,
) {
    let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
    if old.push_to_talk != new.push_to_talk {
        crate::log_info!(
            target: "atajos",
            "Atajo de hablar: {}.",
            key_label(new.push_to_talk)
        );
    }
    for change in new.changes(old, name) {
        crate::log_info!(target: "audio", "{change}.");
    }
}

fn note_devices(old: &audio::Catalog, new: &audio::Catalog) {
    let names = |list: Vec<&audio::Source>| {
        let names: Vec<_> = list.into_iter().map(|s| s.label.as_str()).collect();
        names.join(", ")
    };
    let missing = |from: &audio::Catalog, other: &audio::Catalog| {
        let gone = from.devices.iter().filter(|s| !other.devices.contains(s));
        names(gone.collect())
    };
    let (added, removed) = (missing(new, old), missing(old, new));
    if old.devices.is_empty() && !added.is_empty() {
        crate::log_info!(target: "audio", "Micrófonos: {added}.");
    } else if !added.is_empty() {
        crate::log_info!(target: "audio", "Se conectó: {added}.");
    }
    if !removed.is_empty() {
        crate::log_info!(target: "audio", "Se desconectó: {removed}.");
    }
}

fn profile_should_start(paused: bool) -> bool {
    !paused
}

/// Cuánto se conserva el replay después de cerrar el juego, para guardar lo último.
const GAME_GRACE: Duration = Duration::from_secs(120);

/// Cuánto hay que dejar quieto el equipo para que el replay descanse. Es lo que dura el
/// replay más largo: al apagarse no se pierde nada que alguien haya visto.
const AWAY_AFTER: Duration = Duration::from_secs(600);
/// Desde cuándo se escucha si suena algo, con el teclado y el mouse quietos.
const LISTEN_AFTER: Duration = Duration::from_secs(60);

/// "Pausar si no usas el PC": sin teclado, mouse, sonido ni un juego abierto.
#[derive(Default)]
struct Presence {
    heard: Option<Instant>,
}

impl Presence {
    fn away(
        &mut self,
        now: Instant,
        idle: Duration,
        playing: impl FnOnce() -> bool,
        game: impl FnOnce() -> bool,
    ) -> bool {
        // Mientras alguien usa el equipo no hace falta consultar nada más.
        if idle < LISTEN_AFTER {
            return false;
        }
        if playing() {
            self.heard = Some(now);
        }
        idle >= AWAY_AFTER
            && self
                .heard
                .is_none_or(|heard| now.saturating_duration_since(heard) >= AWAY_AFTER)
            && !game()
    }
}

/// Lo que consulta `watch_use`, según los Ajustes.
struct Watching {
    game: AtomicBool,
    away: AtomicBool,
}

/// "Grabar solo con un juego abierto".
#[derive(Default)]
struct GameWatch {
    enabled: bool,
    /// Se pidió grabar sin esperar a un juego.
    forced: bool,
    open: bool,
    seen: Option<Instant>,
}

impl GameWatch {
    fn update(&mut self, open: bool, now: Instant) {
        if open {
            // Con un juego abierto ya no hace falta forzar: al cerrarlo se vuelve a esperar.
            self.forced = false;
            self.seen = Some(now);
        }
        self.open = open;
    }

    fn waiting(&self, now: Instant) -> bool {
        self.enabled
            && !self.forced
            && !self.open
            && self
                .seen
                .is_none_or(|seen| now.saturating_duration_since(seen) >= GAME_GRACE)
    }
}

fn validate_shortcuts(
    keys: crate::hotkey::Keys,
    talk: Option<crate::hotkey::Binding>,
    registered: bool,
) -> Result<(), &'static str> {
    let crate::hotkey::Keys {
        save,
        short,
        record,
        shot,
    } = keys;
    let taken = |key: crate::hotkey::Binding| !key.valid() || key == save || Some(key) == talk;
    let extra: Vec<_> = [short, record, shot].into_iter().flatten().collect();
    let repeated = (1..extra.len()).any(|i| extra[..i].contains(&extra[i]));
    if repeated || extra.into_iter().any(taken) {
        return Err(tr!(
            "Elige un atajo válido y distinto a los demás.",
            "Choose a valid shortcut that's different from the others."
        ));
    }
    if !save.valid() {
        return Err(tr!(
            "Elige una tecla, un botón del mouse o una combinación válida para guardar.",
            "Choose a valid key, mouse button, or combination for saving."
        ));
    }
    if talk.is_some_and(|talk| !talk.valid_talk() || talk == save || !registered) {
        return Err(tr!(
            "Elige un atajo de voz válido y distinto al de guardar.",
            "Choose a valid push-to-talk shortcut that's different from the save shortcut."
        ));
    }
    Ok(())
}
/// Grabación manual en marcha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Recorded {
    pub seconds: u64,
    pub bytes: u64,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub struct State {
    pub revision: u64,
    /// Cambios que también interesan a la bandeja y la Biblioteca.
    #[serde(skip)]
    pub shared_revision: u64,
    pub monitors: Vec<Source>,
    pub windows: Vec<Source>,
    pub profile: Profile,
    pub settings: audio::Settings,
    pub devices: audio::Catalog,
    pub tracks: Vec<audio::Source>,
    /// Lo último que sonó en cada fuente y el audio de todo el replay.
    #[serde(default)]
    pub waves: std::collections::HashMap<String, Vec<u8>>,
    #[serde(default)]
    pub tape: crate::wave::Tape,
    pub mic_preview: bool,
    pub mic_preview_ready: bool,
    pub mic_preview_level: f64,
    pub notices: std::collections::HashMap<String, String>,
    pub seconds: u64,
    pub active: bool,
    pub software_encoding: bool,
    pub buffer_bytes: usize,
    pub fresh_fps: Option<u32>,
    pub paused: bool,
    /// Sin un juego abierto o sin nadie en el equipo, el replay espera apagado.
    pub waiting: bool,
    /// Espera porque nadie usa el equipo, no por un juego.
    #[serde(default)]
    pub away: bool,
    /// Se graba sin juego porque se pidió así.
    pub forced: bool,
    pub recording: Option<Recorded>,
    /// Cómo terminó la última grabación manual.
    pub recorded: String,
    /// El juego que mantiene encendido el replay.
    pub game: Option<String>,
    pub notice: String,
    /// Cuántos avisos van: el mismo texto dos veces son dos avisos.
    #[serde(default)]
    pub noticed: u64,
    /// El aviso dice por qué la captura no graba: se queda hasta que vuelva.
    #[serde(default)]
    pub failing: bool,
    pub directory: PathBuf,
    /// Dónde se guardan los pantallazos.
    pub photos: PathBuf,
    pub hotkey: crate::hotkey::Binding,
    pub startup: bool,
    pub update: Option<crate::updates::Update>,
    #[serde(default)]
    pub check: Check,
    pub progress: Option<u64>,
    /// La actualización ya se descargó sola y espera a instalarse.
    pub update_ready: bool,
    pub exit_ready: bool,
    /// Por qué no se puede capturar una ventana en este equipo; `None` si se puede.
    pub window_capture: Option<String>,
    /// Última ventana elegida, para volver a ella al pasar a "Ventana del juego".
    pub last_window: Option<WindowIdentity>,
    /// Frecuencia de la pantalla que se captura: más FPS que esto sólo repite imágenes.
    pub display_hz: Option<u32>,
    /// El micrófono está abierto por pulsar para hablar. Lo completa el proceso de
    /// fondo al enviar el estado a la ventana; no cambia la revisión.
    #[serde(default)]
    pub talk: bool,
}
impl State {
    /// Cómo se llama cada fuente de audio conocida.
    fn names(&self) -> std::collections::HashMap<String, String> {
        self.devices
            .devices
            .iter()
            .chain(&self.tracks)
            .map(|source| (source.id.clone(), source.label.clone()))
            .chain([("mic".into(), tr!("Micrófono", "Microphone").into())])
            .collect()
    }
    fn say(&mut self, message: impl Into<String>) {
        self.notice = message.into();
        self.noticed = self.noticed.wrapping_add(1);
        self.failing = false;
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
pub enum Command {
    Profile(Profile),
    StartCurrent,
    Audio(audio::Settings),
    Save,
    /// Guarda solo los últimos segundos elegidos para el segundo atajo.
    SaveShort,
    Toggle,
    /// Cambió "Grabar solo con un juego abierto".
    GameOnly(bool),
    /// Cambió "Mostrar teclado y mouse".
    Keys(crate::keys::Mode),
    /// Cambió "Pausar si no usas el PC".
    PauseAway(bool),
    /// El juego abierto ahora, si hay alguno.
    Game(Option<String>),
    /// Se dejó de usar el equipo o alguien volvió.
    Away(bool),
    /// Grabar aunque no haya un juego, o volver a esperarlo.
    Force(bool),
    /// Saca un pantallazo de lo que se captura.
    Screenshot,
    #[serde(skip)]
    ScreenshotSaved(Result<PathBuf, String>),
    /// Atajos que se pueden desactivar: clip corto, grabación manual y pantallazo.
    ExtraKeys {
        short: Option<crate::hotkey::Binding>,
        record: Option<crate::hotkey::Binding>,
        shot: Option<crate::hotkey::Binding>,
    },
    /// Inicia la grabación manual o la detiene y la guarda.
    Record,
    RecordDiscard,
    #[serde(skip)]
    Recorded(Result<Option<crate::recording::Finished>, String>),
    Sources,
    Hotkey(crate::hotkey::Binding),
    Shortcuts {
        keys: Box<crate::hotkey::Keys>,
        talk: Option<crate::hotkey::Binding>,
    },
    Editing(bool),
    MicPreview(bool),
    #[serde(skip)]
    MicPreviewSample(u64, crate::mic_preview::Event),
    Directory(Folder),
    ChooseDirectory(Folder, isize),
    Startup(bool),
    Language(crate::lang::Language),
    CheckUpdates,
    InstallUpdate,
    Exit,
    Visible(bool),
    Saved(Result<PathBuf, String>),
    Released,
    Devices(audio::Catalog),
    Tracks(Vec<audio::Source>),
    Error(String),
    Update(Result<Option<crate::updates::Update>, String>),
    Progress(u64),
    #[serde(skip)]
    Download(Result<crate::updates::Download, String>),
    Picked(Folder, Result<Option<PathBuf>, String>),
    /// Abre la carpeta de registros de diagnóstico.
    Logs,
    /// Un aviso para la ventana, sin anotarlo en el registro.
    Notice(String),
    /// Una ventana ya mostró el aviso con ese número: no hace falta repetirlo.
    NoticeSeen(u64),
    /// Encender, apagar o borrar la medición del consumo.
    Telemetry(crate::telemetry::Order),
}

fn folder_path(folder: Folder) -> PathBuf {
    if std::env::var_os("CUT_NATIVE_VALIDATION").is_none() {
        return crate::export_folder::load(folder);
    }
    std::env::temp_dir()
        .join("CutNativeValidation")
        .join(match folder {
            Folder::Clips => "clips",
            Folder::Photos => "pantallazos",
        })
}

fn release_command(pending: &mut Option<Profile>) -> Option<Command> {
    pending.take().map(|_| Command::StartCurrent)
}

fn resolve_start(command: Command, current: impl FnOnce() -> Profile) -> Command {
    match command {
        Command::StartCurrent => Command::Profile(current()),
        other => other,
    }
}
#[derive(Clone)]
pub struct Controller {
    tx: mpsc::Sender<Command>,
    state: Arc<Mutex<State>>,
}
impl Controller {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(State {
            revision: 0,
            shared_revision: 0,
            monitors: vec![],
            windows: vec![],
            profile: Profile {
                id: String::new(),
                monitor: true,
                height: 1080,
                fps: 60,
                bitrate: 20,
                seconds: 30,
                cursor: false,
                codec: Default::default(),
                storage: Default::default(),
            },
            settings: MixerCache::load(&MixerCache::path())
                .unwrap_or_default()
                .settings,
            devices: audio::Catalog::default(),
            tracks: vec![],
            waves: Default::default(),
            tape: Default::default(),
            mic_preview: false,
            mic_preview_ready: false,
            mic_preview_level: 0.,
            notices: Default::default(),
            seconds: 0,
            active: false,
            software_encoding: false,
            buffer_bytes: 0,
            fresh_fps: None,
            paused: false,
            waiting: false,
            away: false,
            forced: false,
            recording: None,
            recorded: String::new(),
            game: None,
            notice: tr!("Preparando captura…", "Preparing capture…").into(),
            noticed: 0,
            failing: false,
            directory: folder_path(Folder::Clips),
            photos: folder_path(Folder::Photos),
            hotkey: crate::hotkey::Binding::load(),
            startup: startup_value(),
            update: None,
            check: Check::Idle,
            progress: None,
            update_ready: false,
            exit_ready: false,
            window_capture: window_capture(),
            last_window: None,
            display_hz: None,
            talk: false,
        }));
        let controller = Self { tx, state };
        let worker = controller.clone();
        thread::spawn(move || worker.run(rx));
        controller
    }
    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }
    /// Cambia cada vez que cambia el estado; leerlo no copia nada.
    pub fn revision(&self, main: bool) -> u64 {
        self.read(|s| if main { s.revision } else { s.shared_revision })
    }
    pub fn snapshot(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    fn read<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        f(&self.state.lock().unwrap())
    }
    fn change(&self, f: impl FnOnce(&mut State)) {
        self.update(true, f);
    }
    fn update(&self, shared: bool, f: impl FnOnce(&mut State)) {
        let mut s = self.state.lock().unwrap();
        f(&mut s);
        s.revision = s.revision.wrapping_add(1);
        if shared {
            s.shared_revision = s.revision;
        }
    }
    pub(crate) fn notice(&self, message: impl Into<String>) {
        self.change(|s| s.say(message));
    }
    /// Un aviso para la ventana que también queda en el registro.
    fn warn(&self, message: impl Into<String>) {
        let message = message.into();
        crate::log_warn!(target: "cut", "{message}");
        self.notice(message);
    }
    fn run(self, rx: mpsc::Receiver<Command>) {
        let _com = crate::com::Mta::enter();
        let settings = Arc::new(Mutex::new(Arc::new(self.read(|s| s.settings.clone()))));
        let prefs = crate::native_ui::preferences::Preferences::load();
        crate::clip_folder::set_added(&prefs.games);
        crate::keys::set_mode(prefs.keys_mode());
        crate::telemetry::start(prefs.telemetry);
        let mut watch = GameWatch {
            enabled: prefs.game_only,
            ..GameWatch::default()
        };
        // Espera desde el principio: el primer aviso del vigilante decide si se graba.
        self.change(|s| {
            s.waiting = prefs.game_only;
            if s.waiting {
                s.notice.clear();
            }
        });
        let watching = Arc::new(Watching {
            game: AtomicBool::new(prefs.game_only),
            away: AtomicBool::new(prefs.pause_away),
        });
        self.watch_use(watching.clone());
        let mut away = false;
        let keys = Arc::new(Mutex::new(crate::hotkey::Keys {
            save: self.read(|s| s.hotkey),
            short: prefs.short_key.filter(|key| key.valid()),
            record: prefs.record_key.filter(|key| key.valid()),
            shot: prefs.shot_key.filter(|key| key.valid()),
        }));
        let editing = Arc::new(AtomicBool::new(false));
        let key_tx = self.tx.clone();
        let registered = std::env::var_os("CUT_NATIVE_VALIDATION").is_none()
            && crate::hotkey::listen(keys.clone(), editing.clone(), move |action| {
                let _ = key_tx.send(match action {
                    crate::hotkey::Action::Save => Command::Save,
                    crate::hotkey::Action::SaveShort => Command::SaveShort,
                    crate::hotkey::Action::Record => Command::Record,
                    crate::hotkey::Action::Screenshot => Command::Screenshot,
                });
            });
        crate::hotkey::configure_talk(self.read(|s| s.settings.push_to_talk));
        let mut replay: Option<Replay> = None;
        let mut recording: Option<crate::recording::Recording> = None;
        // Se pidió grabar y el replay todavía no entrega video, o se reinició a mitad.
        let mut record_when_ready = false;
        let mut mic_preview: Option<crate::mic_preview::Preview> = None;
        let mut preview_generation = 0_u64;
        let mut retiring = false;
        let mut pending: Option<Profile> = None;
        // El clip que se está guardando, si hay uno: lo que suena cuando termina.
        let mut saving: Option<Sound> = None;
        let mut save_began = Instant::now();
        let mut queued: Option<(Snapshot, PathBuf, Sound)> = None;
        // Pantallazos que todavía se están escribiendo.
        let mut shots = 0_usize;
        let mut exiting = false;
        let mut visible = true;
        let mut persist_at: Option<Instant> = None;
        // Lo último que se anotó del audio: arrastrar un volumen lo cambia muchas veces.
        let mut noted = self.read(|s| s.settings.clone());
        let mut heard = std::collections::HashSet::<String>::new();
        let mut monitor = None;
        let mut next_update = Instant::now();
        let mut manual_check = false;
        // La descarga la empezó Cut solo: se instala cuando no se está usando el equipo.
        let mut auto_download = false;
        let mut ready: Option<crate::updates::Download> = None;
        let started = Instant::now();
        let mut next_install_check = Instant::now();
        let mut checking = false;
        let mut choosing = false;
        // El perfil guardado se aplica con la primera orden de la cola: reintentar antes
        // recuperaría la fuente con el perfil por defecto y lo sobrescribiría.
        let mut next_retry = Instant::now() + Duration::from_secs(3);
        crate::logs::system_report();
        if !registered && std::env::var_os("CUT_NATIVE_VALIDATION").is_none() {
            crate::log_warn!(target: "atajos", "No se pudieron registrar los atajos globales de teclado y mouse.");
        }
        self.note_start(&prefs, *keys.lock().unwrap());
        self.refresh_sources();
        let stored = std::fs::read(MixerCache::path().with_file_name("captura.json"))
            .ok()
            .and_then(|v| serde_json::from_slice::<StoredCapture>(&v).ok())
            .filter(|p| p.profile.dimensions().is_ok());
        let mut source_label = stored
            .as_ref()
            .and_then(|capture| capture.source_label.clone());
        let mut source_process = stored
            .as_ref()
            .and_then(|capture| capture.source_process.clone());
        let mut last_window = stored.as_ref().and_then(|capture| {
            capture.last_window.clone().or_else(|| {
                // Configuraciones anteriores sólo guardaban la fuente actual.
                (!capture.profile.monitor)
                    .then(|| capture.source_label.clone())
                    .flatten()
                    .map(|label| WindowIdentity {
                        label,
                        process: capture.source_process.clone().unwrap_or_default(),
                    })
            })
        });
        self.change(|s| s.last_window.clone_from(&last_window));
        if let Some(capture) = stored {
            let mut profile = capture.profile;
            let source = self.read(|s| {
                let sources = if profile.monitor {
                    &s.monitors
                } else {
                    &s.windows
                };
                resolve_source(
                    &profile,
                    source_label.as_deref(),
                    source_process.as_deref(),
                    sources,
                )
                .cloned()
            });
            if let Some(source) = source {
                profile.id = source.id;
                self.send(Command::Profile(profile));
            } else {
                crate::log_info!(
                    "Esperando la fuente guardada: {}",
                    describe(&profile, source_label.as_deref())
                );
                self.change(|s| s.profile = profile);
                self.notice(tr!(
                    "Esperando la fuente de captura…",
                    "Waiting for the capture source…"
                ));
            }
        } else if let Some(source) = self.read(|s| s.monitors.first().cloned()) {
            let mut profile = self.read(|s| s.profile.clone());
            profile.id = source.id;
            self.send(Command::Profile(profile));
        }
        let mut previous_notices = std::collections::HashMap::<String, String>::new();
        let mut was_active = false;
        loop {
            if let Ok(command) = rx.recv_timeout(Duration::from_millis(150)) {
                let command = resolve_start(command, || self.read(|s| s.profile.clone()));
                match command {
                    Command::Profile(profile) if !exiting => {
                        if profile.dimensions().is_err() {
                            crate::log_warn!("Perfil de captura inválido: {profile:?}");
                            self.notice(tr!(
                                "Perfil de captura inválido.",
                                "Invalid capture profile."
                            ));
                            continue;
                        }
                        if !profile.monitor {
                            let supported =
                                crate::compat::Capabilities::current().and_then(|cap| {
                                    cap.check_window_capture(profile.cursor)
                                        .map_err(std::io::Error::other)
                                });
                            if let Err(error) = supported {
                                crate::log_warn!("Captura de ventana rechazada: {error}");
                                self.notice(error.to_string());
                                continue;
                            }
                        }
                        let paused = self.read(|s| s.paused || s.waiting);
                        let unchanged = self.read(|s| s.profile == profile);
                        let selected = self.read(|s| {
                            let sources = if profile.monitor {
                                &s.monitors
                            } else {
                                &s.windows
                            };
                            sources
                                .iter()
                                .find(|source| source.id == profile.id)
                                .cloned()
                        });
                        if selected.is_some() || !unchanged {
                            source_label = selected.as_ref().map(|s| s.label.clone());
                            source_process = selected
                                .as_ref()
                                .map(|s| s.process.clone())
                                .filter(|p| !p.is_empty());
                        }
                        if let Some(source) = selected.as_ref().filter(|_| !profile.monitor) {
                            last_window = Some(WindowIdentity {
                                label: source.label.clone(),
                                process: source.process.clone(),
                            });
                            self.change(|s| s.last_window.clone_from(&last_window));
                        }
                        if unchanged && !paused && replay.as_ref().is_some_and(|r| !r.stalled()) {
                            continue;
                        }
                        if recording.is_some() {
                            if !unchanged {
                                self.notice(tr!(
                                    "Detén la grabación para cambiar la captura.",
                                    "Stop the recording to change the capture."
                                ));
                                continue;
                            }
                            // La captura se cortó: lo grabado se guarda y sigue en otro archivo.
                            record_when_ready = true;
                            if let Some(replay) = &replay {
                                replay.stop_recording();
                            }
                        }
                        crate::log_info!(
                            "Perfil de captura: {}",
                            describe(&profile, source_label.as_deref())
                        );
                        self.change(|s| {
                            s.profile = profile.clone();
                            if !paused {
                                s.say(tr!("Preparando replay…", "Preparing replay…"));
                            }
                        });
                        if let Ok(bytes) = serde_json::to_vec_pretty(&StoredCapture {
                            profile: profile.clone(),
                            source_label: source_label.clone(),
                            source_process: source_process.clone(),
                            last_window: last_window.clone(),
                        }) {
                            let path = MixerCache::path().with_file_name("captura.json");
                            let _ = std::fs::create_dir_all(path.parent().unwrap());
                            if let Err(e) = std::fs::write(path, bytes) {
                                crate::log_warn!("No se pudo guardar captura.json: {e}");
                                self.notice(e.to_string());
                            }
                        }
                        if !profile_should_start(paused) {
                            pending = None;
                            continue;
                        }
                        if retiring {
                            pending = Some(profile);
                        } else if let Some(previous) = replay.take() {
                            previous.pause();
                            retiring = true;
                            pending = Some(profile);
                            let tx = self.tx.clone();
                            thread::spawn(move || {
                                drop(previous);
                                let _ = tx.send(Command::Released);
                            });
                        } else {
                            let hz = display_hz(&profile);
                            let wanted = profile.codec;
                            match Replay::start(profile, settings.clone()) {
                                Ok(value) => {
                                    crate::log_info!(
                                        "Replay iniciado: {}x{} a {} FPS, {} Mb/s, {} {}{}",
                                        value.profile.height * 16 / 9,
                                        value.profile.height,
                                        value.profile.fps,
                                        value.profile.bitrate,
                                        value.profile.codec.name(),
                                        if value.software_encoding {
                                            "por CPU"
                                        } else {
                                            "por hardware"
                                        },
                                        hz.map_or_else(String::new, |hz| format!(
                                            ", pantalla a {hz} Hz"
                                        ))
                                    );
                                    let fps = value.profile.fps;
                                    let codec = value.profile.codec;
                                    self.change(|s| {
                                        s.profile = value.profile.clone();
                                        s.software_encoding = value.software_encoding;
                                        s.display_hz = hz;
                                    });
                                    let software = value.software_encoding;
                                    value.set_meters(visible);
                                    replay = Some(value);
                                    let notice = if software {
                                        tr!("H.264 por CPU: respaldo de Windows, máximo 1080p y 30 FPS.", "H.264 on the CPU: Windows fallback, up to 1080p and 30 FPS.")
                                            .to_string()
                                    } else if codec != wanted {
                                        trf!(
                                            "Tu GPU no pudo grabar en {}: Cut está grabando en {}.",
                                            "Your GPU couldn't record in {}: Cut is recording in {}.",
                                            wanted.name(),
                                            codec.name()
                                        )
                                    } else if let Some(hz) = hz.filter(|hz| fps > hz + 1) {
                                        crate::log_warn!(
                                            "Se piden {fps} FPS, pero la pantalla funciona a {hz} Hz."
                                        );
                                        trf!(
                                            "Tu pantalla funciona a {hz} Hz: a {fps} FPS el clip repetirá imágenes. Sube la frecuencia en la configuración de pantalla de Windows.",
                                            "Your display runs at {hz} Hz: at {fps} FPS the clip will repeat images. Raise the refresh rate in Windows display settings."
                                        )
                                    } else {
                                        String::new()
                                    };
                                    self.notice(notice);
                                }
                                Err(e) => {
                                    crate::log_error!("No se pudo iniciar el replay: {e}");
                                    self.change(|s| {
                                        s.say(e.to_string());
                                        s.failing = true;
                                    });
                                }
                            }
                        }
                    }
                    Command::Released => {
                        retiring = false;
                        if !exiting && let Some(command) = release_command(&mut pending) {
                            self.send(command);
                        }
                    }
                    Command::Toggle if !exiting => {
                        let (paused, active) = self.read(|s| (s.paused, s.active || s.waiting));
                        if !paused && (active || retiring) {
                            pending = None;
                            record_when_ready = false;
                            if let Some(replay) = &replay {
                                replay.stop_recording();
                                replay.pause();
                            }
                            crate::log_info!("Se pausó la captura.");
                            self.change(|s| {
                                s.paused = true;
                                s.notice.clear();
                            });
                        } else {
                            crate::log_info!("Se reanudó la captura.");
                            self.change(|s| s.paused = false);
                            self.send(Command::StartCurrent);
                        }
                    }
                    Command::Keys(mode) => {
                        crate::log_info!(target: "ajustes", "Teclado y mouse en los clips: {}.", keys_label(mode));
                        crate::keys::set_mode(mode);
                    }
                    Command::Telemetry(order) => {
                        if let crate::telemetry::Order::Enable(on) = order {
                            crate::log_info!(target: "ajustes", "Medir el consumo: {}.", yes(on));
                        }
                        crate::telemetry::send(order);
                    }
                    Command::GameOnly(enabled) => {
                        crate::log_info!(target: "ajustes", "Grabar solo con un juego abierto: {}.", yes(enabled));
                        watch.enabled = enabled;
                        watch.forced = false;
                        watch.seen = None;
                        watch.open = enabled && crate::clip_folder::open_game().is_some();
                        watching.game.store(enabled, Ordering::Relaxed);
                        self.change(|s| {
                            s.forced = false;
                            s.game = None;
                        });
                    }
                    Command::Game(game) if watch.enabled => {
                        watch.update(game.is_some(), Instant::now());
                        let forced = watch.forced;
                        if self.read(|s| s.game != game || s.forced != forced) {
                            self.change(|s| {
                                s.game = game;
                                s.forced = forced;
                            });
                        }
                    }
                    Command::PauseAway(enabled) => {
                        crate::log_info!(target: "ajustes", "Pausar si no se usa el PC: {}.", yes(enabled));
                        watching.away.store(enabled, Ordering::Relaxed);
                    }
                    Command::Away(now) => away = now,
                    Command::Force(forced) => {
                        // Sin esperar un juego no hay nada que forzar: basta con tocar el
                        // equipo para que el replay se encienda.
                        let forced = forced && watch.enabled;
                        crate::log_info!(
                            "{}",
                            if forced {
                                "Se pidió grabar sin esperar un juego."
                            } else {
                                "Se vuelve a esperar un juego."
                            }
                        );
                        watch.forced = forced;
                        if !forced {
                            watch.seen = None;
                        }
                        self.change(|s| s.forced = forced);
                    }
                    Command::ExtraKeys {
                        short,
                        record,
                        shot,
                    } => {
                        let (save, talk) = self.read(|s| (s.hotkey, s.settings.push_to_talk));
                        let next = crate::hotkey::Keys {
                            save,
                            short,
                            record,
                            shot,
                        };
                        // El atajo de voz no cambia aquí: solo se compara con él.
                        if let Err(error) = validate_shortcuts(next, talk, true) {
                            self.warn(error);
                            continue;
                        }
                        let old = std::mem::replace(&mut *keys.lock().unwrap(), next);
                        note_keys(old, next);
                        crate::hotkey::refresh_mouse_hook();
                    }
                    Command::Record if !exiting => {
                        if recording.is_some() {
                            record_when_ready = false;
                            if let Some(replay) = &replay {
                                replay.stop_recording();
                            }
                        } else if self.read(|s| s.paused) {
                            self.notice(tr!(
                                "Reanuda la captura para grabar.",
                                "Resume capture to record."
                            ));
                        } else {
                            record_when_ready = !record_when_ready;
                        }
                    }
                    Command::RecordDiscard => {
                        record_when_ready = false;
                        if let Some(recording) = &recording {
                            recording.discard();
                        }
                        if let Some(replay) = &replay {
                            replay.stop_recording();
                        }
                    }
                    Command::Recorded(result) => {
                        recording = None;
                        let text = match result {
                            Ok(Some(done)) => {
                                let file = done
                                    .path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned();
                                let bytes = std::fs::metadata(&done.path).map_or(0, |m| m.len());
                                crate::log_info!(target: "grabación", "Grabación guardada: {file} ({} s, {})",
                                    done.seconds,
                                    crate::library::size(bytes)
                                );
                                let prefs = crate::native_ui::preferences::Preferences::load();
                                if prefs.sound {
                                    Sound::Clip.play();
                                }
                                if prefs.limit {
                                    self.enforce_limit(prefs.limit_gb, done.path);
                                }
                                trf!(
                                    "Guardado como {file} · {} · {}{}",
                                    "Saved as {file} · {} · {}{}",
                                    crate::library::clock_long(done.seconds),
                                    crate::library::size(bytes),
                                    done.note
                                        .map_or_else(String::new, |note| format!(". {note}"))
                                )
                            }
                            Ok(None) => {
                                crate::log_info!(target: "grabación", "Grabación manual descartada.");
                                tr!(
                                    "Grabación descartada. No se guardó nada.",
                                    "Recording discarded. Nothing was saved."
                                )
                                .into()
                            }
                            Err(error) => {
                                crate::log_error!(target: "grabación", "Falló la grabación: {error}");
                                self.notice(trf!(
                                    "No se pudo guardar la grabación. {error}",
                                    "Couldn't save the recording. {error}"
                                ));
                                String::new()
                            }
                        };
                        self.change(|s| {
                            s.recording = None;
                            s.recorded = text;
                        });
                    }
                    Command::Audio(value) => {
                        if value.push_to_talk.is_some_and(|b| {
                            !b.valid_talk() || b == self.read(|s| s.hotkey) || !registered
                        }) {
                            self.notice(tr!(
                                "Elige un atajo de voz válido y distinto al de guardar.",
                                "Choose a valid push-to-talk shortcut that's different from the save shortcut."
                            ));
                            continue;
                        }
                        crate::hotkey::configure_talk(value.push_to_talk);
                        *settings.lock().unwrap() = Arc::new(value.clone());
                        self.change(|s| s.settings = value);
                        persist_at = Some(Instant::now() + Duration::from_millis(350));
                    }
                    Command::Hotkey(value) => {
                        if self.read(|s| s.settings.push_to_talk) == Some(value) {
                            self.notice(tr!(
                                "Esta tecla está asignada a pulsar para hablar.",
                                "This key is assigned to push to talk."
                            ));
                            continue;
                        }
                        match value.save() {
                            Ok(()) => {
                                let old = *keys.lock().unwrap();
                                let next = crate::hotkey::Keys { save: value, ..old };
                                *keys.lock().unwrap() = next;
                                note_keys(old, next);
                                crate::hotkey::refresh_mouse_hook();
                                self.change(|s| {
                                    s.hotkey = value;
                                    s.say(trf!(
                                        "Guardar clip → {}",
                                        "Save clip → {}",
                                        value.label()
                                    ));
                                });
                            }
                            Err(e) => self.warn(trf!(
                                "No se pudo guardar el atajo: {e}",
                                "Couldn't save the shortcut: {e}"
                            )),
                        }
                    }
                    Command::Shortcuts {
                        keys: next_keys,
                        talk,
                    } => {
                        if let Err(error) = validate_shortcuts(*next_keys, talk, registered) {
                            self.notice(error);
                            continue;
                        }
                        let save = next_keys.save;
                        let previous = self.read(|s| s.settings.clone());
                        let mut next = previous.clone();
                        next.push_to_talk = talk;
                        let path = MixerCache::path();
                        if let Err(error) = (MixerCache {
                            settings: next.clone(),
                        })
                        .save(&path)
                        {
                            self.warn(trf!(
                                "No se pudieron guardar los atajos: {error}",
                                "Couldn't save the shortcuts: {error}"
                            ));
                            continue;
                        }
                        if let Err(error) = save.save() {
                            let rollback = (MixerCache { settings: previous }).save(&path);
                            self.warn(match rollback {
                                Ok(()) => trf!("No se pudieron guardar los atajos: {error}", "Couldn't save the shortcuts: {error}"),
                                Err(rollback) => trf!("No se pudieron guardar los atajos: {error}. No se pudo restaurar la configuración: {rollback}", "Couldn't save the shortcuts: {error}. Couldn't restore the settings: {rollback}"),
                            });
                            continue;
                        }
                        *settings.lock().unwrap() = Arc::new(next.clone());
                        let old = std::mem::replace(&mut *keys.lock().unwrap(), *next_keys);
                        note_keys(old, *next_keys);
                        crate::hotkey::refresh_mouse_hook();
                        crate::hotkey::configure_talk(talk);
                        persist_at = None;
                        note_audio(&noted, &next, &self.read(|s| s.names()));
                        noted = next.clone();
                        self.change(|s| {
                            s.hotkey = save;
                            s.settings = next;
                            s.say(trf!(
                                "Atajos guardados: guardar {} · hablar {}",
                                "Shortcuts saved: save {} · talk {}",
                                save.label(),
                                talk.map_or_else(
                                    || tr!("desactivado", "off").into(),
                                    |key| key.label()
                                )
                            ));
                        });
                    }
                    Command::MicPreview(enabled) => {
                        preview_generation = preview_generation.wrapping_add(1);
                        mic_preview = None;
                        self.change(|s| {
                            s.mic_preview = enabled && visible && !exiting;
                            s.mic_preview_ready = false;
                            s.mic_preview_level = 0.;
                        });
                        if enabled && visible && !exiting {
                            let tx = self.tx.clone();
                            let generation = preview_generation;
                            match crate::mic_preview::Preview::start(
                                Arc::clone(&settings),
                                move |sample| {
                                    let _ = tx.send(Command::MicPreviewSample(generation, sample));
                                },
                            ) {
                                Ok(preview) => mic_preview = Some(preview),
                                Err(error) => {
                                    self.change(|s| s.mic_preview = false);
                                    self.warn(trf!(
                                        "No se pudo probar el micrófono: {error}",
                                        "Couldn't test the microphone: {error}"
                                    ));
                                }
                            }
                        }
                    }
                    Command::MicPreviewSample(generation, sample)
                        if generation == preview_generation && mic_preview.is_some() =>
                    {
                        match sample {
                            crate::mic_preview::Event::Ready => {
                                self.change(|s| s.mic_preview_ready = true);
                            }
                            crate::mic_preview::Event::Level(level) => {
                                self.change(|s| s.mic_preview_level = level.clamp(0., 1.));
                            }
                            crate::mic_preview::Event::Error(error) => {
                                mic_preview = None;
                                preview_generation = preview_generation.wrapping_add(1);
                                self.change(|s| {
                                    s.mic_preview = false;
                                    s.mic_preview_ready = false;
                                    s.mic_preview_level = 0.;
                                });
                                crate::log_warn!(target: "audio", "Prueba de micrófono interrumpida: {error}");
                                self.notice(trf!(
                                    "No se pudo continuar la prueba de micrófono: {error}",
                                    "Couldn't continue the microphone test: {error}"
                                ));
                            }
                        }
                    }
                    Command::Editing(value) => {
                        if value {
                            self.send(Command::MicPreview(false));
                        }
                        crate::hotkey::close_talk();
                        crate::hotkey::set_editing(value);
                        editing.store(value, std::sync::atomic::Ordering::Relaxed);
                        crate::hotkey::refresh_mouse_hook();
                    }
                    command @ (Command::Save | Command::SaveShort) if !exiting => {
                        let last = matches!(command, Command::SaveShort).then(|| {
                            Duration::from_secs(
                                crate::native_ui::preferences::Preferences::load().short_seconds,
                            )
                        });
                        if queued.is_some() {
                            self.notice(tr!(
                                "Ya hay otro clip en espera.",
                                "Another clip is already waiting."
                            ));
                            continue;
                        }
                        match replay
                            .as_ref()
                            .ok_or_else(|| {
                                if self.read(|s| s.away) {
                                    tr!("El replay descansaba porque nadie usaba el PC. Ya se está encendiendo.", "The replay was resting because no one was using the PC. It's turning on now.").into()
                                } else if self.read(|s| s.waiting) {
                                    tr!("Esperando un juego: todavía no hay nada grabado.", "Waiting for a game: nothing has been recorded yet.").into()
                                } else {
                                    tr!("Activa la captura para llenar el replay.", "Turn on capture to fill the replay.").into()
                                }
                            })
                            .and_then(|replay| replay.snapshot(last))
                        {
                            Ok(snapshot) => {
                                let directory = self.read(|s| s.directory.clone());
                                crate::log_info!(target: "clips", "Se pidió {}: {}{}.",
                                    if last.is_some() {
                                        "un clip corto"
                                    } else {
                                        "un clip"
                                    },
                                    snapshot.describe(),
                                    if saving.is_some() {
                                        ", en espera del anterior"
                                    } else {
                                        ""
                                    }
                                );
                                let sound = if last.is_some() {
                                    Sound::Short
                                } else {
                                    Sound::Clip
                                };
                                if saving.is_some() {
                                    queued = Some((snapshot, directory, sound));
                                    self.notice(tr!("Segundo clip en espera.", "Second clip waiting."));
                                } else {
                                    saving = Some(sound);
                                    save_began = Instant::now();
                                    self.export(snapshot, directory);
                                }
                            }
                            Err(error) => {
                                crate::log_warn!(target: "clips", "No se pudo tomar el clip: {error}");
                                self.notice(error.to_string());
                            }
                        }
                    }
                    Command::Saved(result) => {
                        let sound = saving.take();
                        match result {
                            Ok(path) => {
                                crate::log_info!(target: "clips", "Clip guardado: {} ({}) en {} s.",
                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                    crate::library::size(std::fs::metadata(&path).map_or(0, |m| m.len())),
                                    crate::logs::tenths(save_began.elapsed().as_secs_f64())
                                );
                                let prefs = crate::native_ui::preferences::Preferences::load();
                                if prefs.sound
                                    && let Some(sound) = sound
                                {
                                    sound.play();
                                }
                                self.notice(trf!(
                                    "Clip guardado en {}",
                                    "Clip saved to {}",
                                    path.display()
                                ));
                                if prefs.limit {
                                    self.enforce_limit(prefs.limit_gb, path);
                                }
                            }
                            Err(error) => {
                                let free = crate::clip_space::free_space(
                                    &self.read(|s| s.directory.clone()),
                                );
                                crate::log_error!(target: "clips", "No se pudo guardar el clip: {error} (espacio libre: {})",
                                    free.map_or_else(|| "desconocido".into(), crate::library::size)
                                );
                                self.notice(trf!(
                                    "No se pudo guardar el clip. {error}",
                                    "Couldn't save the clip. {error}"
                                ))
                            }
                        }
                        if let Some((snapshot, path, sound)) = queued.take() {
                            saving = Some(sound);
                            save_began = Instant::now();
                            self.export(snapshot, path);
                        }
                    }
                    Command::Screenshot if !exiting => {
                        match self.read(|s| s.profile.target()) {
                            Ok(target) => {
                                shots += 1;
                                // Se pide antes que nada: la imagen es la de este momento.
                                let stream = replay.as_ref().and_then(Replay::screenshot);
                                let directory = self.folder(Folder::Photos);
                                let tx = self.tx.clone();
                                thread::spawn(move || {
                                    let take = std::panic::AssertUnwindSafe(|| {
                                        crate::screenshot::save(target, stream, &directory)
                                            .map_err(|error| error.to_string())
                                    });
                                    let result =
                                        std::panic::catch_unwind(take).unwrap_or_else(|_| {
                                            Err(tr!(
                                                "La captura se interrumpió.",
                                                "Capture was interrupted."
                                            )
                                            .into())
                                        });
                                    let _ = tx.send(Command::ScreenshotSaved(result));
                                });
                            }
                            Err(_) => {
                                self.notice(tr!(
                                    "Elige qué capturar para sacar un pantallazo.",
                                    "Choose what to capture to take a screenshot."
                                ));
                            }
                        }
                    }
                    Command::ScreenshotSaved(result) => {
                        shots = shots.saturating_sub(1);
                        match result {
                            Ok(path) => {
                                crate::log_info!(target: "pantallazo", "Pantallazo guardado: {}",
                                    path.file_name().unwrap_or_default().to_string_lossy()
                                );
                                if crate::native_ui::preferences::Preferences::load().sound {
                                    Sound::Screenshot.play();
                                }
                                self.notice(trf!(
                                    "Pantallazo guardado en {}",
                                    "Screenshot saved to {}",
                                    path.display()
                                ));
                            }
                            Err(error) => {
                                crate::log_error!(target: "pantallazo", "No se pudo guardar el pantallazo: {error}");
                                self.notice(trf!(
                                    "No se pudo guardar el pantallazo. {error}",
                                    "Couldn't save the screenshot. {error}"
                                ));
                            }
                        }
                    }
                    Command::Sources => self.refresh_sources(),
                    Command::Devices(value) => {
                        note_devices(&self.read(|s| s.devices.clone()), &value);
                        self.change(|s| s.devices = value);
                    }
                    Command::Tracks(value) => {
                        for source in &value {
                            if heard.insert(source.id.clone()) {
                                crate::log_detail!(
                                    target: "audio",
                                    "Fuente en el mezclador: {} ({}).",
                                    source.label,
                                    if self.read(|s| s.settings.gain(&source.id).include) {
                                        "incluida"
                                    } else {
                                        "excluida"
                                    }
                                );
                            }
                        }
                        self.change(|s| s.tracks = value);
                    }
                    Command::Error(error) => {
                        crate::log_warn!(target: "cut", "{error}");
                        self.notice(error);
                    }
                    Command::Notice(message) => self.notice(message),
                    Command::NoticeSeen(number) => self.change(|s| {
                        if s.noticed == number {
                            s.notice.clear();
                        }
                    }),
                    Command::Logs => {
                        if let Err(e) = crate::export_folder::open(&crate::logs::directory()) {
                            self.warn(trf!(
                                "No se pudo abrir la carpeta de registros: {e}",
                                "Couldn't open the logs folder: {e}"
                            ));
                        }
                    }
                    Command::Directory(folder) => {
                        if let Err(e) = crate::export_folder::open(&self.folder(folder)) {
                            self.warn(e.to_string());
                        }
                    }
                    Command::ChooseDirectory(folder, owner) if !choosing => {
                        choosing = true;
                        let tx = self.tx.clone();
                        let path = self.folder(folder);
                        thread::spawn(move || {
                            let result = crate::export_folder::choose(owner, &path, folder.title())
                                .map_err(|e| e.to_string());
                            let _ = tx.send(Command::Picked(folder, result));
                        });
                    }
                    Command::Picked(folder, result) => {
                        choosing = false;
                        match result {
                            Ok(Some(path)) => match crate::export_folder::remember(folder, &path) {
                                Ok(()) => {
                                    crate::log_info!(target: "clips", "{}: {}.", folder.title(), path.display());
                                    self.change(|s| match folder {
                                        Folder::Clips => s.directory = path,
                                        Folder::Photos => s.photos = path,
                                    });
                                }
                                Err(e) => self.warn(e.to_string()),
                            },
                            Err(e) => self.warn(e),
                            _ => {}
                        }
                    }
                    Command::Startup(enabled) => match set_startup(enabled) {
                        Ok(()) => {
                            crate::log_info!(target: "ajustes", "Iniciar con Windows: {}.", yes(enabled));
                            self.change(|s| s.startup = enabled);
                        }
                        Err(e) => {
                            self.warn(trf!(
                                "No se pudo cambiar el inicio con Windows: {e}",
                                "Couldn't change Start with Windows: {e}"
                            ));
                        }
                    },
                    Command::Language(language) => {
                        if crate::lang::apply(language) {
                            crate::log_info!(target: "ajustes", "Idioma: {}.", crate::lang::name());
                            self.change(|s| {
                                s.window_capture = window_capture();
                                s.notice.clear();
                                s.recorded.clear();
                            });
                        }
                    }
                    Command::Visible(value) => {
                        if visible && !value {
                            self.send(Command::MicPreview(false));
                            editing.store(false, std::sync::atomic::Ordering::Relaxed);
                            crate::hotkey::refresh_mouse_hook();
                            crate::hotkey::set_editing(false);
                            crate::hotkey::take_captured();
                            crate::hotkey::close_talk();
                        }
                        visible = value;
                        if let Some(current) = &replay {
                            current.set_meters(visible);
                        }
                    }
                    Command::CheckUpdates => {
                        next_update = Instant::now();
                        manual_check = true;
                        self.change(|s| s.check = Check::Searching);
                    }
                    Command::Update(result) => {
                        checking = false;
                        let automatic = auto_update_enabled();
                        // Con la actualización automática se revisa cada hora para que la
                        // versión nueva llegue poco después de publicarse.
                        next_update = Instant::now()
                            + Duration::from_secs(if automatic { 3600 } else { 21600 });
                        let manual = std::mem::take(&mut manual_check);
                        match result {
                            Ok(value) => {
                                let found = value.clone();
                                match &value {
                                    Some(update) if self.read(|s| s.update.is_none()) => {
                                        crate::log_info!(
                                            target: "actualización",
                                            "Hay una versión nueva: {}.",
                                            update.version
                                        );
                                    }
                                    None if manual => crate::log_info!(
                                        target: "actualización",
                                        "Cut ya tiene la última versión."
                                    ),
                                    _ => {}
                                }
                                self.change(|s| {
                                    s.update = value;
                                    s.check = Check::Current;
                                    if s.update.is_some() {
                                        s.check = Check::Idle;
                                        s.say(tr!(
                                            "Hay una actualización disponible.",
                                            "There's an update available."
                                        ));
                                    }
                                });
                                if let Some(release) = found
                                    && automatic
                                    && ready.is_none()
                                    && self.read(|s| s.progress.is_none())
                                {
                                    crate::log_info!(target: "actualización", "Descargando la versión {} automáticamente.",
                                        release.version
                                    );
                                    auto_download = true;
                                    self.download_update(release);
                                }
                            }
                            Err(e) => {
                                crate::log_warn!(target: "actualización", "No se pudo buscar actualizaciones: {e}");
                                if manual {
                                    self.change(|s| s.check = Check::Failed);
                                }
                            }
                        }
                    }
                    Command::InstallUpdate if ready.is_some() => {
                        if crate::instance::editor_is_open() {
                            self.notice(tr!(
                                "Cierra Cut Editor para instalar la actualización.",
                                "Close Cut Editor to install the update."
                            ));
                        } else if let Some(download) = ready.take() {
                            self.install_update(download);
                        }
                    }
                    Command::InstallUpdate if self.read(|s| s.progress.is_none()) => {
                        if crate::instance::editor_is_open() {
                            self.notice(tr!(
                                "Cierra Cut Editor para instalar la actualización.",
                                "Close Cut Editor to install the update."
                            ));
                        } else if let Some(release) = self.read(|s| s.update.clone()) {
                            auto_download = false;
                            self.download_update(release);
                        }
                    }
                    Command::InstallUpdate => {
                        // Ya se está descargando sola: al terminar se instala enseguida.
                        auto_download = false;
                    }
                    Command::Progress(value) => self.change(|s| s.progress = Some(value)),
                    Command::Download(result) => match result {
                        Ok(value) if auto_download => {
                            crate::log_info!(target: "actualización", "Actualización descargada; se instalará cuando no uses el equipo."
                            );
                            ready = Some(value);
                            self.change(|s| {
                                s.progress = None;
                                s.update_ready = true;
                            });
                        }
                        Ok(value) => self.install_update(value),
                        Err(e) => {
                            crate::log_error!(target: "actualización", "No se pudo descargar la actualización: {e}");
                            self.change(|s| s.progress = None);
                            if !auto_download {
                                self.notice(e);
                            }
                        }
                    },
                    Command::Exit => {
                        crate::log_info!(target: "cut", "Cerrando Cut.");
                        mic_preview = None;
                        self.change(|s| {
                            s.mic_preview = false;
                            s.mic_preview_ready = false;
                            s.mic_preview_level = 0.;
                        });
                        exiting = true;
                        pending = None;
                        record_when_ready = false;
                        if let Some(previous) = replay.take() {
                            previous.stop_recording();
                            previous.pause();
                            retiring = true;
                            let tx = self.tx.clone();
                            thread::spawn(move || {
                                drop(previous);
                                let _ = tx.send(Command::Released);
                            });
                        }
                    }
                    _ => {}
                }
            }
            if persist_at.is_some_and(|at| Instant::now() >= at) || exiting {
                persist_at = None;
                let current = self.read(|s| s.settings.clone());
                note_audio(&noted, &current, &self.read(|s| s.names()));
                noted = current;
                if let Err(e) = (MixerCache {
                    settings: self.read(|s| s.settings.clone()),
                })
                .save(&MixerCache::path())
                {
                    self.warn(trf!(
                        "No se pudo guardar la configuración: {e}",
                        "Couldn't save the settings: {e}"
                    ));
                }
            }
            if ready.is_some()
                && !exiting
                && saving.is_none()
                && shots == 0
                && recording.is_none()
                && Instant::now() >= next_install_check
            {
                next_install_check = Instant::now() + Duration::from_secs(10);
                // Al poco de abrir Cut el replay está casi vacío; después, sólo cuando
                // nadie toca el teclado ni el mouse, para no cortar una partida.
                let quiet = started.elapsed() < Duration::from_secs(180)
                    || idle_time() >= Duration::from_secs(300);
                if quiet
                    && !crate::service::library_open()
                    && auto_update_enabled()
                    && !crate::instance::editor_is_open()
                {
                    crate::log_info!(target: "actualización", "Instalando la actualización descargada.");
                    if let Some(download) = ready.take() {
                        self.install_update(download);
                    }
                }
            }
            if exiting && !retiring && saving.is_none() && shots == 0 && recording.is_none() {
                self.change(|s| s.exit_ready = true);
                break;
            }
            if std::env::var_os("CUT_NATIVE_VALIDATION").is_none()
                && !exiting
                && !checking
                && Instant::now() >= next_update
            {
                checking = true;
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let result = crate::updates::check().map_err(|e| e.to_string());
                    let _ = tx.send(Command::Update(result));
                });
            }
            if visible && monitor.is_none() && !exiting {
                let (tx, refresh) = mpsc::sync_channel(1);
                monitor = Some(tx);
                let out = self.tx.clone();
                thread::spawn(move || {
                    let result = audio::monitor_mixer(
                        refresh,
                        |v| {
                            let _ = out.send(Command::Devices(v));
                        },
                        |v| {
                            let _ = out.send(Command::Tracks(v));
                        },
                    );
                    if let Err(e) = result {
                        let _ = out.send(Command::Error(e.to_string()));
                    }
                });
            } else if !visible {
                monitor = None;
            }
            // Una grabación manual mantiene encendida la captura aunque no haya juego.
            let without_game = watch.waiting(Instant::now());
            let waiting = (without_game || away)
                && recording.is_none()
                && !record_when_ready
                && self.read(|s| s.profile.monitor);
            let resting = waiting && !without_game;
            if !exiting && resting != self.read(|s| s.away) {
                self.change(|s| s.away = resting);
            }
            if !exiting && waiting != self.read(|s| s.waiting) {
                self.change(|s| s.waiting = waiting);
                if waiting {
                    crate::log_info!(
                        "{}: el replay queda en espera.",
                        if resting {
                            "Nadie usa el equipo"
                        } else {
                            "Sin un juego abierto"
                        }
                    );
                    pending = None;
                    self.notice("");
                    if let Some(previous) = replay.take() {
                        previous.pause();
                        retiring = true;
                        let tx = self.tx.clone();
                        thread::spawn(move || {
                            drop(previous);
                            let _ = tx.send(Command::Released);
                        });
                    }
                } else if !self.read(|s| s.paused) {
                    crate::log_info!("El replay se enciende.");
                    if retiring {
                        pending = Some(self.read(|s| s.profile.clone()));
                    } else {
                        self.send(Command::StartCurrent);
                    }
                }
            }
            let paused = self.read(|s| s.paused);
            let active = !paused && replay.as_ref().is_some_and(|r| !r.stalled());
            if active != was_active {
                if active {
                    crate::log_info!("La captura está recibiendo video.");
                } else if !paused && !exiting && replay.is_some() {
                    crate::log_warn!(
                        "La captura dejó de recibir video ({}).",
                        replay
                            .as_ref()
                            .and_then(|r| r.status().1)
                            .unwrap_or_else(|| "sin fotogramas recientes".into())
                    );
                }
                was_active = active;
            }
            crate::telemetry::capturing(
                active,
                self.read(|s| {
                    (!s.profile.monitor)
                        .then(|| s.profile.id.parse().ok())
                        .flatten()
                }),
            );
            if self.read(|s| s.active) != active {
                self.change(|s| s.active = active);
            }
            if record_when_ready
                && active
                && recording.is_none()
                && let Some(current) = &replay
            {
                let tx = self.tx.clone();
                let directory = self.read(|s| s.directory.clone());
                match current.start_recording(&directory, move |result| {
                    let _ = tx.send(Command::Recorded(result));
                }) {
                    Ok(Some(value)) => {
                        crate::log_info!(target: "grabación", "Grabación manual iniciada.");
                        record_when_ready = false;
                        recording = Some(value);
                        self.change(|s| {
                            s.recording = Some(Recorded::default());
                            s.recorded.clear();
                        });
                    }
                    // Falta el primer fotograma clave: se intenta en la próxima vuelta.
                    Ok(None) => {}
                    Err(error) => {
                        crate::log_error!(target: "grabación", "No se pudo iniciar la grabación: {error}");
                        record_when_ready = false;
                        self.notice(trf!(
                            "No se pudo iniciar la grabación. {error}",
                            "Couldn't start recording. {error}"
                        ));
                    }
                }
            }
            if let Some(recording) = &recording {
                let now = Recorded {
                    seconds: recording.seconds(),
                    bytes: recording.bytes(),
                };
                if self.read(|s| s.recording.is_none_or(|old| old.seconds != now.seconds)) {
                    self.change(|s| s.recording = Some(now));
                }
            }
            if !exiting
                && !paused
                && !waiting
                && !active
                && !retiring
                && Instant::now() >= next_retry
            {
                next_retry = Instant::now() + Duration::from_secs(3);
                self.refresh_sources();
                let recovered = self.read(|s| {
                    let sources = if s.profile.monitor {
                        &s.monitors
                    } else {
                        &s.windows
                    };
                    resolve_source(
                        &s.profile,
                        source_label.as_deref(),
                        source_process.as_deref(),
                        sources,
                    )
                    .map(|source| {
                        let mut profile = s.profile.clone();
                        profile.id.clone_from(&source.id);
                        profile
                    })
                });
                if let Some(profile) = recovered {
                    self.send(Command::Profile(profile));
                }
            }
            let notices = replay
                .as_ref()
                .map(Replay::audio_notices)
                .unwrap_or_default();
            if notices != previous_notices {
                for (id, message) in &notices {
                    if previous_notices.get(id) != Some(message) {
                        crate::log_warn!(target: "audio", "Audio «{id}»: {message}");
                    }
                }
                previous_notices.clone_from(&notices);
            }
            if visible {
                let (buffer_bytes, fresh_fps) = replay.as_ref().map_or((0, None), Replay::metrics);
                let (seconds, error) = replay.as_ref().map_or((0, None), Replay::status);
                let error = error.filter(|_| !paused);
                let waves = replay
                    .as_ref()
                    .filter(|_| active)
                    .map(Replay::waves)
                    .unwrap_or_default();
                let tape = replay.as_ref().map(Replay::tape).unwrap_or_default();
                // Sólo avisa a la interfaz cuando algo cambió.
                let (changed, shared) = self.read(|s| {
                    let shared = s.seconds != seconds
                        || s.active != active
                        || s.notices != notices
                        || error.as_ref().is_some_and(|error| *error != s.notice);
                    (
                        shared
                            || s.buffer_bytes != buffer_bytes
                            || s.waves != waves
                            || s.tape.end != tape.end
                            || s.fresh_fps != fresh_fps,
                        shared,
                    )
                });
                if changed {
                    self.update(shared, |s| {
                        s.seconds = seconds;
                        s.buffer_bytes = buffer_bytes;
                        s.fresh_fps = fresh_fps;
                        s.active = active;
                        s.waves = waves;
                        s.tape = tape;
                        s.notices = notices;
                        if let Some(error) = error
                            && error != s.notice
                        {
                            s.say(error);
                            s.failing = true;
                        }
                    });
                }
            }
        }
    }
    /// Con qué empieza la sesión: lo primero que hace falta para entender un problema.
    fn note_start(
        &self,
        prefs: &crate::native_ui::preferences::Preferences,
        keys: crate::hotkey::Keys,
    ) {
        let state = self.snapshot();
        let shortcuts: Vec<_> = shortcuts(keys)
            .into_iter()
            .chain([("hablar", state.settings.push_to_talk)])
            .filter_map(|(name, key)| Some(format!("{name} {}", key?.label())))
            .collect();
        crate::log_info!(target: "atajos", "Atajos: {}.", shortcuts.join(", "));
        crate::log_info!(target: "ajustes", "Opciones: solo con un juego abierto {}, pausar si no se usa el PC {}, teclado y mouse {}, límite de espacio {}, inicio con Windows {}, medir el consumo {}.",
            yes(prefs.game_only),
            yes(prefs.pause_away),
            keys_label(prefs.keys_mode()),
            if prefs.limit {
                format!("{} GB", prefs.limit_gb)
            } else {
                "no".into()
            },
            yes(state.startup),
            yes(prefs.telemetry)
        );
        let free = crate::clip_space::free_space(&state.directory)
            .map_or_else(String::new, |free| {
                format!(", con {} libres", crate::library::size(free))
            });
        crate::log_info!(target: "clips", "Carpeta de clips: {}{free}.", state.directory.display());
    }
    /// Cada dos segundos busca un juego abierto y mira si se usa el equipo, según lo que
    /// esté activado.
    fn watch_use(&self, watching: Arc<Watching>) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _com = crate::com::Mta::enter();
            let mut presence = Presence::default();
            let mut away = false;
            loop {
                if watching.game.load(Ordering::Relaxed)
                    && tx
                        .send(Command::Game(crate::clip_folder::open_game()))
                        .is_err()
                {
                    return;
                }
                let now = watching.away.load(Ordering::Relaxed)
                    && presence.away(Instant::now(), idle_time(), audio::playing, || {
                        crate::clip_folder::open_game().is_some()
                    });
                if now != away {
                    away = now;
                    if tx.send(Command::Away(away)).is_err() {
                        return;
                    }
                }
                // Al volver alguien, el replay se enciende enseguida.
                for _ in 0..8 {
                    thread::sleep(Duration::from_millis(250));
                    if away && idle_time() < Duration::from_secs(2) {
                        break;
                    }
                }
            }
        });
    }
    fn enforce_limit(&self, limit_gb: u32, saved: PathBuf) {
        let controller = self.clone();
        thread::spawn(move || {
            let directory = controller.read(|s| s.directory.clone());
            match crate::clip_space::enforce(&directory, limit_gb, &saved) {
                Ok(0) => {}
                Ok(count) => {
                    crate::log_info!(target: "clips", "Límite de espacio: {count} clips a la papelera.");
                    controller.notice(if count == 1 {
                        tr!(
                            "Límite de espacio: 1 clip antiguo fue a la papelera.",
                            "Storage limit: 1 old clip went to the Recycle Bin."
                        )
                        .to_string()
                    } else {
                        trf!(
                            "Límite de espacio: {count} clips antiguos fueron a la papelera.",
                            "Storage limit: {count} old clips went to the Recycle Bin."
                        )
                    });
                }
                Err(error) => {
                    crate::log_warn!(target: "clips", "No se pudo aplicar el límite de espacio: {error}");
                    controller.notice(trf!(
                        "No se pudo aplicar el límite de espacio. {error}",
                        "Couldn't apply the storage limit. {error}"
                    ));
                }
            }
        });
    }
    fn folder(&self, folder: Folder) -> PathBuf {
        self.read(|s| match folder {
            Folder::Clips => s.directory.clone(),
            Folder::Photos => s.photos.clone(),
        })
    }

    fn export(&self, snapshot: Snapshot, directory: PathBuf) {
        self.notice(tr!("Guardando clip…", "Saving clip…"));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result =
                std::panic::catch_unwind(|| snapshot.save(&directory).map_err(|e| e.to_string()))
                    .unwrap_or_else(|_| {
                        Err(tr!(
                            "El exportador se interrumpió.",
                            "The exporter was interrupted."
                        )
                        .into())
                    });
            let _ = tx.send(Command::Saved(result));
        });
    }
    fn download_update(&self, release: crate::updates::Update) {
        self.change(|s| s.progress = Some(0));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = crate::updates::download(&release, |p| {
                let _ = tx.send(Command::Progress(p));
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(Command::Download(result));
        });
    }
    fn install_update(&self, download: crate::updates::Download) {
        match crate::updates::install(download) {
            Ok(()) => self.send(Command::Exit),
            Err(e) => {
                crate::log_error!(target: "actualización", "No se pudo instalar la actualización: {e}");
                self.change(|s| {
                    s.progress = None;
                    s.update_ready = false;
                });
                self.notice(e.to_string());
            }
        }
    }
    fn refresh_sources(&self) {
        let (monitors, windows) = capture_sources();
        // Sin cambios no se avisa: evita copiar y reenviar el estado a las ventanas
        // cada vez que se reintenta la fuente.
        if self.read(|s| s.monitors == monitors && s.windows == windows) {
            return;
        }
        self.change(|s| {
            s.monitors = monitors;
            s.windows = windows;
        });
    }
}
fn capture_sources() -> (Vec<Source>, Vec<Source>) {
    let primary = Monitor::primary()
        .ok()
        .map(|monitor| monitor.as_raw_hmonitor());
    let mut monitors: Vec<_> = Monitor::enumerate()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, monitor)| {
            let is_primary = Some(monitor.as_raw_hmonitor()) == primary;
            let name = monitor
                .name()
                .ok()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| trf!("Pantalla {}", "Display {}", index + 1));
            let label = format!("{} · {}", index + 1, name);
            (
                is_primary,
                Source {
                    id: index.to_string(),
                    label,
                    process: String::new(),
                },
            )
        })
        .collect();
    monitors.sort_by_key(|(is_primary, _)| !is_primary);
    let monitors: Vec<_> = monitors.into_iter().map(|(_, monitor)| monitor).collect();
    let windows: Vec<_> = Window::enumerate()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|window| {
            let title = window.title().ok()?;
            if title.trim().is_empty() || title == "Cut" {
                return None;
            }
            let process = window
                .process_name()
                .ok()
                .and_then(|name| {
                    std::path::Path::new(&name)
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            Some(Source {
                id: (window.as_raw_hwnd() as isize).to_string(),
                label: title,
                process,
            })
        })
        .collect();
    (monitors, windows)
}

/// Frecuencia de la pantalla que se va a capturar (la que contiene la ventana).
fn auto_update_enabled() -> bool {
    std::env::var_os("CUT_NATIVE_VALIDATION").is_none()
        && crate::native_ui::preferences::Preferences::load().auto_update
}

/// Tiempo desde la última vez que se usó el teclado o el mouse en Windows.
fn idle_time() -> Duration {
    use windows::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return Duration::ZERO;
    }
    let now = unsafe { GetTickCount() };
    Duration::from_millis(u64::from(now.wrapping_sub(info.dwTime)))
}

fn display_hz(profile: &Profile) -> Option<u32> {
    let monitor = if profile.monitor {
        Monitor::enumerate()
            .ok()?
            .get(profile.id.parse::<usize>().ok()?)
            .copied()?
    } else {
        let handle: isize = profile.id.parse().ok()?;
        Window::from_raw_hwnd(handle as *mut _).monitor()?
    };
    monitor.refresh_rate().ok().filter(|hz| *hz > 1)
}

fn startup_value() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .and_then(|key| key.get_value::<String, _>("Cut"))
        .is_ok()
}

/// Al iniciar Windows solo arranca la captura; la ventana se abre desde la bandeja.
fn startup_command() -> std::io::Result<String> {
    Ok(format!(
        "\"{}\" {}",
        std::env::current_exe()?.display(),
        crate::service::BACKGROUND
    ))
}

/// Las versiones anteriores abrían la ventana al iniciar Windows. Pasa ese inicio al
/// modo en segundo plano sin cambiar si está activado.
pub fn refresh_startup() {
    let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
    else {
        return;
    };
    let (Ok(current), Ok(exe), Ok(wanted)) = (
        key.get_value::<String, _>("Cut"),
        std::env::current_exe(),
        startup_command(),
    ) else {
        return;
    };
    let old = format!("\"{}\"", exe.display());
    if current.eq_ignore_ascii_case(&old) {
        let _ = key.set_value("Cut", &wanted);
    }
}

fn set_startup(enabled: bool) -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    if enabled {
        key.set_value("Cut", &startup_command()?)
    } else {
        match key.delete_value("Cut") {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// Lo que suena al guardar. Las grabaciones manuales usan el del clip.
#[derive(Clone, Copy)]
enum Sound {
    Clip,
    Short,
    Screenshot,
}

impl Sound {
    fn play(self) {
        use windows::{
            Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
            core::PCWSTR,
        };
        static CLIP: &[u8] = include_bytes!("clip-saved.wav");
        static SHORT: &[u8] = include_bytes!("clip-short.wav");
        static SCREENSHOT: &[u8] = include_bytes!("screenshot-saved.wav");
        let wave = match self {
            Self::Clip => CLIP,
            Self::Short => SHORT,
            Self::Screenshot => SCREENSHOT,
        };
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(wave.as_ptr().cast()),
                None,
                SND_ASYNC | SND_MEMORY | SND_NODEFAULT,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(monitor: bool, id: &str) -> Profile {
        Profile {
            id: id.into(),
            monitor,
            height: 1080,
            fps: 60,
            bitrate: 20,
            seconds: 30,
            cursor: false,
            codec: Default::default(),
            storage: Default::default(),
        }
    }

    #[test]
    fn edits_preserve_capture_pause() {
        assert!(!profile_should_start(true));
        assert!(profile_should_start(false));
    }

    #[test]
    fn released_capture_does_not_overwrite_a_newer_queued_profile() {
        let a = profile(true, "A");
        let mut b = profile(true, "B");
        b.fps = 120;
        let mut current = a.clone();
        let mut pending = Some(a);
        let (tx, rx) = mpsc::channel();
        tx.send(Command::Released).unwrap();
        tx.send(Command::Profile(b.clone())).unwrap();
        for _ in 0..3 {
            match resolve_start(rx.recv().unwrap(), || current.clone()) {
                Command::Released => tx.send(release_command(&mut pending).unwrap()).unwrap(),
                Command::Profile(profile) => current = profile,
                _ => unreachable!(),
            }
        }
        assert_eq!(current, b);
        assert!(pending.is_none());
    }

    #[test]
    fn window_recovery_resolves_a_new_handle_by_title() {
        let sources = vec![Source {
            id: "202".into(),
            label: "Juego".into(),
            ..Default::default()
        }];
        assert_eq!(
            resolve_source(&profile(false, "101"), Some("Juego"), None, &sources)
                .map(|s| s.id.as_str()),
            Some("202")
        );
        assert!(
            resolve_source(&profile(false, "101"), Some("Otro juego"), None, &sources).is_none()
        );
    }

    #[test]
    fn recovered_window_does_not_follow_reused_handle() {
        let sources = vec![
            Source {
                id: "101".into(),
                label: "Correo".into(),
                ..Default::default()
            },
            Source {
                id: "202".into(),
                label: "Juego".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            resolve_source(&profile(false, "101"), Some("Juego"), None, &sources)
                .map(|s| s.id.as_str()),
            Some("202")
        );
    }

    #[test]
    fn recovery_does_not_guess_between_duplicate_window_titles() {
        let sources = vec![
            Source {
                id: "202".into(),
                label: "Juego".into(),
                ..Default::default()
            },
            Source {
                id: "303".into(),
                label: "Juego".into(),
                ..Default::default()
            },
        ];
        assert!(resolve_source(&profile(false, "101"), Some("Juego"), None, &sources).is_none());
        assert_eq!(
            resolve_source(&profile(false, "202"), Some("Juego"), None, &sources)
                .map(|s| s.id.as_str()),
            Some("202")
        );
    }

    #[test]
    fn loads_legacy_capture_profiles_and_remembers_identity() {
        let old = r#"{"id":"101","monitor":false,"height":1080,"fps":60,"bitrate":20,"seconds":30,"cursor":false}"#;
        let mut stored: StoredCapture = serde_json::from_str(old).unwrap();
        assert_eq!(stored.profile.id, "101");
        assert!(stored.source_label.is_none());
        stored.source_label = Some("Juego".into());
        let restored: StoredCapture =
            serde_json::from_slice(&serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(restored.source_label.as_deref(), Some("Juego"));
        assert_eq!(restored.profile, stored.profile);
        // Older readers can still consume the flattened profile.
        let legacy: Profile =
            serde_json::from_slice(&serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(legacy, stored.profile);
    }

    #[test]
    fn legacy_sources_keep_working_and_missing_monitors_use_available_display() {
        let sources = vec![Source {
            id: "0".into(),
            label: "Pantalla".into(),
            ..Default::default()
        }];
        assert_eq!(
            resolve_source(&profile(true, "1"), None, None, &sources).map(|s| s.id.as_str()),
            Some("0")
        );
        assert_eq!(
            resolve_source(&profile(false, "0"), None, None, &sources).map(|s| s.id.as_str()),
            Some("0")
        );
        assert!(resolve_source(&profile(false, "1"), None, None, &sources).is_none());
    }

    fn window(id: &str, label: &str, process: &str) -> Source {
        Source {
            id: id.into(),
            label: label.into(),
            process: process.into(),
        }
    }

    #[test]
    fn window_whose_title_changes_is_recovered_by_its_program() {
        // FiveM pone el nombre del servidor en el título.
        let sources = vec![
            window("101", "Correo", "outlook"),
            window(
                "202",
                "FiveM® by Cfx.re - Otro servidor",
                "FiveM_GTAProcess",
            ),
        ];
        let found = resolve_source(
            &profile(false, "202"),
            Some("FiveM® by Cfx.re - MysticosRP"),
            Some("FiveM_GTAProcess"),
            &sources,
        );
        assert_eq!(found.map(|s| s.id.as_str()), Some("202"));
        let reopened = resolve_source(
            &profile(false, "999"),
            Some("FiveM® by Cfx.re - MysticosRP"),
            Some("FiveM_GTAProcess"),
            &sources,
        );
        assert_eq!(reopened.map(|s| s.id.as_str()), Some("202"));
        let twice = [
            sources.clone(),
            vec![window("303", "FiveM", "FiveM_GTAProcess")],
        ]
        .concat();
        assert!(
            resolve_source(
                &profile(false, "999"),
                Some("Juego"),
                Some("FiveM_GTAProcess"),
                &twice
            )
            .is_none()
        );
    }

    #[test]
    fn switching_to_window_mode_prefers_the_last_window() {
        let sources = vec![
            window("101", "Correo", "outlook"),
            window("202", "Servidor nuevo", "FiveM_GTAProcess"),
        ];
        let last = WindowIdentity {
            label: "Servidor viejo".into(),
            process: "FiveM_GTAProcess".into(),
        };
        assert_eq!(
            preferred_window(&sources, Some(&last)).map(|s| s.id.as_str()),
            Some("202")
        );
        assert_eq!(
            preferred_window(&sources, None).map(|s| s.id.as_str()),
            Some("101")
        );
    }

    #[test]
    fn shortcut_swap_accepts_a_letter_and_rejects_duplicate_bindings() {
        let f9 = serde_json::from_str(r#"{"key":120,"modifiers":0}"#).unwrap();
        let a = serde_json::from_str(r#"{"key":65,"modifiers":0}"#).unwrap();
        let check = |save, short, record, talk, registered| {
            let keys = crate::hotkey::Keys {
                save,
                short,
                record,
                shot: None,
            };
            validate_shortcuts(keys, Some(talk), registered).is_ok()
        };
        assert!(check(a, None, None, f9, true));
        assert!(check(f9, None, None, a, true));
        assert!(!check(f9, None, None, f9, true));
        assert!(!check(f9, None, None, a, false));
        let f8 = Some(crate::hotkey::Binding::RECORD_DEFAULT);
        let f10 = Some(crate::hotkey::Binding::SHORT_DEFAULT);
        assert!(check(f9, f10, f8, a, true));
        assert!(!check(f9, Some(f9), None, a, true));
        assert!(!check(f9, Some(a), None, a, true));
        assert!(!check(f9, f10, f10, a, true));
        assert!(!check(f9, None, Some(a), a, true));
        let with_shot = |shot| {
            let keys = crate::hotkey::Keys {
                save: f9,
                short: f10,
                record: f8,
                shot,
            };
            validate_shortcuts(keys, Some(a), true).is_ok()
        };
        assert!(with_shot(Some(crate::hotkey::Binding::SHOT_DEFAULT)));
        for taken in [Some(f9), f10, f8, Some(a)] {
            assert!(!with_shot(taken));
        }
    }

    #[test]
    fn el_replay_descansa_cuando_nadie_usa_el_equipo() {
        let start = Instant::now();
        let after = |seconds: u64| {
            (
                start + Duration::from_secs(seconds),
                Duration::from_secs(seconds),
            )
        };
        let mut presence = Presence::default();
        let mut check = |seconds, playing, game| {
            let (now, idle) = after(seconds);
            presence.away(now, idle, || playing, || game)
        };
        assert!(!check(30, false, false));
        assert!(!check(599, false, false));
        assert!(check(600, false, false));
        // Un juego con mando no mueve el mouse ni el teclado.
        assert!(!check(610, false, true));
        // Una película tampoco: cuenta desde lo último que sonó.
        assert!(!check(700, true, false));
        assert!(!check(1_299, false, false));
        assert!(check(1_300, false, false));

        // Con el equipo en uso no se consulta el sonido ni los juegos.
        let unused = || -> bool { panic!("consulta de más") };
        assert!(!Presence::default().away(start, Duration::ZERO, unused, unused));
    }

    #[test]
    fn el_replay_espera_un_juego_y_aguanta_un_rato_al_cerrarlo() {
        let start = Instant::now();
        let mut watch = GameWatch::default();
        assert!(!watch.waiting(start));
        watch.enabled = true;
        assert!(watch.waiting(start));
        watch.update(true, start);
        assert!(!watch.waiting(start));
        watch.update(false, start + Duration::from_secs(2));
        assert!(!watch.waiting(start + GAME_GRACE - Duration::from_secs(1)));
        assert!(watch.waiting(start + GAME_GRACE));
        watch.forced = true;
        assert!(!watch.waiting(start + GAME_GRACE));
        // Abrir un juego termina la grabación forzada: al cerrarlo se vuelve a esperar.
        watch.update(true, start + GAME_GRACE);
        watch.update(false, start + GAME_GRACE);
        assert!(watch.waiting(start + GAME_GRACE * 2));
    }
}
