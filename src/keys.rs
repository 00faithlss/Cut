//! Las teclas y los botones del mouse que se pulsan al jugar, para mostrarlos sobre el clip.
//!
//! Se dibujan en la imagen al capturar, para que se vean en cualquier programa, o van aparte
//! dentro del MP4: entonces solo las muestra Cut y se pueden quitar después. Solo se miran las teclas de [`WATCHED`] y solo con el
//! juego delante: lo que se escribe en otras aplicaciones nunca se registra.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use win_native_media::CaptureTarget;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::{
        Input::KeyboardAndMouse::GetAsyncKeyState,
        WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, GetForegroundWindow},
    },
};

use crate::{
    audio::Clock,
    clip_folder::{self, Window},
    editor::overlay::Overlay,
    replay::Result,
};

/// Código de Windows de cada bit del estado. El orden queda escrito en los clips: solo se
/// puede agregar al final, y ya no quedan bits libres.
pub const WATCHED: [u8; 32] = [
    0x1b, b'1', b'2', b'3', b'4', b'5', // Esc y números
    0x09, b'Q', b'W', b'E', b'R', b'T', // Tab
    0x14, b'A', b'S', b'D', b'F', b'G', // Bloq Mayús
    0x10, b'Z', b'X', b'C', b'V', b'B', // Mayús
    0x11, 0x12, 0x20, // Ctrl, Alt y espacio
    0x01, 0x02, 0x04, 0x05, 0x06, // Mouse: izquierdo, derecho, central y laterales
];

/// El bit de una tecla de [`WATCHED`].
pub const fn bit(key: u8) -> u32 {
    let mut i = 0;
    while i < WATCHED.len() {
        if WATCHED[i] == key {
            return 1 << i;
        }
        i += 1;
    }
    0
}

/// Desde cuándo está pulsado cada conjunto de teclas, en segundos del clip.
pub type Presses = Vec<(f64, u32)>;

/// Lo pulsado en `time`.
pub fn at(presses: &[(f64, u32)], time: f64) -> u32 {
    let next = presses.partition_point(|press| press.0 <= time + 1e-4);
    next.checked_sub(1).map_or(0, |i| presses[i].1)
}

/// Qué se hace con las teclas de la partida.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Mode {
    #[default]
    Off,
    /// Aparte de la imagen, dentro del archivo.
    Apart,
    /// En la imagen, con esta forma y en este lugar.
    Painted(Overlay),
}

static MODE: Mutex<Mode> = Mutex::new(Mode::Off);

pub fn set_mode(mode: Mode) {
    *MODE.lock().unwrap() = mode;
}

/// Cómo se dibujan en la imagen, si se pidió así.
pub fn painted() -> Option<Overlay> {
    match *MODE.lock().unwrap() {
        Mode::Painted(overlay) => Some(overlay),
        _ => None,
    }
}

/// Lo pulsado ahora, para dibujarlo en cada fotograma sin esperar al historial. Vacío si
/// el juego no está delante.
#[derive(Default)]
pub struct Live(AtomicU64);

impl Live {
    const PLAYING: u64 = 1 << 32;

    fn set(&self, pressed: Option<u32>) {
        let state = pressed.map_or(0, |pressed| Self::PLAYING | u64::from(pressed));
        self.0.store(state, Ordering::Relaxed);
    }

    pub fn get(&self) -> Option<u32> {
        let state = self.0.load(Ordering::Relaxed);
        (state & Self::PLAYING != 0).then_some(state as u32)
    }
}

/// Cada cuánto se miran las teclas: más seguido que los fotogramas de un clip de 120 FPS.
const EVERY: Duration = Duration::from_millis(8);
/// Cada cuánto se vuelve a comprobar si la ventana de delante es un juego.
const RECHECK: Duration = Duration::from_secs(2);

/// Los cambios recientes, con el reloj de la captura.
#[derive(Default)]
pub struct History(VecDeque<(Duration, u32)>);

pub type Shared = Arc<Mutex<History>>;

