//! Consumo de Cut: cuánto procesador, gráfica y memoria usa, y con qué juego o programa.
//!
//! El proceso de fondo mide todos los procesos de Cut cada pocos segundos y guarda por día
//! solo sumas y máximos, en `consumo.json`. La ventana lee ese archivo para Ajustes.
//! Nada sale del equipo.
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::clip_folder::DESKTOP;
use crate::library::Local;

/// Cada cuánto se mide.
pub const INTERVAL: Duration = Duration::from_secs(5);
/// Días que se conservan.
pub const KEEP_DAYS: i64 = 30;
/// Cada cuánto se guarda sin nadie mirando.
const SAVE: Duration = Duration::from_secs(120);
/// Cada cuánto queda un resumen en los registros.
const REPORT: Duration = Duration::from_secs(600);
/// Un hueco así entre dos mediciones es el equipo suspendido, no un retraso.
const ASLEEP: Duration = Duration::from_secs(60);
/// Cada cuánto se vuelve a buscar el juego si la ventana de delante es la misma.
const LOOK: Duration = Duration::from_secs(30);
/// La grabación por encima de este porcentaje del procesador, medio minuto seguido, se avisa.
const HEAVY: f64 = 15.;
const HEAVY_FOR: u32 = 6;

/// La parte de Cut que más usaba en un momento.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    /// El proceso de fondo: captura, replay y bandeja.
    #[default]
    Service,
    Window,
    Library,
    /// El Editor y los procesos que decodifican y exportan video.
    Media,
}

impl Part {
    const ALL: [Self; 4] = [Self::Service, Self::Window, Self::Library, Self::Media];

    /// Lo que se estaba haciendo, si no era solo grabar.
    pub fn doing(self) -> Option<&'static str> {
        match self {
            Self::Service => None,
            Self::Window => Some(tr!("ventana abierta", "window open")),
            Self::Library => Some(tr!("Biblioteca abierta", "Library open")),
            Self::Media => Some(tr!("Editor o video", "Editor or video")),
        }
    }
}

/// Qué se mide. El orden es el de los arreglos de este módulo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Metric {
    /// Porcentaje de todo el procesador, como en el Administrador de tareas.
    #[default]
    Processor,
    /// Porcentaje del motor más ocupado de la gráfica, sin contar los de video.
    Graphics,
    /// Megabytes propios, sin lo que comparte con otros programas.
    Memory,
}

impl Metric {
    pub const ALL: [Self; 3] = [Self::Processor, Self::Graphics, Self::Memory];

    /// "2,1 %", "312 MB".
    pub fn text(self, value: f64) -> String {
        match self {
            Self::Memory => crate::library::size((value * 1e6) as u64),
            _ => percent(value),
        }
    }
}

/// "0,4 %", "2,1 %", "18 %".
pub fn percent(value: f64) -> String {
    if value >= 9.95 {
        trf!("{value:.0} %", "{value:.0}%")
    } else {
        crate::lang::decimal(trf!("{value:.1} %", "{value:.1}%"))
    }
}

/// "45 s", "12 min", "3 h 20 min".
pub fn duration(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) => format!("{seconds} s"),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Lo medido en un intervalo. Sin contadores de la gráfica, sus valores faltan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub values: [Option<f64>; 3],
    /// El codificador de video de la gráfica: es un chip aparte y no le quita FPS al juego.
    pub encoder: Option<f64>,
    parts: [Part; 3],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Peak {
    pub value: f64,
    /// "2026-12-24 15:38".
    pub at: String,
    pub program: String,
    pub part: Part,
}

/// Suma de mediciones, cada una con el peso de lo que duró.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Sum {
    total: f64,
    seconds: f64,
}

impl Sum {
    fn add(&mut self, value: Option<f64>, seconds: f64) {
        if let Some(value) = value {
            self.total += value * seconds;
            self.seconds += seconds;
        }
    }

    fn join(&mut self, other: &Self) {
        self.total += other.total;
        self.seconds += other.seconds;
    }

