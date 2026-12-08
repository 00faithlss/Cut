//! Biblioteca: los clips de la carpeta de Cut, con lo que la página necesita para
//! mostrarlos (juego, fecha local, tamaño y forma del video) y las operaciones de
//! archivo que ofrece (papelera, portapapeles y explorador).
use std::{
    collections::HashMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, mpsc::Sender},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{FILETIME, HWND, SYSTEMTIME},
        System::{
            SystemInformation::GetLocalTime,
            Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        },
        UI::Shell::{
            Common::ITEMIDLIST, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
            FOF_SILENT, FOF_WANTNUKEWARNING, ILFindLastID, SHFILEOPSTRUCTW, SHFileOperationW,
            SHOpenFolderAndSelectItems, SHParseDisplayName,
        },
    },
    core::{HSTRING, PCWSTR},
};

use crate::{
    editor::{clip::Clip, job::is_mp4},
    replay::Result,
};

/// Fecha y hora locales de un archivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    /// 0 = domingo.
    pub weekday: u8,
}

impl Local {
    fn from_system(t: SYSTEMTIME) -> Self {
        Self {
            year: t.wYear,
            month: t.wMonth as u8,
            day: t.wDay as u8,
            hour: t.wHour as u8,
            minute: t.wMinute as u8,
            weekday: t.wDayOfWeek as u8,
        }
    }

    pub fn now() -> Self {
        Self::from_system(unsafe { GetLocalTime() })
    }

    /// La hora de un archivo en la zona horaria del equipo.
    pub fn of(time: SystemTime) -> Self {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        // FILETIME cuenta intervalos de 100 ns desde 1601.
        let ticks = since.as_nanos() / 100 + 116_444_736_000_000_000;
        let file = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        unsafe {
            let mut utc = SYSTEMTIME::default();
            let mut local = SYSTEMTIME::default();
            if FileTimeToSystemTime(&file, &mut utc).is_err()
                || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
            {
                return Self::now();
            }
            Self::from_system(local)
        }
    }

