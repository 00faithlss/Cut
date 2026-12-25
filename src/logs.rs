//! Registro local de diagnóstico: `%LOCALAPPDATA%\CutClipper\logs\<nombre>-AAAA-MM-DD.log`.
//!
//! Cada proceso de Cut escribe el suyo, con una línea por suceso:
//! `2026-12-24 15:38:18.704 INFO  [captura] La captura está recibiendo video.`
//! `log_reader` los junta para mostrarlos en Ajustes.
//!
//! Escribir nunca bloquea al que llama: las líneas viajan por un canal a un hilo
//! que las agrupa y abre un archivo nuevo cada día. Se conservan los últimos
//! días con registros; dentro de un día, el archivo rota al llegar a `MAX_BYTES`.
//! Nada sale del equipo; el usuario lo ve y abre la carpeta desde Ajustes.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const KEEP: usize = 2;
/// Días con registros que se conservan por cada nombre.
pub const KEEP_DAYS: usize = 14;
/// Un mensaje idéntico dentro de esta ventana sólo incrementa un contador.
const REPEAT_WINDOW: Duration = Duration::from_secs(60);
/// Sangría de las líneas que continúan un mensaje largo.
pub const INDENT: &str = "    ";
/// Lo último que escribe el proceso de fondo al salir bien.
const CLOSED: &str = "Cut se cerró.";
const ALREADY_OPEN: &str = "Cut ya estaba abierto.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// Mediciones periódicas: útiles para investigar, de más para leer de corrido.
    Detail,
    Info,
    Warn,
    Error,
}

impl Level {
    pub const ALL: [Self; 4] = [Self::Detail, Self::Info, Self::Warn, Self::Error];

    /// Siempre cinco letras, para que las columnas queden alineadas.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Detail => "DATO ",
            Self::Info => "INFO ",
            Self::Warn => "AVISO",
            Self::Error => "ERROR",
        }
    }
}

enum Message {
    Line {
        level: Level,
        area: &'static str,
        stamp: String,
        text: String,
    },
    /// Responde cuando todo lo anterior ya está en el disco.
    Flush(mpsc::SyncSender<()>),
}