    fn average(&self) -> Option<f64> {
        (self.seconds > 0.).then(|| self.total / self.seconds)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    pub seconds: f64,
    sums: [Sum; 3],
    encoder: Sum,
    peaks: [Option<Peak>; 3],
}

impl Tally {
    fn add(&mut self, reading: &Reading, seconds: f64, at: &str, program: &str) {
        self.seconds += seconds;
        self.encoder.add(reading.encoder, seconds);
        for (i, value) in reading.values.into_iter().enumerate() {
            self.sums[i].add(value, seconds);
            let Some(value) = value else { continue };
            if self.peaks[i].as_ref().is_none_or(|peak| value > peak.value) {
                self.peaks[i] = Some(Peak {
                    value,
                    at: at.to_owned(),
                    program: program.to_owned(),
                    part: reading.parts[i],
                });
            }
        }
    }

    fn join(&mut self, other: &Self) {
        self.seconds += other.seconds;
        self.encoder.join(&other.encoder);
        for i in 0..3 {
            self.sums[i].join(&other.sums[i]);
            if let Some(peak) = &other.peaks[i]
                && self.peaks[i]
                    .as_ref()
                    .is_none_or(|own| peak.value > own.value)
            {
                self.peaks[i] = Some(peak.clone());
            }
        }
    }

    pub fn average(&self, metric: Metric) -> Option<f64> {
        self.sums[metric as usize].average()
    }

    pub fn encoder(&self) -> Option<f64> {
        self.encoder.average()
    }

    pub fn peak(&self, metric: Metric) -> Option<&Peak> {
        self.peaks[metric as usize].as_ref()
    }

    /// "procesador 2,1 % (pico 4,0 %), …" para los registros.
    fn describe(&self) -> String {
        let names = ["procesador", "gráfica", "memoria"];
        let mut parts: Vec<String> = Metric::ALL
            .into_iter()
            .zip(names)
            .filter_map(|(metric, name)| {
                Some(format!(
                    "{name} {} (pico {})",
                    metric.text(self.average(metric)?),
                    metric.text(self.peak(metric)?.value)
                ))
            })
            .collect();
        if let Some(encoder) = self.encoder() {
            parts.push(format!("codificador {}", percent(encoder)));
        }
        parts.join(", ")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Day {
    /// Mientras se graba, por juego o programa.
    programs: BTreeMap<String, Tally>,
    /// Con el replay en pausa o esperando.
    idle: Tally,
}

/// La última medición.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Now {
    /// Segundos Unix.
    at: u64,
    pub reading: Reading,
}

/// Todo lo guardado.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    /// Por fecha, "2026-12-24".
    days: BTreeMap<String, Day>,
    now: Option<Now>,
}

/// Lo que se muestra de un período.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Mientras se graba, con cualquier programa.
    pub recording: Tally,
    pub idle: Tally,
    pub programs: Vec<(String, Tally)>,
    /// La medición de hace un momento, si se está midiendo.
    pub now: Option<Reading>,
}

impl Summary {
    /// Los programas con los que Cut gasta más, de mayor a menor. Menos de un minuto no
    /// dice nada: abrir un programa ya cuesta más que usarlo.
    pub fn ranking(&self, metric: Metric) -> Vec<(&str, &Tally, f64)> {
        let mut list: Vec<_> = self
            .programs
            .iter()
            .filter(|(_, tally)| tally.seconds >= 60.)
            .filter_map(|(name, tally)| Some((name.as_str(), tally, tally.average(metric)?)))
            .collect();
        list.sort_by(|a, b| b.2.total_cmp(&a.2));
        list
    }
}

fn unix() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// La fecha de hace `ago` días, "2026-12-24".
fn date(ago: i64) -> String {
    let when = if ago == 0 {
        Local::now()
    } else {
        Local::of(SystemTime::now() - Duration::from_secs(86_400 * ago as u64))
    };
    format!("{:04}-{:02}-{:02}", when.year, when.month, when.day)
}

fn path() -> PathBuf {
    crate::mixer_cache::MixerCache::path().with_file_name("consumo.json")
}

impl Book {
    /// Lo guardado; vacío si no hay nada o no se entiende.
    pub fn load() -> Self {
        Self::load_from(&path())
    }