impl History {
    fn push(&mut self, now: Duration, state: u32, retain: Duration) {
        if self.0.back().map_or(0, |last| last.1) != state {
            self.0.push_back((now, state));
        }
        // Queda el último cambio anterior al historial: dice cómo empieza.
        let oldest = now.saturating_sub(retain);
        while self.0.get(1).is_some_and(|next| next.0 <= oldest) {
            self.0.pop_front();
        }
    }

    /// Lo que pasó desde `origin`, empezando por lo que ya estaba pulsado.
    pub fn since(&self, origin: Duration) -> Record {
        let mut record = Record {
            origin,
            last: Duration::ZERO,
            events: Vec::new(),
        };
        record.pull(self);
        record
    }
}

/// Las pulsaciones de un clip que se está guardando.
pub struct Record {
    origin: Duration,
    last: Duration,
    events: Vec<(Duration, u32)>,
}

impl Record {
    /// Agrega lo nuevo; una grabación larga dura más que el historial.
    pub fn pull(&mut self, history: &History) {
        for &(time, state) in &history.0 {
            if time <= self.last {
                continue;
            }
            self.last = time;
            let at = time.saturating_sub(self.origin);
            match self.events.last_mut() {
                Some(last) if last.0 == at => last.1 = state,
                _ => self.events.push((at, state)),
            }
        }
    }

    /// Para el archivo; vacío si no se pulsó nada.
    pub fn presses(&self, length: Duration) -> Presses {
        let inside: Presses = self
            .events
            .iter()
            .take_while(|event| event.0 < length)
            .map(|event| (event.0.as_secs_f64(), event.1))
            .collect();
        if inside.iter().any(|press| press.1 != 0) {
            inside
        } else {
            Vec::new()
        }
    }
}

const VERSION: u8 = 1;

/// Milisegundo y teclas de cada cambio, de 4 bytes cada uno.
pub fn encode(presses: &[(f64, u32)]) -> Vec<u8> {
    let mut bytes = vec![VERSION];
    for &(time, state) in presses {
        bytes.extend(((time * 1000.).round() as u32).to_be_bytes());
        bytes.extend(state.to_be_bytes());
    }
    bytes
}

pub fn decode(bytes: &[u8]) -> Presses {
    let Some((&VERSION, events)) = bytes.split_first() else {
        return Vec::new();
    };
    let number = |bytes: &[u8]| bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b));
    let presses: Presses = events
        .as_chunks::<8>()
        .0
        .iter()
        .map(|event| (f64::from(number(&event[..4])) / 1000., number(&event[4..])))
        .collect();
    // Un archivo dañado no debe mostrar teclas en cualquier momento.
    if presses.is_sorted_by_key(|press| press.0) {
        presses
    } else {
        Vec::new()
    }
}

/// Mira las teclas mientras dure la captura.
pub fn watch(
    target: CaptureTarget,
    clock: Arc<Clock>,
    stop: Arc<AtomicBool>,
    retain: Duration,
    live: Arc<Live>,
) -> Result<Shared> {
    let shared = Shared::default();
    let history = shared.clone();
    thread::Builder::new()
        .name("cut-keys".into())
        .spawn(move || {
            let mut front = Front::default();
            while !stop.load(Ordering::Relaxed) {
                let mode = *MODE.lock().unwrap();
                let state = (mode != Mode::Off && front.playing(&target)).then(pressed);
                let painted = matches!(mode, Mode::Painted(_));
                live.set(state.filter(|_| painted));
                if let Ok(now) = clock.now() {
                    let mut history = history.lock().unwrap();
                    if painted {
                        // Ya están en la imagen: aparte se verían dos veces.
                        history.0.clear();
                    } else {
                        history.push(now, state.unwrap_or(0), retain);
                    }
                }
                thread::sleep(if mode != Mode::Off {
                    EVERY
                } else {
                    Duration::from_millis(250)
                });
            }
        })?;
    Ok(shared)
}

fn pressed() -> u32 {
    WATCHED
        .iter()
        .enumerate()
        .filter(|(_, key)| unsafe { GetAsyncKeyState(i32::from(**key)) } < 0)
        .fold(0, |state, (i, _)| state | 1 << i)
}

