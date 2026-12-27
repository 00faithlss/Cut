//! Biblioteca: los clips y los pantallazos, cada uno en su carpeta, con lo que la página necesita para
//! mostrarlos (juego, fecha local, tamaño y forma del video) y las operaciones de
//! archivo que ofrece (papelera, portapapeles y explorador).
use std::{
    collections::HashMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE, HWND, SYSTEMTIME, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
            FindFirstChangeNotificationW, FindNextChangeNotification,
        },
        System::{
            SystemInformation::GetLocalTime,
            Threading::WaitForSingleObject,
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

use crate::lang::{Label, text};
use crate::{
    editor::{clip::Clip, job::is_mp4},
    photo::{self, is_photo},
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

    /// "2026-12-24 15:38"; la hora puede faltar.
    pub fn parse(text: &str) -> Option<Self> {
        let number = |from: usize, to: usize| text.get(from..to)?.parse::<u8>().ok();
        let mut day = Self {
            year: text.get(..4)?.parse().ok()?,
            month: number(5, 7)?,
            day: number(8, 10)?,
            hour: number(11, 13).unwrap_or(0),
            minute: number(14, 16).unwrap_or(0),
            weekday: 0,
        };
        // El día 0 de `ordinal` fue miércoles.
        day.weekday = (day.ordinal() + 3).rem_euclid(7) as u8;
        Some(day)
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

/// Lo que hay en un archivo de la biblioteca.
pub enum Media {
    Clip(Arc<Clip>),
    /// Un pantallazo, con su ancho y su alto.
    Photo(u32, u32),
}

/// Un clip o un pantallazo de la biblioteca.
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
    pub media: Media,
}

impl Entry {
    pub fn clip(&self) -> Option<&Arc<Clip>> {
        match &self.media {
            Media::Clip(clip) => Some(clip),
            Media::Photo(..) => None,
        }
    }
    pub fn is_photo(&self) -> bool {
        matches!(self.media, Media::Photo(..))
    }
    /// Duración en segundos; un pantallazo no tiene.
    pub fn dur(&self) -> f64 {
        self.clip().map_or(0., |clip| clip.dur)
    }
    /// "1080p · 60" en un clip, "1920 × 1080" en un pantallazo.
    pub fn quality(&self) -> String {
        match &self.media {
            Media::Clip(clip) => format!("{}p · {}", clip.recorded.short(), clip.recorded.fps),
            Media::Photo(width, height) => format!("{width} × {height}"),
        }
    }
    pub fn seconds(&self) -> u64 {
        self.modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
}

/// Final del nombre de un recorte. Se reconoce en los dos idiomas, porque hay archivos de
/// antes de cambiarlo.
pub const CUT: Label = text("recorte", "trim");

fn is_cut(part: &str) -> bool {
    CUT.both()
        .iter()
        .any(|name| part.eq_ignore_ascii_case(name))
}

/// Nombre de un recorte; el de otro recorte no repite el final.
pub fn trimmed_stem(stem: &str) -> String {
    let parts: Vec<&str> = stem.split('_').collect();
    let end = parts
        .iter()
        .skip(1)
        .position(|part| CUT.is(part))
        .map_or(parts.len(), |at| at + 1);
    format!("{}_{}", parts[..end].join("_"), CUT.get())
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
        if is_cut(last) {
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

pub const RECENT: usize = 3;

pub enum Scan {
    Unchanged,
    Preview(Vec<Arc<Entry>>),
    Complete(Vec<Arc<Entry>>),
}

struct Watch(HANDLE);

impl Watch {
    fn new(directory: &Path) -> Option<Self> {
        let flags = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        unsafe { FindFirstChangeNotificationW(&HSTRING::from(directory.as_os_str()), true, flags) }
            .ok()
            .map(Self)
    }

    fn quiet(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = FindCloseChangeNotification(self.0);
        }
    }
}

/// De dónde salen los clips y los pantallazos. Pueden ser la misma carpeta.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Folders {
    pub clips: PathBuf,
    pub photos: PathBuf,
}

/// Una carpeta vigilada, que puede no existir todavía.
struct Watched {
    root: PathBuf,
    watch: Option<Watch>,
}

impl Watched {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            watch: Watch::new(root),
        }
    }

    /// Sin cambios desde la última consulta.
    fn quiet(&mut self) -> bool {
        match &self.watch {
            Some(watch) if watch.quiet() => true,
            Some(watch) => {
                if unsafe { FindNextChangeNotification(watch.0) }.is_err() {
                    self.watch = None;
                }
                false
            }
            None => {
                self.watch = Watch::new(&self.root);
                self.watch.is_none() && !self.root.exists()
            }
        }
    }
}

/// Solo recibe consultas mientras se muestran clips. Windows avisa de cambios
/// en las subcarpetas y se hace una pasada de respaldo por si se perdió un aviso.
pub fn scanner(recent: bool, tx: Sender<Scan>) -> Sender<(Folders, bool)> {
    let (ask, requests) = mpsc::channel::<(Folders, bool)>();
    std::thread::spawn(move || {
        crate::priority::raise_thread(
            windows::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL,
        );
        let _com = crate::com::Mta::enter();
        let mut current = Folders::default();
        let mut english = crate::lang::english();
        let mut watched: Vec<Watched> = Vec::new();
        let mut signature = None;
        let mut checked = Instant::now();
        let mut settling = false;
        let mut known = HashMap::<PathBuf, Arc<Entry>>::new();
        for (folders, force) in requests {
            // Al cambiar el idioma se vuelven a leer: "Escritorio" pasa a ser "Desktop".
            let translated = std::mem::replace(&mut english, crate::lang::english()) != english;
            let moved = current != folders || translated;
            if moved || checked.elapsed() >= Duration::from_secs(30) {
                if moved {
                    current = folders;
                    signature = None;
                    known.clear();
                }
                watched = vec![Watched::new(&current.clips)];
                if !recent && current.photos != current.clips {
                    watched.push(Watched::new(&current.photos));
                }
            } else {
                // Se consultan todas: cada aviso recibido hay que volver a pedirlo.
                let changed = watched
                    .iter_mut()
                    .map(Watched::quiet)
                    .filter(|quiet| !quiet);
                let quiet = changed.count() == 0;
                if quiet && !force && !settling {
                    if tx.send(Scan::Unchanged).is_err() {
                        return;
                    }
                    continue;
                }
            }
            checked = Instant::now();
            let mut files = clip_files(&current.clips);
            // La página Captura solo muestra los últimos clips. En Imágenes puede haber de
            // todo: de ahí salen solo los pantallazos de Cut.
            if !recent {
                let own = crate::clip_space::own_files();
                files.extend(files_in(&current.photos, |path| {
                    is_photo(path) && own(path)
                }));
            }
            let count = files.len();
            files.retain(|file| !file.settling());
            settling = files.len() != count;
            files.sort_unstable_by(|a, b| {
                b.modified
                    .cmp(&a.modified)
                    .then_with(|| a.path.cmp(&b.path))
            });
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            files.hash(&mut hash);
            let next = hash.finish();
            if !force && signature == Some(next) {
                if tx.send(Scan::Unchanged).is_err() {
                    return;
                }
                continue;
            }
            let first = signature.replace(next).is_none();
            let limit = if recent { RECENT } else { files.len() };
            let mut list = Vec::with_capacity(limit);
            let renamed_cut = crate::clip_space::renamed_cuts();
            for file in files {
                if list.len() == limit {
                    break;
                }
                if let Some(entry) = known
                    .remove(&file.path)
                    .filter(|e| e.modified == file.modified && e.bytes == file.bytes)
                {
                    list.push(entry);
                    continue;
                }
                let ClipFile {
                    path,
                    modified,
                    bytes,
                } = file;
                let photo = is_photo(&path);
                let root = if photo {
                    &current.photos
                } else {
                    &current.clips
                };
                let media = if photo {
                    photo::size(&path).map(|(width, height)| Media::Photo(width, height))
                } else {
                    std::path::absolute(&path)
                        .map_err(Into::into)
                        .and_then(|absolute| Clip::for_library(&absolute))
                        .map(|clip| Media::Clip(Arc::new(clip)))
                };
                let Ok(media) = media else {
                    continue;
                };
                let name = |part: Option<&std::ffi::OsStr>| {
                    part.unwrap_or_default().to_string_lossy().into_owned()
                };
                let (named, cut) = describe(&name(path.file_stem()));
                let cut = !photo && (cut || renamed_cut(&path));
                let game = crate::clip_folder::shown(folder_game(root, &path).unwrap_or(named));
                let file = name(path.file_name());
                list.push(Arc::new(Entry {
                    search: format!("{game} {file}").to_lowercase(),
                    file,
                    path,
                    game,
                    cut,
                    modified,
                    when: Local::of(modified),
                    bytes,
                    media,
                }));
                // Una primera pantalla rápida. Reenviar todo cada ocho archivos
                // multiplicaba el trabajo en las bibliotecas grandes.
                if first && list.len() == 8 && tx.send(Scan::Preview(list.clone())).is_err() {
                    return;
                }
            }
            known.clear();
            known.extend(list.iter().map(|e| (e.path.clone(), e.clone())));
            if tx.send(Scan::Complete(list)).is_err() {
                return;
            }
        }
    });
    ask
}

/// Un clip o un pantallazo en su carpeta, con la fecha y el tamaño que da el directorio.
#[derive(Hash)]
pub struct ClipFile {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub bytes: u64,
}

impl ClipFile {
    /// Recién escrito: puede que Cut o el editor todavía no lo hayan cerrado. Los
    /// pantallazos aparecen en la carpeta ya terminados.
    fn settling(&self) -> bool {
        !is_photo(&self.path)
            && self
                .modified
                .elapsed()
                .is_ok_and(|age| age < Duration::from_secs(2))
    }
}

/// Los MP4 de la carpeta de clips y de sus subcarpetas. Son los que cuentan para el
/// límite de espacio: los pantallazos no se borran solos.
pub fn clip_files(directory: &Path) -> Vec<ClipFile> {
    files_in(directory, is_mp4)
}

/// Los archivos que acepta `wanted` en la carpeta y en sus subcarpetas (una por juego y
/// "Escritorio"), sin los `.partial` que se están guardando. En Windows la fecha y el
/// tamaño llegan con la lectura del directorio, sin abrir cada archivo.
fn files_in(directory: &Path, wanted: impl Fn(&Path) -> bool) -> Vec<ClipFile> {
    fn read(
        folder: &Path,
        files: &mut Vec<ClipFile>,
        nested: bool,
        wanted: &impl Fn(&Path) -> bool,
    ) {
        for entry in std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
        {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && !nested {
                read(&entry.path(), files, true, wanted);
                continue;
            }
            let path = entry.path();
            let partial = path
                .file_stem()
                .is_some_and(|stem| stem.to_string_lossy().ends_with(".partial"));
            if !kind.is_file() || partial || !wanted(&path) {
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
    read(directory, &mut files, false, &wanted);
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
        return Err(trf!(
            "No se pudo enviar a la papelera (código {code}).",
            "Couldn't move to the Recycle Bin (code {code})."
        )
        .into());
    }
    if operation.fAnyOperationsAborted.as_bool() {
        return Err(tr!(
            "Se canceló el envío a la papelera.",
            "Moving to the Recycle Bin was canceled."
        )
        .into());
    }
    Ok(())
}

/// Pone los archivos en el portapapeles (CF_HDROP) para pegarlos en Discord o WhatsApp.
pub fn copy(owner: isize, paths: &[PathBuf]) -> Result<()> {
    crate::editor::shell::copy_many(HWND(owner as _), paths)
}

/// Pone una imagen en el portapapeles para pegarla en un chat o en otro programa.
pub fn copy_image(owner: isize, image: &photo::Copied) -> Result<()> {
    crate::editor::shell::copy_image(HWND(owner as _), image)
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
        crate::lang::decimal(format!("{:.1} GB", mb / 1000.))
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
    crate::lang::decimal(format!("{:02}:{:02}.{}", d / 600, (d / 10) % 60, d % 10))
}

const WEEKDAYS: [Label; 7] = [
    text("domingo", "Sunday"),
    text("lunes", "Monday"),
    text("martes", "Tuesday"),
    text("miércoles", "Wednesday"),
    text("jueves", "Thursday"),
    text("viernes", "Friday"),
    text("sábado", "Saturday"),
];
const MONTHS: [Label; 12] = [
    text("enero", "January"),
    text("febrero", "February"),
    text("marzo", "March"),
    text("abril", "April"),
    text("mayo", "May"),
    text("junio", "June"),
    text("julio", "July"),
    text("agosto", "August"),
    text("septiembre", "September"),
    text("octubre", "October"),
    text("noviembre", "November"),
    text("diciembre", "December"),
];

pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Título y subtítulo del grupo de un día: ("Hoy", "lunes 30 de noviembre").
pub fn day_title(day: Local, today: Local) -> (String, String) {
    let weekday = WEEKDAYS[usize::from(day.weekday) % 7].get();
    let month = MONTHS[usize::from(day.month.clamp(1, 12)) - 1].get();
    let date = trf!("{} de {month}", "{month} {}", day.day);
    let full = || trf!("{weekday} {date}", "{weekday}, {date}");
    match today.ordinal() - day.ordinal() {
        0 => (tr!("Hoy", "Today").into(), full()),
        1 => (tr!("Ayer", "Yesterday").into(), full()),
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
    fn una_fecha_escrita_se_lee_con_su_dia_de_la_semana() {
        let day = Local::parse("2026-12-24 15:38").unwrap();
        assert_eq!((day.year, day.month, day.day), (2026, 12, 24));
        assert_eq!((day.hour, day.minute), (15, 38));
        assert_eq!(WEEKDAYS[usize::from(day.weekday)].get(), "jueves");
        let today = Local::parse("2026-12-25").unwrap();
        assert_eq!(when_label(day, today), "Ayer · 15:38");
        assert!(Local::parse("ayer").is_none());
    }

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
    fn un_recorte_se_reconoce_en_los_dos_idiomas_y_no_repite_el_final() {
        assert_eq!(
            describe("Cut_VALORANT_29-11-2026_trim_02"),
            ("VALORANT".into(), true)
        );
        for stem in ["a_1", "a_1_recorte", "a_1_recorte_02", "a_1_trim"] {
            assert_eq!(trimmed_stem(stem), "a_1_recorte");
        }
        assert_eq!(trimmed_stem("trim"), "trim_recorte");
        assert_eq!(trimmed_stem("Cut_trimania"), "Cut_trimania_recorte");
    }

    #[test]
    fn los_pantallazos_no_cuentan_como_clips() {
        let directory = std::env::temp_dir().join(format!("cut-lista-{}", std::process::id()));
        let game = directory.join("Juego");
        std::fs::create_dir_all(&game).unwrap();
        for name in ["a.mp4", "a.partial.mp4", "b.PNG", "b.partial.png", "c.txt"] {
            std::fs::write(game.join(name), b"x").unwrap();
        }
        assert_eq!(clip_files(&directory).len(), 1);
        let all = files_in(&directory, |path| is_mp4(path) || is_photo(path));
        assert_eq!(all.len(), 2);
        std::fs::remove_dir_all(directory).unwrap();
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
