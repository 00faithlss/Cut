//! Carpeta de cada clip según el programa que se estaba usando al guardarlo:
//! un juego va a su propia carpeta y el resto (Discord, navegadores, Explorer…) a
//! "Escritorio".
use std::path::Path;

use crate::lang::{Label, text};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetWindowRect, GetWindowTextW,
            GetWindowThreadProcessId,
        },
    },
    core::PWSTR,
};

pub const DESKTOP: Label = text("Escritorio", "Desktop");

/// El nombre de un juego o el del escritorio, este último en el idioma de la interfaz aunque
/// la carpeta se haya creado con el otro.
pub fn shown(game: String) -> String {
    if DESKTOP.is(&game) {
        DESKTOP.get().into()
    } else {
        game
    }
}

/// Juegos conocidos cuyo ejecutable no coincide con su nombre.
const GAMES: &[(&str, &str)] = &[
    ("fivem", "FiveM"),
    ("league of legends", "League of Legends"),
    ("leagueclientux", "League of Legends"),
    ("leagueclient", "League of Legends"),
    ("valorant-win64-shipping", "VALORANT"),
    ("valorant", "VALORANT"),
    ("cs2", "Counter-Strike 2"),
    ("csgo", "Counter-Strike"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("r5apex", "Apex Legends"),
    ("r5apex_dx12", "Apex Legends"),
    ("gta5", "GTA V"),
    ("gta5_enhanced", "GTA V"),
    ("gtavlauncher", "GTA V"),
    ("ragemp_v", "RAGE Multiplayer"),
    ("rocketleague", "Rocket League"),
    ("overwatch", "Overwatch 2"),
    ("robloxplayerbeta", "Roblox"),
    ("dota2", "Dota 2"),
    ("eldenring", "Elden Ring"),
    ("cod", "Call of Duty"),
    ("blackops6", "Call of Duty"),
    ("modernwarfare", "Call of Duty"),
    ("rainbowsix", "Rainbow Six Siege"),
    ("rainbowsix_vulkan", "Rainbow Six Siege"),
    ("rainbowsix_be", "Rainbow Six Siege"),
    ("tslgame", "PUBG"),
    ("rustclient", "Rust"),
    ("destiny2", "Destiny 2"),
    ("marvel-win64-shipping", "Marvel Rivals"),
    ("deadlock", "Deadlock"),
    ("project8", "Deadlock"),
    ("minecraft", "Minecraft"),
    ("minecraft.windows", "Minecraft"),
    ("javaw", "Minecraft"),
    ("thefinals", "The Finals"),
    ("discovery", "The Finals"),
    ("eafc25", "EA SPORTS FC"),
    ("fc25", "EA SPORTS FC"),
    ("fc26", "EA SPORTS FC"),
    ("helldivers2", "Helldivers 2"),
    ("tarkov", "Escape from Tarkov"),
    ("escapefromtarkov", "Escape from Tarkov"),
    ("pathofexile", "Path of Exile"),
    ("pathofexile_x64", "Path of Exile"),
    ("pathofexile2", "Path of Exile 2"),
    ("wow", "World of Warcraft"),
    ("hearthstone", "Hearthstone"),
    ("diablo iv", "Diablo IV"),
    ("osu!", "osu!"),
    ("genshinimpact", "Genshin Impact"),
    ("zenlesszonezero", "Zenless Zone Zero"),
    ("starrail", "Honkai: Star Rail"),
    ("battlefield6", "Battlefield 6"),
    ("bf2042", "Battlefield 2042"),
    ("arc raiders", "ARC Raiders"),
    ("pioneergame", "ARC Raiders"),
];

/// Programas de escritorio: sus clips van a "Escritorio" aunque estén a pantalla completa.
const APPS: &[&str] = &[
    "explorer",
    "discord",
    "discordptb",
    "discordcanary",
    "chrome",
    "msedge",
    "firefox",
    "opera",
    "opera_gx",
    "brave",
    "vivaldi",
    "arc",
    "zen",
    "librewolf",
    "iexplore",
    "spotify",
    "steam",
    "steamwebhelper",
    "epicgameslauncher",
    "battle.net",
    "riotclientux",
    "riotclientservices",
    "eadesktop",
    "origin",
    "ubisoftconnect",
    "upc",
    "galaxyclient",
    "fivem_launcher",
    "whatsapp",
    "whatsapp.root",
    "telegram",
    "slack",
    "teams",
    "ms-teams",
    "zoom",
    "skype",
    "outlook",
    "olk",
    "winword",
    "excel",
    "powerpnt",
    "onenote",
    "notepad",
    "notepad++",
    "code",
    "cursor",
    "devenv",
    "idea64",
    "obs64",
    "obs32",
    "vlc",
    "mpc-hc64",
    "mpc-be64",
    "wmplayer",
    "photos",
    "microsoft.photos",
    "applicationframehost",
    "systemsettings",
    "taskmgr",
    "searchhost",
    "searchapp",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "lockapp",
    "windowsterminal",
    "cmd",
    "powershell",
    "pwsh",
    "conhost",
    "figma",
    "notion",
    "obsidian",
    "claude",
    "chatgpt",
    "cut",
];

/// El escritorio, el menú Inicio y la pantalla de bloqueo.
const SHELL: &[&str] = &[
    "explorer",
    "applicationframehost",
    "searchhost",
    "searchapp",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "lockapp",
];

/// Programas que abren juegos, con sus ventanas y auxiliares.
const LAUNCHERS: &[&str] = &[
    "steam",
    "steamwebhelper",
    "epicgameslauncher",
    "epicwebhelper",
    "battle.net",
    "riotclientservices",
    "riotclientux",
    "riotclientuxrender",
    "riot client",
    "leagueclient",
    "leagueclientux",
    "leagueclientuxrender",
    "eadesktop",
    "ealauncher",
    "origin",
    "ubisoftconnect",
    "upc",
    "uplaywebcore",
    "galaxyclient",
    "galaxyclient helper",
    "xboxpcapp",
    "hyp",
    "wgc",
    "itch",
    "heroic",
    "playnite.desktopapp",
    "playnite.fullscreenapp",
    "curseforge",
    "amazon games",
    "amazon games ui",
];

/// `true` si el programa abre juegos pero no es uno. Recibe el nombre sin `.exe`.
pub fn is_launcher(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    LAUNCHERS.contains(&name.as_str()) || name.contains("launcher")
}

/// `true` si es un programa de escritorio conocido. Recibe el nombre sin `.exe`.
pub fn is_desktop_app(name: &str) -> bool {
    APPS.contains(&name.trim().to_lowercase().as_str())
}

/// Juegos añadidos a mano en Ajustes: rutas completas de sus ejecutables.
static ADDED: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

pub fn set_added(games: &[String]) {
    *ADDED.write().unwrap() = games.to_vec();
}

fn added_game(process: &str) -> bool {
    ADDED
        .read()
        .unwrap()
        .iter()
        .any(|game| game.to_lowercase() == process.to_lowercase())
}

/// Nombre con que se muestra un juego añadido y el de su carpeta de clips.
pub fn added_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = known_game(&stem.to_lowercase())
        .map(str::to_owned)
        .or_else(|| store_game(path))
        .or_else(|| product_name(path))
        .unwrap_or_else(|| pretty(&stem));
    crate::clip_name::safe_game_name(&name)
}

