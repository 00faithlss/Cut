//! Clips favoritos y límite de espacio de la carpeta de clips.
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::library::{self, ClipFile};

/// Límites que se pueden elegir, en GB.
pub const LIMITS: [u32; 4] = [10, 25, 50, 100];
/// Con menos espacio que esto antes del límite, Ajustes avisa.
pub const WARN: u64 = 2_500_000_000;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Marks {
    favorites: BTreeSet<String>,
    /// Clips renombrados desde Cut: ya no empiezan por "Cut_", pero siguen siendo suyos.
    renamed: BTreeSet<String>,
    /// De esos, los que eran recortes: el nombre nuevo ya no lo dice.
    cuts: BTreeSet<String>,
}

static MARKS: Mutex<Option<Marks>> = Mutex::new(None);

thread_local! {
    /// La última carpeta resuelta: los clips de un listado comparten unas pocas.
    static FOLDER: RefCell<Option<(PathBuf, PathBuf, Instant)>> = const { RefCell::new(None) };
}

/// Ubicación real de una carpeta: la misma puede llegar escrita con nombres cortos
/// (ADMINI~1), a través de un enlace o con otras mayúsculas.
fn real_folder(folder: &Path) -> PathBuf {
    FOLDER.with_borrow_mut(|last| {
        if let Some((from, to, at)) = last
            && from == folder
            && at.elapsed() < Duration::from_secs(2)
        {
            return to.clone();
        }
        let Ok(real) = std::fs::canonicalize(folder) else {
            return std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
        };
        *last = Some((folder.to_path_buf(), real.clone(), Instant::now()));
        real
    })
}

/// Identidad de un clip. Windows no distingue mayúsculas en las rutas.
fn key(path: &Path) -> String {
    let real = match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => real_folder(folder).join(name),
        _ => path.to_path_buf(),
    };
    real.to_string_lossy().to_lowercase()
}

impl Marks {
    fn path() -> PathBuf {
        crate::mixer_cache::MixerCache::path().with_file_name("biblioteca.json")
    }

    fn load() -> std::io::Result<Self> {
        match std::fs::read(Self::path()) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temporary, path)
    }

    fn favorite(&self, path: &Path) -> bool {
        !self.favorites.is_empty() && self.favorites.contains(&key(path))
    }

    /// Solo los clips de Cut cuentan para el límite: en la carpeta puede haber otros
    /// videos y esos nunca se tocan.
    fn own(&self, path: &Path) -> bool {
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.get(..4)
                    .is_some_and(|p| p.eq_ignore_ascii_case("cut_"))
            });
        named || self.favorite(path) || self.renamed.contains(&key(path))
    }

    fn cut(&self, path: &Path) -> bool {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        library::describe(&stem).1 || self.renamed_cut(path)
    }

    fn renamed_cut(&self, path: &Path) -> bool {
        !self.cuts.is_empty() && self.cuts.contains(&key(path))
    }

    fn rename(&mut self, from: &Path, to: &Path) {
        let own = self.own(from);
        let cut = self.cut(from);
        self.cuts.remove(&key(from));
        if cut {
            self.cuts.insert(key(to));
        }
        if self.favorites.remove(&key(from)) {
            self.favorites.insert(key(to));
        }
        self.renamed.remove(&key(from));
        if own {
            self.renamed.insert(key(to));
        }
    }
}

/// Si el archivo no se puede leer devuelve el error, en vez de una lista vacía que
/// dejaría los favoritos sin protección.
fn marks() -> std::io::Result<Marks> {
    let mut marks = MARKS.lock().unwrap();
    if marks.is_none() {
        *marks = Some(Marks::load()?);
    }
    Ok(marks.clone().unwrap_or_default())
}

fn change(edit: impl FnOnce(&mut Marks)) -> std::io::Result<()> {
    let mut next = marks()?;
    edit(&mut next);
    next.save()?;
    *MARKS.lock().unwrap() = Some(next);
    Ok(())
}

/// Los favoritos entre estos clips.
pub fn favorites<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> HashSet<PathBuf> {
    let marks = marks().unwrap_or_default();
    paths.filter(|path| marks.favorite(path)).cloned().collect()
}

/// Una sola lectura de las marcas para todo el listado.
pub fn renamed_cuts() -> impl Fn(&Path) -> bool {
    let marks = marks().unwrap_or_default();
    move |path| marks.renamed_cut(path)
}