struct Logger {
    tx: mpsc::Sender<Message>,
    dir: PathBuf,
    name: String,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Carpeta de los registros, junto a la configuración de Cut.
pub fn directory() -> PathBuf {
    crate::mixer_cache::MixerCache::path().with_file_name("logs")
}

/// Abre el registro del día e instala el registro de pánicos. Repetirlo no hace nada.
pub fn init(name: &str) {
    if LOGGER.get().is_some() {
        return;
    }
    let dir = directory();
    let _ = fs::create_dir_all(&dir);
    remove_legacy(&dir, name);
    let (tx, rx) = mpsc::channel::<Message>();
    let (writer_dir, writer_name) = (dir.clone(), name.to_owned());
    let spawned = thread::Builder::new()
        .name("cut-log".into())
        .spawn(move || writer(&writer_dir, &writer_name, rx));
    if spawned.is_err() {
        return;
    }
    let logger = Logger {
        tx,
        dir,
        name: name.to_owned(),
    };
    if LOGGER.set(logger).is_err() {
        return;
    }
    install_panic_hook();
    let started = format!(
        "Cut {} iniciado ({name}, pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    // El proceso de video se abre y se cierra a cada rato: no es una sesión.
    if name == "video" {
        crate::log_detail!("{started}");
    } else {
        crate::log_info!("{started}");
    }
}

/// La parte de Cut de la que habla una línea, según el módulo que la escribió. Un nombre
/// que no es una ruta de módulo se usa tal cual.
fn area(target: &'static str) -> &'static str {
    let mut parts = target.split("::");
    let root = parts.next().unwrap_or_default();
    let Some(module) = parts.next() else {
        return if target == module_path!().split("::").next().unwrap_or_default() {
            "cut"
        } else {
            root
        };
    };
    match (module, parts.next()) {
        ("audio" | "mic_preview" | "microphone" | "mix" | "process_loopback", _) => "audio",
        (
            "capture_gpu" | "codec" | "controller" | "cursor" | "gpu" | "keys" | "nvenc"
            | "priority" | "replay" | "replay_store" | "scale",
            _,
        ) => "captura",
        ("recording", _) | ("native_ui", Some("recorder")) => "grabación",
        ("photo" | "screenshot", _) => "pantallazo",
        ("hotkey", _) => "atajos",
        ("updates", _) => "actualización",
        ("discord", _) => "discord",
        ("editor", _) | ("native_ui", Some("editor")) => "editor",
        ("clip_space" | "library", _) | ("native_ui", Some("gallery" | "photo" | "viewer")) => {
            "biblioteca"
        }
        ("telemetry", _) => "consumo",
        ("native_ui", _) => "ventana",
        _ => "cut",
    }
}

/// La carpeta del usuario lleva su nombre: los registros se comparten, así que no va.
fn private(text: String) -> String {
    static HOME: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME.get_or_init(|| {
        std::env::var("USERPROFILE")
            .ok()
            .filter(|home| home.len() > 3)
    });
    match home {
        Some(home) if text.contains(home.as_str()) => text.replace(home.as_str(), "%USERPROFILE%"),
        _ => text,
    }
}

pub fn write(level: Level, target: &'static str, message: fmt::Arguments<'_>) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let _ = logger.tx.send(Message::Line {
        level,
        area: area(target),
        stamp: timestamp(),
        text: private(message.to_string()),
    });
}

/// Espera (como máximo un segundo) a que lo registrado llegue al disco; para antes de salir.
pub fn flush() {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let (done, wait) = mpsc::sync_channel(1);
    if logger.tx.send(Message::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(1));
    }
}

/// `log_info!("…")` toma la parte de Cut del módulo; `log_info!(target: "clips", "…")` la fija.
#[macro_export]
macro_rules! log_at {
    ($level:ident, target: $area:literal, $($arg:tt)*) => {
        $crate::logs::write($crate::logs::Level::$level, $area, format_args!($($arg)*))
    };
    ($level:ident, $($arg:tt)*) => {
        $crate::logs::write($crate::logs::Level::$level, module_path!(), format_args!($($arg)*))
    };
}
#[macro_export]
macro_rules! log_detail {
    ($($arg:tt)*) => { $crate::log_at!(Detail, $($arg)*) };
}
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::log_at!(Info, $($arg)*) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::log_at!(Warn, $($arg)*) };
}
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::log_at!(Error, $($arg)*) };
}

/// Una línea del archivo. Las que siguen dentro del mismo mensaje van con sangría, para
/// que cada suceso empiece siempre con su fecha.
fn line(stamp: &str, level: Level, area: &str, text: &str) -> String {
    let mut parts = text.lines().map(str::trim_end).filter(|l| !l.is_empty());
    let mut out = format!(
        "{stamp} {} [{area}] {}",
        level.tag(),
        parts.next().unwrap_or_default()
    );
    for part in parts {
        out.push_str("\r\n");
        out.push_str(INDENT);
        out.push_str(part);
    }
    out
}

/// `<nombre>-AAAA-MM-DD.log`; la fecha sale del inicio de la marca de tiempo.
fn day_file(dir: &Path, name: &str, stamp: &str) -> PathBuf {
    dir.join(format!("{name}-{}.log", &stamp[..10]))
}

/// Archivo abierto del día; cambia solo al cruzar la medianoche.
struct DayLog<'a> {
    dir: &'a Path,
    name: &'a str,
    path: PathBuf,
    out: Option<BufWriter<File>>,
    written: u64,
}