    /// Días desde una fecha fija: sirve para agrupar y para "Hoy" y "Ayer".
    pub fn ordinal(&self) -> i64 {
        let (y, m, d) = (
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe
    }
}

/// Un clip de la biblioteca.
pub struct Entry {
    pub path: PathBuf,
    pub file: String,
    pub game: String,
    /// Juego y nombre en minúsculas, listos para el buscador.
    pub search: String,
    /// Exportado desde Cut Editor o con el recorte rápido.
    pub cut: bool,
    pub modified: SystemTime,
    pub when: Local,
    pub bytes: u64,
    pub clip: Arc<Clip>,
}

impl Entry {
    pub fn dur(&self) -> f64 {
        self.clip.dur
    }
    /// Lado corto del video: 1080 en un 1920 × 1080.
    pub fn lines(&self) -> u32 {
        self.clip.recorded.short()
    }
    pub fn fps(&self) -> u32 {
        self.clip.recorded.fps
    }
    pub fn seconds(&self) -> u64 {
        self.modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
}

/// Juego y tipo a partir del nombre que pone Cut: `Cut_Juego_30-11-2026_02.mp4`
/// o `Cut_Juego_30-11-2026_recorte.mp4`.
pub fn describe(stem: &str) -> (String, bool) {
    let mut parts: Vec<&str> = stem.split('_').collect();
    if parts.first().is_some_and(|p| p.eq_ignore_ascii_case("cut")) {
        parts.remove(0);
    }
    let mut cut = false;
    while let Some(last) = parts.last() {
        let number =
            last.len() <= 3 && !last.is_empty() && last.chars().all(|c| c.is_ascii_digit());
        let date = last.len() == 10
            && last.chars().enumerate().all(|(i, c)| {
                if i == 2 || i == 5 {
                    c == '-'
                } else {
                    c.is_ascii_digit()
                }
            });
        if last.eq_ignore_ascii_case("recorte") {
            cut = true;
        } else if last.eq_ignore_ascii_case("manual") && parts.len() > 1 {
            // Grabación manual: el resto del nombre es el de siempre.
        } else if !(number || date) {
            break;
        }
        parts.pop();
    }
    let game = parts.join("_").trim().to_string();
    (if game.is_empty() { "Clip".into() } else { game }, cut)
}

/// Lo que ya se leyó en una pasada anterior, para no abrir otra vez los mismos MP4.
pub type Known = HashMap<PathBuf, Arc<Entry>>;

/// Lee la carpeta en otro hilo. Envía la lista parcial cada pocos clips nuevos y la
/// completa al final (marcada con `true`), de más reciente a más antiguo.
pub fn scan(directory: PathBuf, known: Known, tx: Sender<(Vec<Arc<Entry>>, bool)>) {
    std::thread::spawn(move || {
        let Ok(_com) = crate::com::Mta::enter() else {
            return;
        };
        let mut files = clip_files(&directory);
        files.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut list = Vec::with_capacity(files.len());
        let mut fresh = 0;
        for file in files {
            if let Some(entry) = known
                .get(&file.path)
                .filter(|e| e.modified == file.modified && e.bytes == file.bytes)
            {
                list.push(entry.clone());
                continue;
            }
            // Un clip que todavía se está escribiendo se lee en la próxima pasada.
            if file.settling() {
                continue;
            }
            let ClipFile {
                path,
                modified,
                bytes,
            } = file;
            let Ok(clip) = std::path::absolute(&path)
                .map_err(Into::into)
                .and_then(|absolute| Clip::open(&absolute))
                .map(Clip::summary)
            else {
                continue;
            };
            let stem = clip.stem();
            let (named, _) = describe(&stem);
            let cut = crate::clip_space::is_cut(&path);
            let game = folder_game(&directory, &path).unwrap_or(named);
            let file = clip.file_name();
            list.push(Arc::new(Entry {
                search: format!("{game} {file}").to_lowercase(),
                file,
                path,
                game,
                cut,
                modified,
                when: Local::of(modified),
                bytes,
                clip: Arc::new(clip),
            }));
            fresh += 1;
            if fresh % 8 == 0 && tx.send((list.clone(), false)).is_err() {
                return;
            }
        }
        let _ = tx.send((list, true));
    });
}

/// Un MP4 de la carpeta de clips, con la fecha y el tamaño que da el directorio.
pub struct ClipFile {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub bytes: u64,
}

impl ClipFile {
    /// Recién escrito: puede que Cut o el editor todavía no lo hayan cerrado.
    fn settling(&self) -> bool {
        self.modified
            .elapsed()
            .is_ok_and(|age| age < Duration::from_secs(2))
    }
}

/// Los MP4 de la carpeta de clips y de sus subcarpetas (una por juego y "Escritorio"),
/// sin los `.partial.mp4` que se están guardando. En Windows la fecha y el tamaño
/// llegan con la lectura del directorio, sin abrir cada archivo.
pub fn clip_files(directory: &Path) -> Vec<ClipFile> {
    fn read(folder: &Path, files: &mut Vec<ClipFile>, nested: bool) {
        for entry in std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
        {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && !nested {
                read(&entry.path(), files, true);
                continue;
            }
            let path = entry.path();
            if !kind.is_file() || !is_mp4(&path) || path.to_string_lossy().ends_with(".partial.mp4")
            {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
            {
                files.push(ClipFile {
                    path,
                    modified,
                    bytes: meta.len(),
                });
            }
        }
    }
    let mut files = Vec::new();
    read(directory, &mut files, false);
    files
}

/// Un clip dentro de una subcarpeta pertenece al juego que le da nombre.
fn folder_game(root: &Path, path: &Path) -> Option<String> {
    let parent = path.parent()?;
    if parent == root {
        return None;
    }
    let name = parent.file_name()?.to_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Firma barata de la carpeta: cambia cuando aparece, desaparece o cambia un clip.
/// Deja fuera los clips que todavía se escriben, igual que `scan`: si no, la firma
/// del clip nuevo quedaría guardada antes de poder leerlo y la Biblioteca no lo
/// mostraría hasta otro cambio en la carpeta.
pub fn signature(directory: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut names: Vec<_> = clip_files(directory)
        .into_iter()
        .filter(|file| !file.settling())
        .map(|file| (file.path, file.modified, file.bytes))
        .collect();
    names.sort();
    names.hash(&mut hasher);
    hasher.finish()
}

fn wide_list(paths: &[PathBuf]) -> Vec<u16> {
    let mut list = Vec::new();
    for path in paths {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        list.extend(absolute.as_os_str().encode_wide());
        list.push(0);
    }
    list.push(0);
    list
}

/// Manda los archivos a la Papelera de reciclaje, sin preguntar ni mostrar progreso.
pub fn recycle(paths: &[PathBuf]) -> Result<()> {
    recycle_with(paths, 0)
}

/// Igual, pero Windows pregunta antes de borrar para siempre un clip que no cabe en la
/// papelera. Es para lo que Cut elimina solo.
pub fn recycle_safely(paths: &[PathBuf]) -> Result<()> {
    recycle_with(paths, FOF_WANTNUKEWARNING.0)
}

fn recycle_with(paths: &[PathBuf], extra: u32) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let from = wide_list(paths);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: ((FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 | extra)
            as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(format!("No se pudo enviar a la papelera (código {code}).").into());
    }
    if operation.fAnyOperationsAborted.as_bool() {
        return Err("Se canceló el envío a la papelera.".into());
    }
    Ok(())
}

/// Pone los archivos en el portapapeles (CF_HDROP) para pegarlos en Discord o WhatsApp.
pub fn copy(owner: isize, paths: &[PathBuf]) -> Result<()> {
    crate::editor::shell::copy_many(HWND(owner as _), paths)
}

/// Abre la carpeta con los archivos marcados.
pub fn reveal(paths: &[PathBuf]) -> Result<()> {
    let Some(first) = paths.first() else {
        return Ok(());
    };
    let folder = first.parent().unwrap_or(first);
    unsafe {
        let mut parent: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(
            &HSTRING::from(folder.as_os_str()),
            None,
            &mut parent,
            0,
            None,
        )?;
        let mut items = Vec::new();
        for path in paths {
            let mut item: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut item, 0, None)
                .is_ok()
            {
                items.push(item);
            }
        }
        let children: Vec<*const ITEMIDLIST> = items
            .iter()
            .map(|i| ILFindLastID(*i).cast_const())
            .collect();
        let result = SHOpenFolderAndSelectItems(parent, Some(&children), 0);
        for item in items {
            windows::Win32::System::Com::CoTaskMemFree(Some(item.cast()));
        }
        windows::Win32::System::Com::CoTaskMemFree(Some(parent.cast()));
        Ok(result?)
    }
}

/// "600 MB", "1,9 GB".
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000. {
        format!("{:.1} GB", mb / 1000.).replace('.', ",")
    } else if mb >= 1. {
        format!("{} MB", mb.round() as u64)
    } else {
        format!("{} KB", (bytes / 1000).max(1))
    }
}

/// "02:00".
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.).round() as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// "01:24" o, pasada una hora, "1:01:24".
pub fn clock_long(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        clock(seconds as f64)
    }
}