/// Lo que se sabe de la ventana del clip.
pub struct Window {
    /// Ruta completa del ejecutable (en las pruebas, a veces solo su nombre).
    pub process: String,
    pub title: String,
    pub fullscreen: bool,
}

impl Window {
    pub fn foreground() -> Option<Self> {
        Self::of(unsafe { GetForegroundWindow() }.0 as isize)
    }

    pub fn of(handle: isize) -> Option<Self> {
        if handle == 0 {
            return None;
        }
        let hwnd = HWND(handle as *mut _);
        // Un diálogo o la ventana de un juego hija apuntan a su ventana principal.
        let root = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
        let hwnd = if root.is_invalid() { hwnd } else { root };
        Some(Self {
            process: process_path(hwnd).unwrap_or_default(),
            title: title(hwnd),
            fullscreen: fullscreen(hwnd),
        })
    }
}

/// Carpeta del clip que se guarda ahora. Con la captura de una ventana manda esa
/// ventana. Si no, el programa que está delante; y si ese no es un juego (por
/// ejemplo Spotify encima de Deadlock), el primer juego abierto detrás, de la
/// ventana usada más recientemente a la más antigua.
pub fn current(captured: Option<isize>) -> String {
    if let Some(handle) = captured {
        return classify(Window::of(handle).as_ref(), true);
    }
    open_game().unwrap_or_else(|| DESKTOP.get().into())
}