    fn load_from(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec(self)?)?;
        std::fs::rename(&temporary, path)
    }

    fn add(&mut self, sample: &Sample, reading: &Reading, seconds: f64) {
        let day = self.days.entry(sample.at[..10].to_owned()).or_default();
        let tally = if sample.recording {
            day.programs.entry(sample.program.clone()).or_default()
        } else {
            &mut day.idle
        };
        tally.add(reading, seconds, &sample.at, &sample.program);
    }

    fn prune(&mut self, oldest: &str) {
        self.days.retain(|day, _| day.as_str() >= oldest);
    }

    /// Los últimos `days` días, contando hoy.
    pub fn summary(&self, days: i64) -> Summary {
        let mut summary = self.since(&date(days - 1));
        summary.now = self
            .now
            .as_ref()
            .filter(|now| unix().saturating_sub(now.at) <= 3 * INTERVAL.as_secs())
            .map(|now| now.reading);
        summary
    }

    fn since(&self, oldest: &str) -> Summary {
        let mut summary = Summary::default();
        let mut programs = BTreeMap::<&str, Tally>::new();
        for (_, day) in self.days.iter().filter(|(day, _)| day.as_str() >= oldest) {
            summary.idle.join(&day.idle);
            for (name, tally) in &day.programs {
                summary.recording.join(tally);
                // El escritorio cuenta una sola vez, aunque se haya medido en los dos idiomas.
                let name = if DESKTOP.is(name) {
                    DESKTOP.get()
                } else {
                    name
                };
                programs.entry(name).or_default().join(tally);
            }
        }
        summary.programs = programs
            .into_iter()
            .map(|(name, tally)| (name.to_owned(), tally))
            .collect();
        summary
    }
}

// ---------- lo que avisa el resto de Cut ----------

/// Lo que se le pide al hilo que mide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    Enable(bool),
    /// La ventana está mostrando el consumo: guardar cada medición un rato.
    Watch,
    /// Borrar lo guardado.
    Clear,
}

enum Message {
    Order(Order),
    /// Guardar lo pendiente y responder; para antes de salir.
    Flush(mpsc::SyncSender<()>),
}

static SENDER: OnceLock<mpsc::Sender<Message>> = OnceLock::new();
static RECORDING: AtomicBool = AtomicBool::new(false);
/// La ventana que se captura, o cero si es la pantalla.
static CAPTURED: AtomicIsize = AtomicIsize::new(0);
static WINDOW: AtomicU32 = AtomicU32::new(0);
static LIBRARY: AtomicU32 = AtomicU32::new(0);

/// El replay empezó a recibir video o dejó de hacerlo.
pub fn capturing(active: bool, window: Option<isize>) {
    CAPTURED.store(window.unwrap_or(0), Ordering::Relaxed);
    RECORDING.store(active, Ordering::Relaxed);
}

/// El proceso de la ventana principal o de la Biblioteca; cero al cerrarse.
pub fn window(library: bool, pid: u32) {
    let slot = if library { &LIBRARY } else { &WINDOW };
    slot.store(pid, Ordering::Relaxed);
}

pub fn send(order: Order) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(Message::Order(order));
    }
}

/// Guarda lo medido desde la última vez, esperando un segundo como máximo.
pub fn flush() {
    let (done, wait) = mpsc::sync_channel(1);
    if let Some(tx) = SENDER.get()
        && tx.send(Message::Flush(done)).is_ok()
    {
        let _ = wait.recv_timeout(Duration::from_secs(1));
    }
}

/// Empieza a medir en su propio hilo. Repetirlo no hace nada.
pub fn start(enabled: bool) {
    let (tx, rx) = mpsc::channel();
    if SENDER.set(tx).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("cut-telemetry".into())
        .spawn(move || run(rx, enabled));
    if let Err(error) = spawned {
        crate::log_warn!("No se pudo medir el consumo: {error}");
    }
}

// ---------- medición ----------

/// A qué se atribuye una medición.
struct Sample {
    /// "2026-12-24 15:38".
    at: String,
    program: String,
    recording: bool,
}

/// El juego o programa en uso. Reconocer un juego lee el registro y los archivos de su
/// tienda, así que solo se repite al cambiar la ventana de delante o cada medio minuto.
#[derive(Default)]
struct Watch {
    front: String,
    captured: isize,
    looked: Option<Instant>,
    name: String,
    game: Option<(String, Instant)>,
}