impl DayLog<'_> {
    fn put(&mut self, stamp: &str, line: &str) {
        let path = day_file(self.dir, self.name, stamp);
        if path != self.path {
            if let Some(file) = &mut self.out {
                let _ = file.flush();
            }
            self.out = None;
            rotate(&path);
            prune(self.dir, self.name, KEEP_DAYS);
            self.out = open(&path);
            self.written = fs::metadata(&path).map_or(0, |m| m.len());
            self.path = path;
        } else if self.written >= MAX_BYTES {
            self.out = None;
            rotate(&self.path);
            self.out = open(&self.path);
            self.written = 0;
        }
        if let Some(file) = &mut self.out {
            self.written += line.len() as u64 + 2;
            let _ = file.write_all(line.as_bytes());
            let _ = file.write_all(b"\r\n");
        }
    }
}

/// El último mensaje escrito y cuántas veces más llegó igual.
struct Last {
    level: Level,
    area: &'static str,
    text: String,
    since: Instant,
    repeats: u64,
    /// Hora de la última repetición.
    until: String,
}

impl Last {
    fn report(&mut self, log: &mut DayLog<'_>) {
        if self.repeats > 0 {
            let text = format!(
                "(el mensaje anterior se repitió {} {} más)",
                self.repeats,
                if self.repeats == 1 { "vez" } else { "veces" }
            );
            log.put(
                &self.until,
                &line(&self.until, self.level, self.area, &text),
            );
            self.repeats = 0;
        }
    }
}

fn writer(dir: &Path, name: &str, rx: mpsc::Receiver<Message>) {
    let mut log = DayLog {
        dir,
        name,
        path: PathBuf::new(),
        out: None,
        written: 0,
    };
    let mut last: Option<Last> = None;
    loop {
        // Con repeticiones sin anotar no se espera al próximo mensaje: puede no llegar.
        let first = if last.as_ref().is_some_and(|last| last.repeats > 0) {
            rx.recv_timeout(REPEAT_WINDOW)
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        let ended = matches!(first, Err(mpsc::RecvTimeoutError::Disconnected));
        if first.is_err()
            && let Some(last) = &mut last
        {
            last.report(&mut log);
        }
        let mut next = first.ok();
        let mut waiting = Vec::new();
        while let Some(message) = next.take() {
            match message {
                Message::Flush(done) => {
                    if let Some(last) = &mut last {
                        last.report(&mut log);
                    }
                    waiting.push(done);
                }
                Message::Line {
                    level,
                    area,
                    stamp,
                    text,
                } => match &mut last {
                    Some(last)
                        if last.level == level
                            && last.area == area
                            && last.text == text
                            && last.since.elapsed() < REPEAT_WINDOW =>
                    {
                        last.repeats += 1;
                        last.until = stamp;
                    }
                    _ => {
                        if let Some(last) = &mut last {
                            last.report(&mut log);
                        }
                        log.put(&stamp, &line(&stamp, level, area, &text));
                        last = Some(Last {
                            level,
                            area,
                            text,
                            since: Instant::now(),
                            repeats: 0,
                            until: stamp,
                        });
                    }
                },
            }
            next = rx.try_recv().ok();
        }
        if let Some(file) = &mut log.out {
            let _ = file.flush();
        }
        for done in waiting {
            let _ = done.send(());
        }
        if ended {
            return;
        }
    }
}

fn open(path: &Path) -> Option<BufWriter<File>> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
        .map(BufWriter::new)
}

/// `cut-<día>.log` → `cut-<día>.1.log` → `cut-<día>.2.log` cuando el actual llega a `MAX_BYTES`.
fn rotate(path: &Path) {
    let size = fs::metadata(path).map_or(0, |m| m.len());
    if size < MAX_BYTES {
        return;
    }
    let numbered = |n: usize| path.with_extension(format!("{n}.log"));
    let _ = fs::remove_file(numbered(KEEP));
    for n in (1..KEEP).rev() {
        let _ = fs::rename(numbered(n), numbered(n + 1));
    }
    let _ = fs::rename(path, numbered(1));
}

/// Fecha `AAAA-MM-DD` de un archivo `<nombre>-AAAA-MM-DD[.n].log`.
pub fn file_day<'a>(file: &'a str, name: &str) -> Option<&'a str> {
    let rest = file.strip_prefix(name)?.strip_prefix('-')?;
    let day = rest.get(..10)?;
    let valid = day.bytes().enumerate().all(|(i, b)| {
        if i == 4 || i == 7 {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }
    });
    (valid && rest[10..].ends_with(".log")).then_some(day)
}