/// El juego que está delante o, si no, el primero abierto detrás.
pub fn open_game() -> Option<String> {
    if let Some(name) = Window::foreground()
        .as_ref()
        .and_then(|window| detect(window, Seen::Front))
    {
        return Some(name);
    }
    let mut checked = std::collections::HashSet::new();
    open_windows()
        .into_iter()
        .filter_map(Window::of)
        .filter(|window| checked.insert(window.process.to_lowercase()))
        .find_map(|window| detect(&window, Seen::Behind))
}

/// Ruta del programa que está delante.
pub fn front_process() -> Option<String> {
    process_path(unsafe { GetForegroundWindow() })
}

/// Con qué se está grabando: el juego, si hay uno abierto, o el programa que está delante.
/// Dice también si es un juego.
pub fn program(captured: Option<isize>) -> (String, bool) {
    let game = captured
        .and_then(Window::of)
        .and_then(|window| detect(&window, Seen::Captured))
        .or_else(open_game);
    match game {
        Some(name) => (name, true),
        None => (
            front_process()
                .and_then(|path| app_name(Path::new(&path)))
                .unwrap_or_else(|| DESKTOP.get().into()),
            false,
        ),
    }
}

/// El nombre visible de un programa de escritorio; `None` si es parte de Windows.
fn app_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    if SHELL.contains(&stem.to_lowercase().as_str()) {
        return None;
    }
    let name = file_product(path)
        .filter(|name| name.chars().count() <= 40 && !name.to_lowercase().contains("windows"))
        .unwrap_or_else(|| pretty(&stem));
    Some(name).filter(|name| !name.is_empty())
}

/// Cómo se ve la ventana al guardar el clip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// Es la ventana que se captura.
    Captured,
    /// Está delante.
    Front,
    /// Está abierta detrás de otra.
    Behind,
}

/// Carpeta del clip: el nombre del juego o "Escritorio".
pub fn classify(window: Option<&Window>, captured_window: bool) -> String {
    let seen = if captured_window {
        Seen::Captured
    } else {
        Seen::Front
    };
    window
        .and_then(|window| detect(window, seen))
        .unwrap_or_else(|| DESKTOP.get().into())
}

/// El juego de una ventana, o `None` si es parte del escritorio.
fn detect(window: &Window, seen: Seen) -> Option<String> {
    let stem = Path::new(&window.process)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if let Some(name) = known_game(&stem) {
        return Some(name.into());
    }
    if added_game(&window.process) {
        return Some(added_name(Path::new(&window.process)));
    }
    if stem.is_empty() || is_desktop_app(&stem) || LAUNCHERS.contains(&stem.as_str()) {
        return None;
    }
    let path = Path::new(&window.process);
    // Instalado desde una tienda (Steam, Epic, Riot, Xbox…): es un juego, con el
    // nombre que le da la tienda.
    if let Some(name) = store_game(path) {
        return Some(crate::clip_name::safe_game_name(&name));
    }
    // Si no, es un juego cuando Windows lo tiene registrado como tal, cuando se
    // captura su ventana o cuando está delante ocupando toda la pantalla. Detrás de
    // otra ventana solo valen las señales seguras: una ventana grande no basta.
    let game = match seen {
        Seen::Captured => true,
        Seen::Front => window.fullscreen || windows_knows_game(path),
        Seen::Behind => windows_knows_game(path),
    };
    if !game {
        return None;
    }
    let title = clean_title(&window.title);
    let name = product_name(path)
        .or_else(|| (!title.is_empty()).then_some(title))
        .unwrap_or_else(|| pretty(&stem));
    Some(crate::clip_name::safe_game_name(&name))
}