/// Los archivos de Cut, aunque ya no se llamen "Cut_…". Una sola lectura de las marcas.
pub fn own_files() -> impl Fn(&Path) -> bool {
    let marks = marks().unwrap_or_default();
    move |path| marks.own(path)
}

/// Marca como de Cut un archivo que guardó con el nombre de uno renombrado.
pub fn adopt(path: &Path) -> std::io::Result<()> {
    if marks()?.own(path) {
        return Ok(());
    }
    change(|marks| {
        marks.renamed.insert(key(path));
    })
}

pub fn set_favorite(path: &Path, on: bool) -> std::io::Result<()> {
    change(|marks| {
        if on {
            marks.favorites.insert(key(path));
        } else {
            marks.favorites.remove(&key(path));
        }
    })
}

/// El mismo archivo con otro nombre: conserva la carpeta y la extensión.
pub fn renamed(path: &Path, stem: &str) -> PathBuf {
    let mut name = std::ffi::OsString::from(stem);
    name.push(".");
    name.push(path.extension().unwrap_or("mp4".as_ref()));
    path.with_file_name(name)
}

/// Cambia el nombre del archivo, sin reemplazar otro, y conserva su marca de favorito.
pub fn rename(from: &Path, stem: &str) -> std::io::Result<PathBuf> {
    let to = renamed(from, stem);
    // Primero la marca nueva: si algo falla en medio, el favorito sigue protegido.
    let before = marks()?;
    let mut next = before.clone();
    next.rename(from, &to);
    if before.favorite(from) {
        next.favorites.insert(key(from));
    }
    next.save()?;
    if let Err(error) = crate::clip_name::move_file(from, &to) {
        let _ = before.save();
        return Err(error);
    }
    if key(from) != key(&to) {
        next.favorites.remove(&key(from));
    }
    let _ = next.save();
    *MARKS.lock().unwrap() = Some(next);
    Ok(to)
}

/// Por qué no sirve un nombre nuevo, o `None` si es válido.
pub fn name_error(stem: &str) -> Option<&'static str> {
    let upper = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.ends_with(|c: char| c.is_ascii_digit()));
    if stem.trim().is_empty() {
        Some(tr!("Escribe un nombre.", "Enter a name."))
    } else if stem
        .chars()
        .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        Some(tr!(
            r#"No puede llevar \ / : * ? " < > |"#,
            r#"It can't contain \ / : * ? " < > |"#
        ))
    } else if stem.chars().count() > 120 {
        Some(tr!("Máximo 120 caracteres.", "120 characters maximum."))
    } else if device {
        Some(tr!(
            "Windows reserva ese nombre.",
            "Windows reserves that name."
        ))
    } else if stem.to_lowercase().ends_with(".partial") {
        Some(tr!(
            "Ese final lo usa Cut mientras guarda un clip.",
            "Cut uses that ending while saving a clip."
        ))
    } else {
        None
    }
}

/// Espacio de los clips de Cut por tipo.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Usage {
    pub favorites: u64,
    pub replays: u64,
    pub cuts: u64,
    /// Espacio libre en el disco de la carpeta.
    pub free: Option<u64>,
    /// Nombre del clip que se iría primero.
    pub oldest: Option<String>,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.favorites + self.replays + self.cuts
    }
}

pub fn usage(directory: &Path) -> Usage {
    let marks = Marks::load().unwrap_or_default();
    let mut usage = Usage {
        free: free_space(directory),
        ..Usage::default()
    };
    let mut oldest: Option<ClipFile> = None;
    for file in library::clip_files(directory) {
        if !marks.own(&file.path) {
            continue;
        }
        if marks.favorite(&file.path) {
            usage.favorites += file.bytes;
            continue;
        }
        if marks.cut(&file.path) {
            usage.cuts += file.bytes;
        } else {
            usage.replays += file.bytes;
        }
        if oldest.as_ref().is_none_or(|o| file.modified < o.modified) {
            oldest = Some(file);
        }
    }
    usage.oldest =
        oldest.and_then(|file| Some(file.path.file_name()?.to_string_lossy().into_owned()));
    usage
}

pub fn free_space(directory: &Path) -> Option<u64> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let existing = directory.ancestors().find(|path| path.exists())?;
    let mut free = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(existing.as_os_str()),
            Some(&mut free),
            None,
            None,
        )
    }
    .ok()?;
    Some(free)
}

