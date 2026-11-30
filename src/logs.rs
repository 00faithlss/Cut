//! Registro local de diagnóstico: `%LOCALAPPDATA%\CutClipper\logs\<nombre>.log`.
//!
//! Escribir nunca bloquea al que llama: las líneas viajan por un canal a un hilo
//! que las agrupa, rota el archivo al pasar de 1 MB y conserva dos anteriores.
//! Nada sale del equipo; el usuario abre la carpeta desde Ajustes.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 1024 * 1024;
const KEEP: usize = 2;
/// Un mensaje idéntico dentro de esta ventana sólo incrementa un contador.
const REPEAT_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Self::Info => "INFO ",
            Self::Warn => "AVISO",
            Self::Error => "ERROR",
        }
    }
}

enum Message {
    Line {
        level: Level,
        stamp: String,
        text: String,
    },
    /// Responde cuando todo lo anterior ya está en el disco.
    Flush(mpsc::SyncSender<()>),
}

struct Logger {
    tx: mpsc::Sender<Message>,
    file: PathBuf,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Carpeta de los registros, junto a la configuración de Cut.
pub fn directory() -> PathBuf {
    crate::mixer_cache::MixerCache::path().with_file_name("logs")
}

/// Abre `<nombre>.log` e instala el registro de pánicos. Repetirlo no hace nada.
pub fn init(name: &str) {
    if LOGGER.get().is_some() {
        return;
    }
    let dir = directory();
    let _ = fs::create_dir_all(&dir);
    let file = dir.join(format!("{name}.log"));
    rotate(&file);
    let (tx, rx) = mpsc::channel::<Message>();
    let path = file.clone();
    let spawned = thread::Builder::new()
        .name("cut-log".into())
        .spawn(move || writer(&path, rx));
    if spawned.is_err() {
        return;
    }
    if LOGGER.set(Logger { tx, file }).is_err() {
        return;
    }
    install_panic_hook();
    info(format_args!(
        "Cut {} iniciado ({name}, pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    ));
}

pub fn info(message: fmt::Arguments<'_>) {
    write(Level::Info, message);
}

pub fn warn(message: fmt::Arguments<'_>) {
    write(Level::Warn, message);
}

pub fn error(message: fmt::Arguments<'_>) {
    write(Level::Error, message);
}

pub fn write(level: Level, message: fmt::Arguments<'_>) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let _ = logger.tx.send(Message::Line {
        level,
        stamp: timestamp(),
        text: message.to_string(),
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

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logs::info(format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::logs::warn(format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logs::error(format_args!($($arg)*)) };
}

fn writer(path: &Path, rx: mpsc::Receiver<Message>) {
    let mut out = open(path);
    let mut written = fs::metadata(path).map_or(0, |m| m.len());
    let mut last: Option<(Level, String, Instant)> = None;
    let mut repeats = 0_u64;
    let put = |out: &mut Option<BufWriter<File>>, written: &mut u64, line: String| {
        if *written >= MAX_BYTES {
            *out = None;
            rotate(path);
            *out = open(path);
            *written = 0;
        }
        if let Some(file) = out {
            *written += line.len() as u64 + 2;
            let _ = file.write_all(line.as_bytes());
            let _ = file.write_all(b"\r\n");
        }
    };
    while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        let mut waiting = Vec::new();
        while let Some(message) = next.take() {
            match message {
                Message::Flush(done) => waiting.push(done),
                Message::Line { level, stamp, text } => {
                    let same = last.as_ref().is_some_and(|(l, t, at)| {
                        *l == level && *t == text && at.elapsed() < REPEAT_WINDOW
                    });
                    if same {
                        repeats += 1;
                    } else {
                        if repeats > 0 {
                            put(
                                &mut out,
                                &mut written,
                                format!(
                                    "{stamp} {} (el mensaje anterior se repitió {repeats} veces más)",
                                    Level::Info.tag()
                                ),
                            );
                            repeats = 0;
                        }
                        put(
                            &mut out,
                            &mut written,
                            format!("{stamp} {} {text}", level.tag()),
                        );
                        last = Some((level, text, Instant::now()));
                    }
                }
            }
            next = rx.try_recv().ok();
        }
        if let Some(file) = &mut out {
            let _ = file.flush();
        }
        for done in waiting {
            let _ = done.send(());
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

/// `cut.log` → `cut.1.log` → `cut.2.log` cuando el actual llega a 1 MB.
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

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Escribe directo: el proceso puede terminar antes de que el hilo vacíe el canal.
        if let Some(logger) = LOGGER.get() {
            let thread = thread::current();
            let line = format!(
                "{} {} Fallo interno en el hilo «{}»: {info}\r\n",
                timestamp(),
                Level::Error.tag(),
                thread.name().unwrap_or("sin nombre"),
            );
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&logger.file)
            {
                let _ = file.write_all(line.as_bytes());
            }
        }
        previous(info);
    }));
}

fn timestamp() -> String {
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    )
}

/// Versión de Windows, GPU y pantallas: lo primero que se pregunta ante un reporte.
pub fn system_report() {
    match crate::compat::Capabilities::current() {
        Ok(cap) => crate::log_info!(
            "Windows compilación {} · captura de ventana: {}",
            cap.build,
            match cap.check_window_capture(false) {
                Ok(()) => "disponible".to_string(),
                Err(reason) => format!("no disponible ({reason})"),
            }
        ),
        Err(error) => crate::log_warn!("No se pudo leer la versión de Windows: {error}"),
    }
    unsafe {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(index) {
                if let Ok(desc) = adapter.GetDesc1() {
                    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(128);
                    crate::log_info!(
                        "GPU {index}: {} · {} MB de memoria de video",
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
        let file = dir.join("cut.log");
        for round in 0..4u8 {
            fs::write(&file, vec![round; MAX_BYTES as usize]).unwrap();
            rotate(&file);
        }
        assert!(!file.exists());
        assert_eq!(fs::read(dir.join("cut.1.log")).unwrap()[0], 3);
        assert_eq!(fs::read(dir.join("cut.2.log")).unwrap()[0], 2);
        assert!(!dir.join("cut.3.log").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