/// La ventana de delante y si es el juego que se está grabando.
#[derive(Default)]
struct Front {
    window: isize,
    checked: Option<Instant>,
    game: bool,
}

impl Front {
    fn playing(&mut self, target: &CaptureTarget) -> bool {
        let window = unsafe { GetForegroundWindow() };
        let handle = window.0 as isize;
        let known = handle == self.window && self.checked.is_some_and(|at| at.elapsed() < RECHECK);
        if !known {
            self.window = handle;
            self.checked = Some(Instant::now());
            self.game = handle != 0 && recorded_game(window, target);
        }
        self.game
    }
}

fn recorded_game(window: HWND, target: &CaptureTarget) -> bool {
    let root = |window: HWND| unsafe { GetAncestor(window, GA_ROOTOWNER) };
    let (recorded, captured) = match target {
        CaptureTarget::Window(handle) => (root(window) == root(HWND(*handle as *mut _)), true),
        CaptureTarget::Monitor(index) => {
            let shown = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
            let monitor = crate::screenshot::monitor(*index).ok();
            (monitor == Some(shown), false)
        }
    };
    let window = || Window::of(window.0 as isize);
    recorded && !clip_folder::DESKTOP.is(&clip_folder::classify(window().as_ref(), captured))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = bit(b'W');
    const CLICK: u32 = bit(0x01);

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn lo_pulsado_ahora_distingue_nada_pulsado_de_fuera_del_juego() {
        let live = Live::default();
        assert_eq!(live.get(), None);
        live.set(Some(0));
        assert_eq!(live.get(), Some(0));
        live.set(Some(W | 1 << 31));
        assert_eq!(live.get(), Some(W | 1 << 31));
        live.set(None);
        assert_eq!(live.get(), None);
    }

    #[test]
    fn cada_tecla_tiene_su_propio_bit() {
        let all = WATCHED.iter().fold(0u32, |all, key| {
            assert_eq!(all & bit(*key), 0);
            all | bit(*key)
        });
        assert_eq!(all, u32::MAX);
        assert_eq!(bit(b'P'), 0);
    }

    #[test]
    fn el_clip_empieza_con_lo_que_ya_estaba_pulsado() {
        let mut history = History::default();
        for (time, state) in [
            (1000, W),
            (1008, W),
            (3000, W | CLICK),
            (3100, W),
            (9000, 0),
        ] {
            history.push(ms(time), state, ms(60_000));
        }
        let presses = history.since(ms(2000)).presses(ms(5000));
        assert_eq!(presses, [(0., W), (1., W | CLICK), (1.1, W)]);
        assert_eq!(at(&presses, 0.5), W);
        assert_eq!(at(&presses, 1.05), W | CLICK);
        assert_eq!(at(&presses, 4.), W);
        assert_eq!(at(&[], 4.), 0);
        // Sin ninguna tecla no hay nada que guardar.
        assert!(history.since(ms(9500)).presses(ms(5000)).is_empty());
    }

    #[test]
    fn el_historial_olvida_lo_viejo_y_la_grabacion_lo_conserva() {
        let mut history = History::default();
        history.push(ms(500), W, ms(1000));
        let mut record = history.since(ms(600));
        for second in 1..100 {
            history.push(
                ms(second * 1000),
                if second % 2 == 0 { W } else { 0 },
                ms(1000),
            );
            assert!(history.0.len() <= 3);
            record.pull(&history);
        }
        let presses = record.presses(ms(200_000));
        assert_eq!(presses.len(), 100);
        assert_eq!(presses[0], (0., W));
        assert_eq!(presses[99], (98.4, 0));
    }

    #[test]
    fn las_pulsaciones_vuelven_iguales_y_lo_danado_se_ignora() {
        let presses = vec![(0., W), (1.25, W | CLICK), (7200.008, 0)];
        assert_eq!(decode(&encode(&presses)), presses);
        assert!(decode(&[]).is_empty());
        assert!(decode(&[9, 1, 2, 3]).is_empty());
        assert!(decode(&encode(&[(5., W), (1., 0)])).is_empty());
    }
}