impl Watch {
    /// " con Hades". Los registros se comparten para pedir ayuda: nombran los juegos, no los
    /// demás programas que se usan.
    fn with_game(&self) -> String {
        self.game
            .as_ref()
            .map_or_else(String::new, |(name, _)| format!(" con {name}"))
    }

    fn look(&mut self) -> &str {
        let front = crate::clip_folder::front_process().unwrap_or_default();
        let captured = CAPTURED.load(Ordering::Relaxed);
        let same = self.front == front
            && self.captured == captured
            && self.looked.is_some_and(|at| at.elapsed() < LOOK);
        if same {
            return &self.name;
        }
        let (name, game) = crate::clip_folder::program((captured != 0).then_some(captured));
        let known = self.game.as_ref().map(|(name, _)| name.as_str());
        if known != game.then_some(name.as_str()) {
            if let Some((old, since)) = self.game.take() {
                crate::log_info!(
                    target: "juego",
                    "{old} ya no está a la vista, tras {}.",
                    duration(since.elapsed().as_secs_f64())
                );
            }
            if game {
                crate::log_info!(target: "juego", "Juego abierto: {name}.");
                self.game = Some((name.clone(), Instant::now()));
            }
        }
        *self = Self {
            front,
            captured,
            looked: Some(Instant::now()),
            name,
            game: self.game.take(),
        };
        &self.name
    }
}

fn save(book: &Book, failed: &mut bool) {
    match book.save_to(&path()) {
        Ok(()) => *failed = false,
        // Una vez basta: sin espacio o sin permiso fallaría cada vez.
        Err(error) if !*failed => {
            *failed = true;
            crate::log_warn!("No se pudo guardar el consumo: {error}");
        }
        Err(_) => {}
    }
}