/// Conserva solo los `keep` días más recientes con registros de `name`.
fn prune(dir: &Path, name: &str, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let day = file_day(&file, name)?.to_owned();
            Some((day, entry.path()))
        })
        .collect();
    let mut days: Vec<&str> = files.iter().map(|(day, _)| day.as_str()).collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();
    let Some(&oldest_kept) = days.get(keep.saturating_sub(1)) else {
        return;
    };
    for (day, path) in &files {
        if day.as_str() < oldest_kept {
            let _ = fs::remove_file(path);
        }
    }
}

/// Hasta 0.5.2 todo iba a `<nombre>.log`, `.1.log` y `.2.log`, sin separar por día.
fn remove_legacy(dir: &Path, name: &str) {
    let _ = fs::remove_file(dir.join(format!("{name}.log")));
    for n in 1..=KEEP {
        let _ = fs::remove_file(dir.join(format!("{name}.{n}.log")));
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Escribe directo: el proceso puede terminar antes de que el hilo vacíe el canal.
        if let Some(logger) = LOGGER.get() {
            let thread = thread::current();
            let stamp = timestamp();
            let mut text = line(
                &stamp,
                Level::Error,
                "cut",
                &private(format!(
                    "Fallo interno en el hilo «{}»: {info}",
                    thread.name().unwrap_or("sin nombre"),
                )),
            );
            text.push_str("\r\n");
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(day_file(
                &logger.dir,
                &logger.name,
                &stamp,
            )) {
                let _ = file.write_all(text.as_bytes());
            }
        }
        previous(info);
    }));
}

/// Cierre normal del proceso de fondo: la próxima sesión lo busca con `unfinished`.
pub fn closed() {
    crate::log_info!("{CLOSED}");
}

/// Otro Cut ya estaba abierto: este solo le pidió mostrar su ventana.
pub fn already_open() {
    crate::log_info!("{ALREADY_OPEN}");
}

/// Avisa si la sesión anterior terminó de golpe: un corte de luz, un cierre forzado o un
/// fallo que no dejó otra huella.
pub fn check_previous() {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let mut files: Vec<PathBuf> = fs::read_dir(&logger.dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|file| file.to_str())
                .is_some_and(|file| file_day(file, &logger.name).is_some_and(|_| !rotated(file)))
        })
        .collect();
    files.sort();
    let text: String = files
        .iter()
        .skip(files.len().saturating_sub(2))
        .filter_map(|path| fs::read(path).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect();
    if let Some(stamp) = unfinished(&text, std::process::id()) {
        crate::log_info!(
            "La sesión anterior terminó sin cerrarse: su última línea es de las {}. Se apagó el equipo o Cut se interrumpió.",
            stamp.get(..19).unwrap_or(&stamp)
        );
    }
}

/// `cut-2026-12-02.1.log`: lo que se apartó al llenarse el archivo del día.
fn rotated(file: &str) -> bool {
    file.trim_end_matches(".log").contains('.')
}

/// Hora de la última línea de la sesión anterior a la del proceso `own`, si no se cerró.
fn unfinished(text: &str, own: u32) -> Option<String> {
    let mine = format!("pid {own})");
    let mut open = 0_u32;
    let mut last = "";
    for line in text.lines() {
        if line.contains(" iniciado (") && line.contains(", pid ") {
            if line.trim_end().ends_with(&mine) {
                break;
            }
            open += 1;
        } else if line.trim_end().ends_with(CLOSED) {
            open = 0;
        } else if line.trim_end().ends_with(ALREADY_OPEN) {
            open = open.saturating_sub(1);
        }
        if let Some(stamp) = line.get(..23).filter(|_| !line.starts_with(' ')) {
            last = stamp;
        }
    }
    (open > 0).then(|| last.to_owned())
}

fn timestamp() -> String {
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    )
}

