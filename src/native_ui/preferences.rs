use crate::{editor::overlay::Overlay, keys::Mode};
use serde::{Deserialize, Serialize};

/// Appearance and behaviour preferences stored in `apariencia.json`.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    /// Used when `system` is false.
    pub light: bool,
    /// Follow the Windows app theme instead of `light`.
    pub system: bool,
    /// Idioma de la interfaz; de fábrica, el de Windows.
    pub language: crate::lang::Language,
    /// Sharks paused (the "Tiburones animados" switch is the inverse).
    pub paused: bool,
    pub seen_version: String,
    /// El tutorial del primer inicio sigue pendiente.
    pub tutorial: bool,
    /// Short tone when a clip is saved. Nothing is ever shown on screen.
    pub sound: bool,
    /// Close button minimizes to the taskbar instead of hiding to the tray.
    pub minimize_on_close: bool,
    /// Descarga sola cada versión nueva y la instala cuando no estás usando el equipo.
    pub auto_update: bool,
    /// Hasta cuándo (segundos Unix) se vio la biblioteca: los clips posteriores son nuevos.
    pub library_seen: u64,
    /// La biblioteca se muestra como lista en vez de cuadrícula.
    pub library_list: bool,
    /// Atajo de "Guardar clip corto"; `None` si está desactivado.
    pub short_key: Option<crate::hotkey::Binding>,
    /// La última tecla del clip corto, para volver a ella al activarlo.
    pub short_last: Option<crate::hotkey::Binding>,
    pub short_seconds: u64,
    /// Atajo que inicia y detiene la grabación manual; `None` si está desactivado.
    pub record_key: Option<crate::hotkey::Binding>,
    pub record_last: Option<crate::hotkey::Binding>,
    /// Atajo que saca un pantallazo; `None` si está desactivado.
    pub shot_key: Option<crate::hotkey::Binding>,
    pub shot_last: Option<crate::hotkey::Binding>,
    /// Punto rojo y tiempo en una esquina mientras se graba a mano.
    pub record_overlay: bool,
    /// En la Biblioteca, pasar el mouse por una miniatura recorre el clip. Abre el
    /// proceso de video mientras se usa, así que viene apagado.
    pub hover_preview: bool,
    /// El replay solo graba con un juego abierto.
    pub game_only: bool,
    /// El replay se apaga cuando nadie usa el equipo y vuelve solo.
    pub pause_away: bool,
    /// Registrar las teclas y el mouse del juego para mostrarlos en los clips.
    pub keys: bool,
    /// Guardarlas aparte de la imagen: solo se ven en Cut y se pueden quitar.
    pub keys_apart: bool,
    /// Cómo se dibujan en la imagen.
    pub keys_look: Overlay,
    pub game_folders: bool,
    /// Ejecutables añadidos a mano como juegos.
    pub games: Vec<String>,
    /// Al pasar el límite, los clips antiguos van a la papelera.
    pub limit: bool,
    pub limit_gb: u32,
    /// Medir cuánto usa Cut, para la sección Telemetría.
    pub telemetry: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            system: false,
            language: Default::default(),
            paused: false,
            seen_version: String::new(),
            tutorial: false,
            sound: true,
            minimize_on_close: false,
            auto_update: true,
            library_seen: 0,
            library_list: false,
            short_key: None,
            short_last: None,
            short_seconds: 30,
            record_key: None,
            record_last: None,
            shot_key: None,
            shot_last: None,
            record_overlay: true,
            hover_preview: false,
            game_only: false,
            pause_away: true,
            keys: false,
            keys_apart: false,
            keys_look: Overlay::default(),
            game_folders: true,
            games: Vec::new(),
            limit: false,
            limit_gb: 50,
            telemetry: true,
        }
    }
}

impl Preferences {
    pub fn capture_directory(&self, root: &std::path::Path, game: &str) -> std::path::PathBuf {
        if self.game_folders {
            root.join(game)
        } else {
            root.to_path_buf()
        }
    }

    pub fn keys_mode(&self) -> Mode {
        match (self.keys, self.keys_apart) {
            (false, _) => Mode::Off,
            (true, true) => Mode::Apart,
            (true, false) => Mode::Painted(self.keys_look),
        }
    }