/// Ventanas visibles con título, de la usada más recientemente a la más antigua.
fn open_windows() -> Vec<isize> {
    use windows::{
        Win32::{
            Foundation::LPARAM,
            UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, IsWindowVisible},
        },
        core::BOOL,
    };
    unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` apunta al vector de `open_windows`, vivo durante EnumWindows.
        let list = unsafe { &mut *(list.0 as *mut Vec<isize>) };
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && unsafe { GetWindowTextLengthW(hwnd) } > 0 {
            list.push(hwnd.0 as isize);
        }
        true.into()
    }
    let mut list: Vec<isize> = Vec::new();
    // EnumWindows recorre las ventanas en orden Z: primero las de más arriba.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize)) };
    list
}

/// Dónde dejan sus juegos las tiendas: la carpeta que sigue es la del juego.
/// La última lista son subcarpetas de la tienda que no son juegos (sus launchers).
const STORES: &[(&[&str], &[&str])] = &[
    (&["steamapps", "common"], &[]),
    (
        &["epic games"],
        &["launcher", "epicgameslauncher", "directxredist"],
    ),
    (&["riot games"], &["riot client"]),
    (&["xboxgames"], &["gamesave"]),
    (&["modifiablewindowsapps"], &[]),
    (&["ea games"], &[]),
    (&["electronic arts"], &["ea desktop", "ea app"]),
    (&["ubisoft game launcher", "games"], &[]),
    (&["gog galaxy", "games"], &[]),
    (&["gog games"], &[]),
    (&["rockstar games"], &["launcher", "social club"]),
    (&["games"], &[]),
];

/// Carpeta del juego según la tienda: `…\steamapps\common\Hades\Hades.exe` → "Hades".
fn store_folder(path: &Path) -> Option<(usize, String)> {
    let parts: Vec<String> = path
        .parent()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let lower: Vec<String> = parts.iter().map(|p| p.to_lowercase()).collect();
    for (index, (pattern, launchers)) in STORES.iter().enumerate() {
        let found = (0..lower.len()).find(|&i| {
            i + pattern.len() < lower.len()
                && pattern
                    .iter()
                    .enumerate()
                    .all(|(j, part)| lower[i + j] == *part)
        });
        if let Some(i) = found {
            let folder = i + pattern.len();
            if !launchers.contains(&lower[folder].as_str()) {
                return Some((index, parts[folder].clone()));
            }
        }
    }
    None
}

fn store_game(path: &Path) -> Option<String> {
    let (store, folder) = store_folder(path)?;
    let official = match store {
        0 => steam_name(path, &folder),
        1 => epic_name(path),
        _ => None,
    };
    Some(official.unwrap_or(folder))
}

/// Nombre oficial en Steam, leído de `steamapps\appmanifest_*.acf`.
fn steam_name(path: &Path, folder: &str) -> Option<String> {
    let steamapps = path.ancestors().find(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
    })?;
    for entry in std::fs::read_dir(steamapps).ok()?.flatten() {
        let file = entry.path();
        if !file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("acf"))
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let quoted: Vec<&str> = line.split('"').collect();
                // "key"  "value" → ["", key, sep, value, ""]
                (quoted.len() >= 4 && quoted[1].eq_ignore_ascii_case(key))
                    .then(|| quoted[3].to_owned())
            })
        };
        if value("installdir").is_some_and(|dir| dir.eq_ignore_ascii_case(folder)) {
            return value("name").filter(|n| !n.trim().is_empty());
        }
    }
    None
}

/// Nombre oficial en Epic, leído de los manifiestos del launcher.
fn epic_name(path: &Path) -> Option<String> {
    let data = std::env::var_os("ProgramData")?;
    let manifests = Path::new(&data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
    let exe = path.to_string_lossy().to_lowercase();
    for entry in std::fs::read_dir(manifests).ok()?.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(item) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let location = item["InstallLocation"].as_str().unwrap_or_default();
        let name = item["DisplayName"].as_str().unwrap_or_default();
        if !location.is_empty()
            && !name.trim().is_empty()
            && exe.starts_with(&location.to_lowercase())
        {
            return Some(name.trim().to_owned());
        }
    }
    None
}

/// Windows guarda los juegos que reconoce en `GameConfigStore`.
fn windows_knows_game(path: &Path) -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let Ok(children) =
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"System\GameConfigStore\Children")
    else {
        return false;
    };
    let exe = path.to_string_lossy();
    children
        .enum_keys()
        .flatten()
        .filter_map(|name| children.open_subkey(name).ok())
        .filter_map(|key| key.get_value::<String, _>("MatchedExeFullPath").ok())
        .any(|known| known.eq_ignore_ascii_case(&exe))
}

/// Nombre del producto en las propiedades del ejecutable, si dice algo útil.
fn product_name(path: &Path) -> Option<String> {
    file_product(path).filter(|name| useful_product(name))
}

/// El nombre del producto tal como lo escribió quien hizo el programa.
fn file_product(path: &Path) -> Option<String> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        },
        core::{HSTRING, PCWSTR, w},
    };
    if !path.is_absolute() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let file = PCWSTR(wide.as_ptr());
    let size = unsafe { GetFileVersionInfoSizeW(file, None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(file, None, size, data.as_mut_ptr().cast()) }.ok()?;
    let mut pointer: *mut c_void = std::ptr::null_mut();
    let mut length = 0u32;
    let found = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            w!("\\VarFileInfo\\Translation"),
            &mut pointer,
            &mut length,
        )
    };
    if !found.as_bool() || length < 4 || pointer.is_null() {
        return None;
    }
    let (language, page) = unsafe {
        let pair = pointer as *const u16;
        (*pair, *pair.add(1))
    };
    let key = HSTRING::from(format!(
        "\\StringFileInfo\\{language:04x}{page:04x}\\ProductName"
    ));
    let found = unsafe { VerQueryValueW(data.as_ptr().cast(), &key, &mut pointer, &mut length) };
    if !found.as_bool() || length == 0 || pointer.is_null() {
        return None;
    }
    let text = unsafe { std::slice::from_raw_parts(pointer as *const u16, length as usize) };
    let name = String::from_utf16_lossy(text);
    let name = name.trim_end_matches('\0').trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Descarta nombres de motores o del sistema: "UnrealGame", "Java(TM) Platform SE".
fn useful_product(name: &str) -> bool {
    let lower = name.to_lowercase();
    !name.is_empty()
        && name.chars().count() <= 40
        && ![
            "unreal",
            "unity",
            "java",
            "microsoft",
            "windows",
            "launcher",
            "bootstrap",
        ]
        .iter()
        .any(|word| lower.contains(word))
}

fn known_game(stem: &str) -> Option<&'static str> {
    // FiveM cambia el ejecutable con cada versión: FiveM_b3095_GTAProcess.
    if stem.starts_with("fivem") && stem != "fivem_launcher" {
        return Some("FiveM");
    }
    GAMES
        .iter()
        .find(|(exe, _)| *exe == stem)
        .map(|(_, name)| *name)
}

/// "Minecraft 1.21 - Multijugador" → "Minecraft 1.21".
fn clean_title(title: &str) -> String {
    let title = title.trim();
    let first = [" - ", " — ", " | "]
        .iter()
        .fold(title, |text, separator| {
            text.split(separator).next().unwrap_or(text)
        })
        .trim();
    if first.chars().count() > 40 {
        String::new()
    } else {
        first.to_owned()
    }
}

/// "eldenring" → "Eldenring", "hollow_knight" → "Hollow knight".
fn pretty(stem: &str) -> String {
    let words = stem
        .trim_end_matches("-win64-shipping")
        .trim_end_matches("_x64")
        .replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn process_path(hwnd: HWND) -> Option<String> {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut id)) };
    if id == 0 {
        return None;
    }
    // Basta con el permiso limitado: también funciona con juegos protegidos por anticheat.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    unsafe {
        let _ = CloseHandle(process);
    }
    result.ok()?;
    Some(String::from_utf16_lossy(&buffer[..size as usize]))
}

fn title(hwnd: HWND) -> String {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

fn fullscreen(hwnd: HWND) -> bool {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }
    let screen = info.rcMonitor;
    rect.left <= screen.left
        && rect.top <= screen.top
        && rect.right >= screen.right
        && rect.bottom >= screen.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(process: &str, title: &str, fullscreen: bool) -> Window {
        Window {
            process: process.into(),
            title: title.into(),
            fullscreen,
        }
    }

    #[test]
    fn juegos_conocidos_y_programas_de_escritorio() {
        let w = window(
            "FiveM_b3095_GTAProcess.exe",
            "FiveM® by Cfx.re - Servidor",
            true,
        );
        assert_eq!(classify(Some(&w), false), "FiveM");
        let w = window(
            "League of Legends.exe",
            "League of Legends (TM) Client",
            true,
        );
        assert_eq!(classify(Some(&w), false), "League of Legends");
        let w = window("Discord.exe", "Discord", true);
        assert_eq!(classify(Some(&w), false), "Escritorio");
        let w = window("chrome.exe", "Google - Google Chrome", false);
        assert_eq!(classify(Some(&w), true), "Escritorio");
        assert_eq!(classify(None, false), "Escritorio");
    }

    #[test]
    fn juegos_por_la_carpeta_de_su_tienda() {
        let folder = |path: &str| store_folder(Path::new(path)).map(|(_, name)| name);
        assert_eq!(
            folder(r"D:\SteamLibrary\steamapps\common\Hades\x64\Hades.exe").as_deref(),
            Some("Hades")
        );
        assert_eq!(
            folder(r"C:\Program Files\Epic Games\RocketLeague\Binaries\RocketLeague.exe")
                .as_deref(),
            Some("RocketLeague")
        );
        assert_eq!(
            folder(r"C:\Riot Games\VALORANT\live\VALORANT.exe").as_deref(),
            Some("VALORANT")
        );
        assert_eq!(
            folder(r"C:\XboxGames\Forza Horizon 5\Content\ForzaHorizon5.exe").as_deref(),
            Some("Forza Horizon 5")
        );
        assert_eq!(folder(r"C:\Games\GTA4\GTAIV.exe").as_deref(), Some("GTA4"));
        // Los launchers de las tiendas no son juegos.
        assert_eq!(
            folder(r"C:\Riot Games\Riot Client\RiotClientServices.exe"),
            None
        );
        assert_eq!(
            folder(r"C:\Program Files (x86)\Epic Games\Launcher\Portal\EpicGamesLauncher.exe"),
            None
        );
        assert_eq!(folder(r"C:\Program Files (x86)\Steam\steam.exe"), None);
        // Un juego de tienda va a su carpeta aunque esté en ventana.
        let w = window(r"C:\Games\GTA4\GTAIV.exe", "GTA IV", false);
        assert_eq!(classify(Some(&w), false), "GTA4");
    }

    #[test]
    fn nombres_de_producto_genericos() {
        assert!(useful_product("VALORANT"));
        assert!(!useful_product("UnrealGame"));
        assert!(!useful_product("Java(TM) Platform SE 8"));
        assert!(!useful_product(""));
    }

    #[test]
    fn juegos_abiertos_detras_de_otra_ventana() {
        // Un juego de tienda cuenta aunque esté detrás (Spotify encima de Deadlock).
        let w = window(
            r"D:\SteamLibrary\steamapps\common\Hades\x64\Hades.exe",
            "Hades",
            false,
        );
        assert_eq!(detect(&w, Seen::Behind).as_deref(), Some("Hades"));
        // Detrás, ocupar la pantalla no basta: puede ser una ventana maximizada.
        let w = window("HollowKnight.exe", "Hollow Knight", true);
        assert_eq!(detect(&w, Seen::Behind), None);
        let w = window("Spotify.exe", "Spotify", true);
        assert_eq!(detect(&w, Seen::Behind), None);
    }

    #[test]
    fn el_escritorio_no_es_un_programa() {
        assert_eq!(app_name(Path::new("explorer.exe")), None);
        assert_eq!(
            app_name(Path::new("Discord.exe")).as_deref(),
            Some("Discord")
        );
        assert_eq!(
            app_name(Path::new("mi_programa.exe")).as_deref(),
            Some("Mi programa")
        );
    }

    #[test]
    fn programas_desconocidos_segun_la_pantalla() {
        let w = window("HollowKnight.exe", "Hollow Knight", true);
        assert_eq!(classify(Some(&w), false), "Hollow Knight");
        let w = window("HollowKnight.exe", "Hollow Knight", false);
        assert_eq!(classify(Some(&w), false), "Escritorio");
        assert_eq!(classify(Some(&w), true), "Hollow Knight");
        let w = window("some_game-Win64-Shipping.exe", "", true);
        assert_eq!(classify(Some(&w), false), "Some game");
    }
}