fn run(rx: mpsc::Receiver<Message>, mut enabled: bool) {
    crate::priority::raise_thread(windows::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL);
    let mut book = Book::load();
    let mut meter = meter::Meter::default();
    let mut watch = Watch::default();
    let mut watched: Option<Instant> = None;
    let (mut dirty, mut failed) = (false, false);
    let (mut saved, mut reported) = (Instant::now(), Instant::now());
    let mut recent = Tally::default();
    let mut heavy = 0_u32;
    let mut next = Instant::now();
    loop {
        let message = if enabled {
            rx.recv_timeout(next.saturating_duration_since(Instant::now()))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        match message {
            Ok(Message::Order(Order::Enable(on))) => {
                if on != enabled {
                    enabled = on;
                    meter = meter::Meter::default();
                    recent = Tally::default();
                    (heavy, reported, next) = (0, Instant::now(), Instant::now());
                    book.now = None;
                    save(&book, &mut failed);
                    dirty = false;
                }
                continue;
            }
            Ok(Message::Order(Order::Watch)) => {
                watched = Some(Instant::now());
                if std::mem::take(&mut dirty) {
                    save(&book, &mut failed);
                    saved = Instant::now();
                }
                continue;
            }
            Ok(Message::Order(Order::Clear)) => {
                book = Book::default();
                recent = Tally::default();
                save(&book, &mut failed);
                dirty = false;
                crate::log_info!("Se borraron las mediciones guardadas.");
                continue;
            }
            Ok(Message::Flush(done)) => {
                if std::mem::take(&mut dirty) {
                    save(&book, &mut failed);
                }
                let _ = done.send(());
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        next = Instant::now() + INTERVAL;
        let Some((elapsed, reading)) = meter.read(&part) else {
            continue;
        };
        if elapsed >= ASLEEP {
            crate::log_info!(
                target: "sistema",
                "Cut estuvo detenido {}: el equipo se suspendió.",
                duration(elapsed.as_secs_f64())
            );
            continue;
        }
        let seconds = elapsed.as_secs_f64();
        let when = Local::now();
        let sample = Sample {
            at: format!("{} {:02}:{:02}", date(0), when.hour, when.minute),
            program: watch.look().to_owned(),
            recording: RECORDING.load(Ordering::Relaxed),
        };
        book.add(&sample, &reading, seconds);
        book.now = Some(Now {
            at: unix(),
            reading,
        });
        dirty = true;
        recent.add(&reading, seconds, &sample.at, &sample.program);

        let load = reading.values[Metric::Processor as usize].unwrap_or(0.);
        let service = reading.parts[Metric::Processor as usize] == Part::Service;
        heavy = if load >= HEAVY && service {
            heavy + 1
        } else {
            0
        };
        // Se avisa al cumplirse el medio minuto y no se repite mientras siga igual.
        if heavy == HEAVY_FOR {
            crate::log_warn!(
                "La grabación usa {} del procesador desde hace {}{}.",
                percent(load),
                duration(f64::from(HEAVY_FOR) * INTERVAL.as_secs_f64()),
                watch.with_game()
            );
        }
        if reported.elapsed() >= REPORT {
            crate::log_detail!(
                "Últimos {}{}{}: {}.",
                duration(recent.seconds),
                if sample.recording { "" } else { " sin grabar" },
                watch.with_game(),
                recent.describe()
            );
            reported = Instant::now();
            recent = Tally::default();
        }
        let live = watched.is_some_and(|at| at.elapsed() < 3 * INTERVAL);
        if live || saved.elapsed() >= SAVE {
            book.prune(&date(KEEP_DAYS - 1));
            save(&book, &mut failed);
            saved = Instant::now();
            dirty = false;
        }
    }
}

/// La parte de Cut a la que pertenece un proceso.
fn part(pid: u32) -> Part {
    if pid == std::process::id() {
        Part::Service
    } else if pid == WINDOW.load(Ordering::Relaxed) {
        Part::Window
    } else if pid == LIBRARY.load(Ordering::Relaxed) {
        Part::Library
    } else {
        Part::Media
    }
}

mod meter {
    use super::*;
    use windows::{
        Win32::{
            Foundation::{CloseHandle, FILETIME, HANDLE},
            System::{
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                    TH32CS_SNAPPROCESS,
                },
                Performance::{
                    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
                    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
                    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
                },
                ProcessStatus::{
                    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
                },
                Threading::{
                    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
                    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
                },
            },
        },
        core::{PCWSTR, PWSTR, w},
    };

    /// Los procesos abiertos de este mismo Cut.exe, con lo que usan.
    struct Process {
        pid: u32,
        /// Con el identificador lo distingue de otro que lo reutilice.
        created: u64,
        /// Tiempo de procesador desde que se abrió, en unidades de 100 ns.
        busy: u64,
        memory: u64,
    }

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn ticks(time: FILETIME) -> u64 {
        u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
    }

    fn image(process: HANDLE) -> Option<String> {
        let mut buffer = [0_u16; 1024];
        let mut size = buffer.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            )
        }
        .ok()?;
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }

    /// Memoria propia, como la cuenta el Administrador de tareas. Windows la informa desde
    /// la 22H2; antes se usa la reservada, que es algo mayor.
    fn memory(process: HANDLE) -> u64 {
        let mut now = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        now.cb = size;
        if unsafe { GetProcessMemoryInfo(process, (&raw mut now).cast(), size) }.is_ok()
            && now.PrivateWorkingSetSize > 0
        {
            return now.PrivateWorkingSetSize as u64;
        }
        let mut old = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        old.cb = size;
        match unsafe { GetProcessMemoryInfo(process, (&raw mut old).cast(), size) } {
            Ok(()) => old.PrivateUsage as u64,
            Err(_) => 0,
        }
    }

    fn inspect(pid: u32, own: &str) -> Option<Process> {
        let process =
            Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
        // Otro Cut.exe (uno instalado junto a uno de prueba) no es este.
        if !image(process.0)?.eq_ignore_ascii_case(own) {
            return None;
        }
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe { GetProcessTimes(process.0, created, exited, kernel, user) }.ok()?;
        Some(Process {
            pid,
            created: ticks(times[0]),
            busy: ticks(times[2]) + ticks(times[3]),
            memory: memory(process.0),
        })
    }

    fn processes() -> Vec<Process> {
        let own = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
        let Some(own) = image(own) else {
            return Vec::new();
        };
        let file = own.rsplit('\\').next().unwrap_or_default().to_lowercase();
        let Ok(list) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return Vec::new();
        };
        let list = Handle(list);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Vec::new();
        let mut more = unsafe { Process32FirstW(list.0, &mut entry) }.is_ok();
        while more {
            let name = &entry.szExeFile;
            let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            if String::from_utf16_lossy(&name[..end]).to_lowercase() == file {
                found.extend(inspect(entry.th32ProcessID, &own));
            }
            more = unsafe { Process32NextW(list.0, &mut entry) }.is_ok();
        }
        found
    }

    /// Los contadores de uso de la gráfica por proceso y motor.
    struct Graphics {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
        buffer: Vec<u64>,
    }

    impl Drop for Graphics {
        fn drop(&mut self) {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }

    impl Graphics {
        fn open() -> Option<Self> {
            let mut query = PDH_HQUERY::default();
            if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
                return None;
            }
            let mut graphics = Self {
                query,
                counter: PDH_HCOUNTER::default(),
                buffer: Vec::new(),
            };
            let path = w!("\\GPU Engine(*)\\Utilization Percentage");
            let added =
                unsafe { PdhAddEnglishCounterW(query, path, 0, &mut graphics.counter) } == 0;
            added.then_some(graphics)
        }

        /// Uso de cada motor por cada proceso desde la lectura anterior.
        fn read(&mut self, mut each: impl FnMut(&str, f64)) -> bool {
            let (mut size, mut count) = (0_u32, 0_u32);
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return false;
                }
                let asked = PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    None,
                );
                if asked != PDH_MORE_DATA {
                    // La primera lectura no tiene con qué compararse.
                    return false;
                }
                // En `u64`, porque la lista lleva punteros y números de 8 bytes.
                self.buffer.resize((size as usize).div_ceil(8), 0);
                let items = self
                    .buffer
                    .as_mut_ptr()
                    .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    Some(items),
                ) != 0
                {
                    return false;
                }
                // SAFETY: Windows escribió `count` elementos al comienzo de `buffer`, y sus
                // nombres apuntan dentro de él.
                for item in std::slice::from_raw_parts(items, count as usize) {
                    if item.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA
                        && let Ok(name) = item.szName.to_string()
                    {
                        each(&name, item.FmtValue.Anonymous.doubleValue);
                    }
                }
            }
            true
        }
    }

    /// "pid_1234_luid_0x0_0xC5D7_phys_0_eng_3_engtype_3D" → (1234, "luid_…_3D").
    pub(super) fn engine(name: &str) -> Option<(u32, &str)> {
        let (pid, engine) = name.strip_prefix("pid_")?.split_once('_')?;
        Some((pid.parse().ok()?, engine))
    }

    /// Uso de cada parte de Cut en el motor más ocupado.
    pub(super) fn busiest(engines: &HashMap<String, [f64; 4]>, video: bool) -> [f64; 4] {
        engines
            .iter()
            .filter(|(name, _)| {
                let kind = name.rsplit("engtype_").next().unwrap_or_default();
                if video {
                    kind.starts_with("VideoEncode")
                } else {
                    !kind.starts_with("Video")
                }
            })
            .map(|(_, parts)| *parts)
            .max_by(|a, b| a.iter().sum::<f64>().total_cmp(&b.iter().sum()))
            .unwrap_or_default()
    }

    /// El total y la parte que más aporta.
    pub(super) fn total(parts: [f64; 4]) -> (f64, Part) {
        let most = (0..4).fold(0, |most, i| if parts[i] > parts[most] { i } else { most });
        (parts.iter().sum(), Part::ALL[most])
    }

    #[derive(Default)]
    pub(super) struct Meter {
        before: Option<Instant>,
        busy: HashMap<(u32, u64), u64>,
        /// `None` antes de abrirlos; `Some(None)` si este Windows no los tiene.
        graphics: Option<Option<Graphics>>,
    }

    impl Meter {
        /// Lo usado desde la lectura anterior y cuánto pasó; `None` en la primera.
        pub(super) fn read(&mut self, part: &dyn Fn(u32) -> Part) -> Option<(Duration, Reading)> {
            let list = processes();
            let now = Instant::now();
            let before = self.before.replace(now);
            let elapsed = before.map(|before| now - before);
            let cores = std::thread::available_parallelism().map_or(1, usize::from) as f64;
            let window = elapsed.map_or(1., |e| e.as_secs_f64().max(0.001) * 1e7 * cores);

            let (mut processor, mut memory) = ([0.; 4], [0.; 4]);
            let old = std::mem::take(&mut self.busy);
            for process in &list {
                let at = part(process.pid) as usize;
                let key = (process.pid, process.created);
                // Uno que se abrió entre las dos lecturas cuenta entero.
                let spent = process
                    .busy
                    .saturating_sub(old.get(&key).copied().unwrap_or(0));
                processor[at] += spent as f64 / window * 100.;
                memory[at] += process.memory as f64 / 1e6;
                self.busy.insert(key, process.busy);
            }

            let graphics = self.graphics.get_or_insert_with(Graphics::open);
            let mut engines = HashMap::<String, [f64; 4]>::new();
            let measured = graphics.as_mut().is_some_and(|graphics| {
                graphics.read(|name, value| {
                    if let Some((pid, engine)) = engine(name)
                        && list.iter().any(|process| process.pid == pid)
                    {
                        engines.entry(engine.to_owned()).or_default()[part(pid) as usize] += value;
                    }
                })
            });
            let (processor, processor_part) = total(processor);
            let (memory, memory_part) = total(memory);
            let (used, graphics_part) = total(busiest(&engines, false));
            let encoder = total(busiest(&engines, true)).0;
            Some((
                elapsed?,
                Reading {
                    values: [
                        Some(processor.min(100.)),
                        measured.then_some(used.min(100.)),
                        Some(memory),
                    ],
                    encoder: measured.then_some(encoder.min(100.)),
                    parts: [processor_part, graphics_part, memory_part],
                },
            ))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reconoce_el_proceso_y_el_motor() {
            let name = "pid_1234_luid_0x00000000_0x0000C5D7_phys_0_eng_3_engtype_VideoEncode";
            let (pid, engine) = engine(name).unwrap();
            assert_eq!(pid, 1234);
            assert_eq!(
                engine,
                "luid_0x00000000_0x0000C5D7_phys_0_eng_3_engtype_VideoEncode"
            );
            assert!(super::engine("_Total").is_none());
        }

        #[test]
        fn la_grafica_es_el_motor_mas_ocupado_y_el_codificador_va_aparte() {
            let engines = HashMap::from([
                ("eng_0_engtype_3D".to_string(), [2., 3., 0., 0.]),
                ("eng_1_engtype_Copy".to_string(), [4., 0., 0., 0.]),
                ("eng_2_engtype_VideoEncode".to_string(), [20., 0., 0., 0.]),
                ("eng_3_engtype_VideoDecode".to_string(), [0., 0., 0., 50.]),
            ]);
            assert_eq!(total(busiest(&engines, false)), (5., Part::Window));
            assert_eq!(total(busiest(&engines, true)), (20., Part::Service));
            assert_eq!(total(busiest(&HashMap::new(), false)), (0., Part::Service));
        }

        /// Mide este mismo proceso y cuánto cuesta medir.
        #[test]
        #[ignore = "mide el equipo"]
        fn mide_este_proceso() {
            let mut meter = Meter::default();
            assert!(meter.read(&|_| Part::Service).is_none());
            for _ in 0..3 {
                let until = Instant::now() + Duration::from_millis(1000);
                while Instant::now() < until {
                    std::hint::spin_loop();
                }
                let before = Instant::now();
                let (elapsed, reading) = meter.read(&|_| Part::Service).unwrap();
                println!(
                    "{elapsed:?} {reading:?}, medir tardó {:?}",
                    before.elapsed()
                );
                assert!(reading.values[0].unwrap() > 0.5);
                assert!(reading.values[2].unwrap() > 1.);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: &str, program: &str, recording: bool) -> Sample {
        Sample {
            at: at.into(),
            program: program.into(),
            recording,
        }
    }

    fn reading(processor: f64, graphics: Option<f64>, memory: f64) -> Reading {
        Reading {
            values: [Some(processor), graphics, Some(memory)],
            encoder: graphics.map(|_| 10.),
            parts: [Part::Service, Part::Service, Part::Media],
        }
    }

    fn book() -> Book {
        let mut book = Book::default();
        let mut add = |at: &str, program: &str, on: bool, value: Reading, seconds: f64| {
            book.add(&sample(at, program, on), &value, seconds);
        };
        add(
            "2026-12-23 20:00",
            "FiveM",
            true,
            reading(4., Some(6.), 300.),
            60.,
        );
        add(
            "2026-12-24 15:00",
            "FiveM",
            true,
            reading(2., None, 200.),
            180.,
        );
        add(
            "2026-12-24 16:00",
            "Hades",
            true,
            reading(1., Some(9.), 250.),
            60.,
        );
        add(
            "2026-12-24 16:10",
            "Discord",
            true,
            reading(50., Some(50.), 900.),
            10.,
        );
        add(
            "2026-12-24 17:00",
            "Escritorio",
            false,
            reading(0.1, Some(0.), 40.),
            600.,
        );
        book
    }

    #[test]
    fn el_promedio_pesa_lo_que_duro_cada_medicion() {
        let week = book().since("2026-12-18");
        let (_, fivem) = week.programs.iter().find(|p| p.0 == "FiveM").unwrap();
        assert_eq!(fivem.average(Metric::Processor), Some(2.5));
        // Un rato sin contadores de la gráfica no baja su promedio.
        assert_eq!(fivem.average(Metric::Graphics), Some(6.));
        assert_eq!(fivem.average(Metric::Memory), Some(225.));
        assert_eq!(fivem.seconds, 240.);
        // Lo que se usa sin grabar no se mezcla.
        assert_eq!(week.recording.seconds, 310.);
        assert_eq!(week.idle.average(Metric::Memory), Some(40.));
    }

    #[test]
    fn el_pico_dice_cuando_y_con_que() {
        let peak = |summary: &Summary, metric| summary.recording.peak(metric).unwrap().clone();
        let week = book().since("2026-12-18");
        let memory = peak(&week, Metric::Memory);
        assert_eq!(
            (memory.value, memory.at.as_str()),
            (900., "2026-12-24 16:10")
        );
        assert_eq!(
            (memory.program.as_str(), memory.part),
            ("Discord", Part::Media)
        );
        let day = book().since("2026-12-24");
        assert_eq!(day.recording.seconds, 250.);
        assert_eq!(day.programs.len(), 3);
    }

    #[test]
    fn el_orden_depende_de_lo_que_se_mira() {
        let week = book().since("2026-12-18");
        let names = |metric| {
            let list = week.ranking(metric);
            list.into_iter().map(|(name, ..)| name).collect::<Vec<_>>()
        };
        // Diez segundos con Discord no alcanzan para comparar.
        assert_eq!(names(Metric::Processor), ["FiveM", "Hades"]);
        assert_eq!(names(Metric::Graphics), ["Hades", "FiveM"]);
        assert_eq!(names(Metric::Memory), ["Hades", "FiveM"]);
    }

    #[test]
    fn se_guarda_y_olvida_los_dias_viejos() {
        let path = std::env::temp_dir().join(format!("cut-consumo-{}.json", std::process::id()));
        let mut book = book();
        book.save_to(&path).unwrap();
        assert_eq!(Book::load_from(&path), book);
        book.prune("2026-12-24");
        assert_eq!(book.days.len(), 1);
        std::fs::write(&path, b"{").unwrap();
        assert_eq!(Book::load_from(&path), Book::default());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(Book::load_from(&path), Book::default());
    }

    #[test]
    fn numeros_como_se_leen() {
        assert_eq!(percent(0.04), "0,0 %");
        assert_eq!(percent(2.14), "2,1 %");
        assert_eq!(percent(9.97), "10 %");
        assert_eq!(Metric::Memory.text(312.4), "312 MB");
        assert_eq!(Metric::Memory.text(1240.), "1,2 GB");
        assert_eq!(duration(45.), "45 s");
        assert_eq!(duration(725.), "12 min");
        assert_eq!(duration(12_000.), "3 h 20 min");
        assert_eq!(duration(7200.), "2 h");
    }
}