/// Los clips más antiguos que sobran para volver al límite. Ni los favoritos ni el
/// clip recién guardado salen nunca.
fn excess(mut files: Vec<ClipFile>, marks: &Marks, limit: u64, keep: &Path) -> Vec<PathBuf> {
    files.retain(|file| marks.own(&file.path));
    let mut total: u64 = files.iter().map(|file| file.bytes).sum();
    files.sort_by_key(|file| file.modified);
    let keep = key(keep);
    let mut out = Vec::new();
    for file in files {
        if total <= limit {
            break;
        }
        if marks.favorite(&file.path) || key(&file.path) == keep {
            continue;
        }
        total -= file.bytes;
        out.push(file.path);
    }
    out
}

/// Aplica el límite después de guardar un clip. Devuelve cuántos fueron a la papelera.
pub fn enforce(directory: &Path, limit_gb: u32, saved: &Path) -> crate::replay::Result<usize> {
    // Sin poder leer los favoritos no se borra nada.
    // Los favoritos se editan en el proceso de la Biblioteca. La copia en
    // memoria de la bandeja puede ser anterior al último cambio.
    let marks = Marks::load()?;
    let paths = excess(
        library::clip_files(directory),
        &marks,
        u64::from(limit_gb) * 1_000_000_000,
        saved,
    );
    library::recycle_safely(&paths)?;
    Ok(paths.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn file(name: &str, age: u64, bytes: u64) -> ClipFile {
        ClipFile {
            path: PathBuf::from(r"C:\Clips").join(name),
            modified: UNIX_EPOCH + Duration::from_secs(1000 - age),
            bytes,
        }
    }

    fn names(paths: Vec<PathBuf>) -> Vec<String> {
        paths
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn el_limite_saca_los_mas_antiguos_sin_tocar_favoritos_ni_videos_ajenos() {
        let mut marks = Marks::default();
        marks
            .favorites
            .insert(key(Path::new(r"c:\clips\CUT_a.mp4")));
        let files = || {
            vec![
                file("Cut_nuevo.mp4", 0, 40),
                file("Cut_c.mp4", 10, 40),
                file("Cut_b.mp4", 20, 40),
                file("Cut_a.mp4", 30, 40),
                file("vacaciones.mp4", 90, 9000),
            ]
        };
        let keep = Path::new(r"C:\Clips\Cut_nuevo.mp4");
        assert!(excess(files(), &marks, 160, keep).is_empty());
        assert_eq!(names(excess(files(), &marks, 130, keep)), ["Cut_b.mp4"]);
        // Aunque no alcance, quedan el favorito y el recién guardado.
        assert_eq!(
            names(excess(files(), &marks, 10, keep)),
            ["Cut_b.mp4", "Cut_c.mp4"]
        );
    }

    #[test]
    fn renombrar_conserva_el_favorito_y_sigue_contando_para_el_limite() {
        let mut marks = Marks::default();
        let (from, to) = (
            Path::new(r"C:\Clips\Cut_a.mp4"),
            Path::new(r"C:\Clips\ace.mp4"),
        );
        marks.favorites.insert(key(from));
        marks.rename(from, to);
        assert!(marks.favorite(to) && !marks.favorite(from));
        marks.favorites.clear();
        assert!(marks.own(to));
        assert!(!marks.own(Path::new(r"C:\Clips\otro.mp4")));
    }

    #[test]
    fn el_mismo_clip_por_un_enlace_o_con_otras_mayusculas_sigue_siendo_favorito() {
        let root = std::env::temp_dir().join(format!("cut-favoritos-{}", std::process::id()));
        let (real, link) = (root.join("Carpeta de clips"), root.join("enlace"));
        std::fs::create_dir_all(&real).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap();
        assert!(made.status.success());
        let mut marks = Marks::default();
        marks.favorites.insert(key(&real.join("Cut_a.mp4")));
        assert!(marks.favorite(&link.join("CUT_A.mp4")));
        assert!(marks.favorite(&root.join("CARPETA DE CLIPS").join("cut_a.mp4")));
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nombres_que_windows_no_acepta() {
        assert!(name_error("Ace en Mirage").is_none());
        for bad in ["", "  ", "a/b", "a:b", "CON", "com1", "x.partial"] {
            assert!(name_error(bad).is_some(), "{bad}");
        }
        assert!(name_error(&"a".repeat(121)).is_some());
    }
}