/// "00:47,2".
pub fn clock_tenths(seconds: f64) -> String {
    let d = (seconds.max(0.) * 10. + 1e-6).floor() as u64;
    format!("{:02}:{:02},{}", d / 600, (d / 10) % 60, d % 10)
}

const WEEKDAYS: [&str; 7] = [
    "domingo",
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Título y subtítulo del grupo de un día: ("Hoy", "lunes 30 de noviembre").
pub fn day_title(day: Local, today: Local) -> (String, String) {
    let weekday = WEEKDAYS[usize::from(day.weekday) % 7];
    let month = MONTHS[usize::from(day.month.clamp(1, 12)) - 1];
    let date = format!("{} de {month}", day.day);
    match today.ordinal() - day.ordinal() {
        0 => ("Hoy".into(), format!("{weekday} {date}")),
        1 => ("Ayer".into(), format!("{weekday} {date}")),
        2..=6 => (capital(weekday), date),
        _ if day.year == today.year => (capital(&date), capital(weekday)),
        _ => (capital(&date), day.year.to_string()),
    }
}

/// "Hoy · 23:18" en el reproductor.
pub fn when_label(day: Local, today: Local) -> String {
    let (title, _) = day_title(day, today);
    format!("{title} · {:02}:{:02}", day.hour, day.minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_nombre_da_el_juego_y_el_tipo() {
        assert_eq!(
            describe("Cut_Counter-Strike 2_30-11-2026_03"),
            ("Counter-Strike 2".into(), false)
        );
        assert_eq!(
            describe("Cut_VALORANT_29-11-2026_recorte"),
            ("VALORANT".into(), true)
        );
        assert_eq!(
            describe("Cut_Rocket League_28-11-2026_recorte_02"),
            ("Rocket League".into(), true)
        );
        assert_eq!(describe("Cut_30-11-2026"), ("Clip".into(), false));
        assert_eq!(describe("partida"), ("partida".into(), false));
        assert_eq!(
            describe("Cut_FiveM_06-12-2026_manual_02"),
            ("FiveM".into(), false)
        );
    }

    #[test]
    fn hoy_ayer_y_dias_de_la_semana() {
        let today = Local {
            year: 2026,
            month: 11,
            day: 30,
            hour: 23,
            minute: 0,
            weekday: 1,
        };
        let day = |d: u8, w: u8| Local {
            day: d,
            weekday: w,
            ..today
        };
        assert_eq!(
            day_title(today, today),
            ("Hoy".into(), "lunes 30 de noviembre".into())
        );
        assert_eq!(
            day_title(day(29, 0), today),
            ("Ayer".into(), "domingo 29 de noviembre".into())
        );
        assert_eq!(
            day_title(day(28, 6), today),
            ("Sábado".into(), "28 de noviembre".into())
        );
        assert_eq!(
            day_title(day(20, 5), today),
            ("20 de noviembre".into(), "Viernes".into())
        );
    }

    #[test]
    fn tamanos_y_tiempos() {
        assert_eq!(size(600_000_000), "600 MB");
        assert_eq!(size(1_900_000_000), "1,9 GB");
        assert_eq!(clock(120.), "02:00");
        assert_eq!(clock_tenths(47.25), "00:47,2");
    }
}