/// Texto o número del registro de Windows en `HKEY_LOCAL_MACHINE`.
fn machine(path: &str, value: &str) -> Option<String> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(path)
        .and_then(|key| key.get_value::<String, _>(value))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// "26,6": un número con un decimal, como se escribe en el resto de Cut.
pub fn tenths(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

/// Equipo, Windows, GPU y pantallas: lo primero que se pregunta ante un reporte.
pub fn system_report() {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GlobalMemoryStatusEx(&mut memory) };
    let gb = |bytes: u64| bytes as f64 / f64::from(1 << 30);
    let free = tenths(gb(memory.ullAvailPhys));
    crate::log_info!(
        target: "sistema",
        "Procesador: {} · {} hilos · memoria: {:.0} GB, {free} GB libres",
        machine(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString")
            .unwrap_or_else(|| "desconocido".into()),
        thread::available_parallelism().map_or(0, usize::from),
        gb(memory.ullTotalPhys)
    );
    match crate::compat::Capabilities::current() {
        Ok(cap) => crate::log_info!(
            target: "sistema",
            "Windows {} compilación {} · captura de ventana: {}",
            machine(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "DisplayVersion")
                .unwrap_or_default(),
            cap.build,
            match cap.check_window_capture(false) {
                Ok(()) => "disponible".to_string(),
                Err(reason) => format!("no disponible ({reason})"),
            }
        ),
        Err(error) => crate::log_warn!(
            target: "sistema",
            "No se pudo leer la versión de Windows: {error}"
        ),
    }
    unsafe {
        use windows::{
            Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1},
            core::Interface,
        };
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(index) {
                if let Ok(desc) = adapter.GetDesc1() {
                    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(128);
                    let driver = adapter
                        .CheckInterfaceSupport(&IDXGIDevice::IID)
                        .map_or_else(
                            |_| "desconocido".into(),
                            |v| {
                                let v = v as u64;
                                format!(
                                    "{}.{}.{}.{}",
                                    v >> 48,
                                    v >> 32 & 0xffff,
                                    v >> 16 & 0xffff,
                                    v & 0xffff
                                )
                            },
                        );
                    crate::log_info!(
                        target: "sistema",
                        "GPU {index}: {} · {} MB de memoria de video · controlador {driver}",
                        String::from_utf16_lossy(&desc.Description[..len]),
                        desc.DedicatedVideoMemory / (1024 * 1024)
                    );
                }
                index += 1;
            }
        }
    }
    for (index, monitor) in windows_capture::monitor::Monitor::enumerate()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        crate::log_info!(
            target: "sistema",
            "Pantalla {}: {} · {}x{} a {} Hz",
            index + 1,
            monitor.name().unwrap_or_default(),
            monitor.width().unwrap_or(0),
            monitor.height().unwrap_or(0),
            monitor.refresh_rate().unwrap_or(0)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rota_y_conserva_solo_dos_archivos_anteriores() {
        let dir = std::env::temp_dir().join(format!("cut-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cut-2026-12-02.log");
        for round in 0..4u8 {
            fs::write(&file, vec![round; MAX_BYTES as usize]).unwrap();
            rotate(&file);
        }
        assert!(!file.exists());
        assert_eq!(fs::read(dir.join("cut-2026-12-02.1.log")).unwrap()[0], 3);
        assert_eq!(fs::read(dir.join("cut-2026-12-02.2.log")).unwrap()[0], 2);
        assert!(!dir.join("cut-2026-12-02.3.log").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_archivo_por_dia_y_solo_los_dias_recientes() {
        let dir = std::env::temp_dir().join(format!("cut-logs-dias-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            day_file(&dir, "cut", "2026-12-02 15:38:18.704"),
            dir.join("cut-2026-12-02.log")
        );
        for name in [
            "cut-2026-11-28.log",
            "cut-2026-11-29.log",
            "cut-2026-11-29.1.log",
            "cut-2026-11-30.log",
            "cut-2026-12-01.log",
            "editor-2026-11-01.log",
            "actualizacion.log",
        ] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        prune(&dir, "cut", 3);
        assert!(!dir.join("cut-2026-11-28.log").exists());
        for kept in [
            "cut-2026-11-29.log",
            "cut-2026-11-29.1.log",
            "cut-2026-11-30.log",
            "cut-2026-12-01.log",
            "editor-2026-11-01.log",
            "actualizacion.log",
        ] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconoce_solo_archivos_con_fecha() {
        assert_eq!(file_day("cut-2026-12-02.log", "cut"), Some("2026-12-02"));
        assert_eq!(file_day("cut-2026-12-02.2.log", "cut"), Some("2026-12-02"));
        assert_eq!(file_day("cut.log", "cut"), None);
        assert_eq!(file_day("cut-notas.txt", "cut"), None);
        assert_eq!(file_day("editor-2026-12-02.log", "cut"), None);
    }

    fn send(tx: &mpsc::Sender<Message>, second: u32, level: Level, text: &str) {
        tx.send(Message::Line {
            level,
            area: "captura",
            stamp: format!("2026-12-02 15:38:{second:02}.704"),
            text: text.into(),
        })
        .unwrap();
    }

    #[test]
    fn junta_repeticiones_y_no_las_pierde_al_final() {
        let dir = std::env::temp_dir().join(format!("cut-logs-repetidos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        send(&tx, 1, Level::Info, "Uno");
        send(&tx, 2, Level::Info, "Uno");
        send(&tx, 3, Level::Info, "Uno");
        send(&tx, 4, Level::Error, "Primera\n\nSegunda");
        send(&tx, 5, Level::Error, "Primera\n\nSegunda");
        drop(tx);
        writer(&dir, "cut", rx);
        let text = fs::read_to_string(dir.join("cut-2026-12-02.log")).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            [
                "2026-12-02 15:38:01.704 INFO  [captura] Uno",
                "2026-12-02 15:38:03.704 INFO  [captura] (el mensaje anterior se repitió 2 veces más)",
                "2026-12-02 15:38:04.704 ERROR [captura] Primera",
                "    Segunda",
                "2026-12-02 15:38:05.704 ERROR [captura] (el mensaje anterior se repitió 1 vez más)",
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn la_parte_sale_del_modulo_o_del_nombre_dado() {
        assert_eq!(area("Cut::audio"), "audio");
        assert_eq!(area("Cut::native_ui::editor::strip"), "editor");
        assert_eq!(area("Cut::native_ui::gallery"), "biblioteca");
        assert_eq!(area("Cut::native_ui::settings"), "ventana");
        assert_eq!(area("Cut::service"), "cut");
        assert_eq!(area("Cut"), "cut");
        assert_eq!(area("sistema"), "sistema");
    }

    #[test]
    fn reconoce_una_sesion_que_termino_de_golpe() {
        let start = |hour: u32, pid: u32| {
            format!(
                "2026-12-02 {hour:02}:00:00.000 INFO  [cut] Cut 1.0.0 iniciado (cut, pid {pid})\r\n"
            )
        };
        let at = |hour: u32, text: &str| {
            format!("2026-12-02 {hour:02}:30:00.000 INFO  [cut] {text}\r\n")
        };
        let clean = [start(1, 10), at(1, CLOSED), start(2, 20)].concat();
        assert_eq!(unfinished(&clean, 20), None);
        let cut_short = [start(1, 10), at(1, "Clip guardado"), start(2, 20)].concat();
        assert_eq!(
            unfinished(&cut_short, 20).as_deref(),
            Some("2026-12-02 01:30:00.000")
        );
        // Abrir Cut otra vez mientras sigue abierto no es un cierre de golpe.
        let twice = [
            start(1, 10),
            start(1, 11),
            at(1, ALREADY_OPEN),
            at(2, CLOSED),
            start(3, 20),
        ]
        .concat();
        assert_eq!(unfinished(&twice, 20), None);
        assert_eq!(unfinished(&start(1, 20), 20), None);
    }
}