    /// Las novedades pendientes solo se reconocen cuando se cierran explícitamente.
    pub fn needs_news(&self, returning: bool, current: &str) -> bool {
        if self.seen_version.is_empty() {
            returning
        } else {
            self.seen_version != current
        }
    }
    fn path() -> std::path::PathBuf {
        crate::mixer_cache::MixerCache::path().with_file_name("apariencia.json")
    }
    fn read() -> std::io::Result<Self> {
        match std::fs::read(Self::path()) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn load() -> Self {
        Self::read().unwrap_or_default()
    }

    /// El bloqueo cubre lectura, combinación y reemplazo. Debe vivir en otro
    /// archivo porque el cambio de nombre sustituye apariencia.json.
    pub fn save(&self, library: bool) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.lock()?;
        let disk = Self::read()?;
        let (main, gallery) = if library {
            (&disk, self)
        } else {
            (self, &disk)
        };
        let merged = Self {
            library_seen: gallery.library_seen,
            library_list: gallery.library_list,
            ..main.clone()
        };
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(&merged)?)?;
        std::fs::rename(temp, path)
    }
    /// Whether the interface should use the light theme right now.
    pub fn is_light(&self) -> bool {
        if self.system {
            system_prefers_light()
        } else {
            self.light
        }
    }
}

/// Reads `AppsUseLightTheme` from the registry (Windows 10 1809+ and 11).
pub fn system_prefers_light() -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|value| value != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carpetas_por_juego_respetan_preferencias_anteriores_y_guardadas() {
        let root = std::path::Path::new(r"D:\Mis clips");
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        for game in ["FiveM", "Escritorio"] {
            assert_eq!(prefs.capture_directory(root, game), root.join(game));
        }
        prefs.game_folders = false;
        let saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        for game in ["FiveM", "Escritorio"] {
            assert_eq!(saved.capture_directory(root, game), root);
        }
    }

    #[test]
    fn las_teclas_quedan_en_el_video_salvo_que_se_pidan_aparte() {
        let mode = |text: &str| {
            let prefs: Preferences = serde_json::from_str(text).unwrap();
            prefs.keys_mode()
        };
        assert_eq!(mode("{}"), Mode::Off);
        // Quien ya las tenía activadas también pasa a verlas en todas partes.
        assert_eq!(mode(r#"{"keys":true}"#), Mode::Painted(Overlay::default()));
        assert_eq!(mode(r#"{"keys":true,"keys_apart":true}"#), Mode::Apart);
        assert_eq!(mode(r#"{"keys_apart":true}"#), Mode::Off);
        let Mode::Painted(look) = mode(r#"{"keys":true,"keys_look":{"spot":5}}"#) else {
            panic!("las teclas no van en la imagen");
        };
        assert_eq!((look.spot, look.size), (5, Overlay::default().size));
    }

    #[test]
    fn novedades_no_se_pierden_por_reiniciar_sin_reconocer() {
        let mut prefs = Preferences {
            seen_version: "0.2.3".into(),
            ..Default::default()
        };
        assert!(prefs.needs_news(true, "0.3.0"));
        let restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert!(restored.needs_news(true, "0.3.0"));
        prefs.seen_version = "0.3.0".into();
        assert!(!prefs.needs_news(true, "0.3.0"));
        assert!(!Preferences::default().needs_news(false, "0.3.0"));
    }

    /// El instalador deja solo el idioma cuando no es el de Windows.
    #[test]
    fn el_idioma_del_instalador_conserva_los_demas_ajustes_de_fabrica() {
        let prefs: Preferences = serde_json::from_str(r#"{"language":"english"}"#).unwrap();
        assert_eq!(prefs.language, crate::lang::Language::English);
        assert!(prefs.sound && prefs.seen_version.is_empty());
        assert!(!prefs.needs_news(false, "2.0.0"));
        let prefs: Preferences = serde_json::from_str(r#"{"language":"spanish"}"#).unwrap();
        assert_eq!(prefs.language, crate::lang::Language::Spanish);
    }
}
