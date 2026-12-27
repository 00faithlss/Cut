//! Canal entre el proceso de fondo de Cut y su ventana: un mensaje JSON por línea.
//!
//! El proceso de fondo captura, escucha los atajos y vive en la bandeja.
//! La ventana principal y la Biblioteca tienen cada una su propio canal.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Write},
    os::windows::io::FromRawHandle,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation},
    System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle},
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

use crate::{
    controller::{Command, State},
    hotkey::Binding,
};

/// Argumento que abre la ventana de Cut conectada al proceso de fondo.
pub const WINDOW: &str = "--ventana";
/// Argumento que abre la Biblioteca en su propio proceso.
pub const LIBRARY: &str = "--biblioteca";
pub const SERVICE_PID: &str = "CUT_SERVICE_PID";

/// Abrir desde la bandeja conserva la página. Los enlaces de la Biblioteca
/// llevan al lugar indicado, incluso si Cut ya estaba abierto en otra pestaña.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Page {
    Current,
    Capture,
    Space,
}

/// Del proceso de fondo a la ventana.
#[derive(Serialize, Deserialize)]
pub enum ToWindow {
    State(Box<State>),
    CapturePressure(bool),
    /// Traer la ventana al frente: se pidió abrir Cut otra vez.
    Show(Page),
    /// La tecla elegida al cambiar un atajo.
    Captured(Binding),
    /// Cut se cierra: guardar lo pendiente y salir.
    Quit,
}

/// De la ventana al proceso de fondo.
#[derive(Serialize, Deserialize)]
pub enum ToService {
    Command(Command),
    /// Probar el micrófono como si se pulsara el atajo de voz.
    TalkPreview(bool),
    /// Juegos añadidos a mano, para reconocerlos al grabar.
    Games(Vec<String>),
    /// Abrir (o traer al frente) otra ventana de Cut.
    OpenMain(Page),
    OpenLibrary,
}

pub fn write<T: Serialize>(out: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()
}

/// Lo que la ventana conoce del proceso de fondo.
#[derive(Clone)]
pub struct Remote(Arc<Shared>);

static CAPTURE_PRESSURE: AtomicBool = AtomicBool::new(false);

pub fn capture_pressure() -> bool {
    CAPTURE_PRESSURE.load(Ordering::Relaxed)
}

struct Shared {
    out: Mutex<File>,
    state: Mutex<State>,
    /// Cuenta los estados recibidos: también cambia si solo cambió `talk`.
    revision: AtomicU64,
    captured: Mutex<Option<Binding>>,
    show: Mutex<Option<Page>>,
    quit: AtomicBool,
}

impl Remote {
    /// Toma la entrada y la salida estándar y espera el primer estado. Los procesos
    /// que abra la ventana (Cut Editor, por ejemplo) no heredan el canal: si lo
    /// hicieran, el proceso de fondo no se enteraría de que la ventana se cerró.
    pub fn connect() -> crate::replay::Result<Self> {
        let (input, output) = unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE)?;
            let output = GetStdHandle(STD_OUTPUT_HANDLE)?;
            if input.is_invalid() || output.is_invalid() || input.0.is_null() || output.0.is_null()
            {
                return Err(tr!(
                    "La ventana de Cut se abre desde Cut.",
                    "Cut's window opens from Cut."
                )
                .into());
            }
            for handle in [input, output] {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
            let _ = SetStdHandle(STD_INPUT_HANDLE, HANDLE::default());
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, HANDLE::default());
            (
                File::from_raw_handle(input.0 as _),
                File::from_raw_handle(output.0 as _),
            )
        };
        let mut input = BufReader::new(input);
        let mut line = String::new();
        let state = loop {
            line.clear();
            if input.read_line(&mut line)? == 0 {
                return Err(tr!(
                    "Cut se cerró antes de abrir la ventana.",
                    "Cut closed before opening the window."
                )
                .into());
            }
            if let ToWindow::State(state) = serde_json::from_str(&line)? {
                break *state;
            }
        };
        let shared = Arc::new(Shared {
            out: Mutex::new(output),
            state: Mutex::new(state),
            revision: AtomicU64::new(1),
            captured: Mutex::new(None),
            show: Mutex::new(None),
            quit: AtomicBool::new(false),
        });
        let reader = shared.clone();
        std::thread::spawn(move || {
            loop {
                line.clear();
                match input.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                match serde_json::from_str(&line) {
                    Ok(ToWindow::State(state)) => {
                        *reader.state.lock().unwrap() = *state;
                        reader.revision.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(ToWindow::CapturePressure(busy)) => {
                        CAPTURE_PRESSURE.store(busy, Ordering::Relaxed);
                    }
                    Ok(ToWindow::Show(page)) => *reader.show.lock().unwrap() = Some(page),
                    Ok(ToWindow::Captured(binding)) => {
                        *reader.captured.lock().unwrap() = Some(binding);
                    }
                    Ok(ToWindow::Quit) => break,
                    Err(error) => {
                        crate::log_warn!("Mensaje inválido del proceso de fondo: {error}")
                    }
                }
            }
            reader.quit.store(true, Ordering::SeqCst);
        });
        Ok(Self(shared))
    }

    fn post(&self, message: ToService) {
        // Solo la ventana que recibió el clic puede ceder el foco al proceso
        // de fondo para que este lo pase a la ventana que va a mostrar.
        if matches!(message, ToService::OpenLibrary | ToService::OpenMain(_))
            && let Ok(value) = std::env::var(SERVICE_PID)
            && let Ok(pid) = value.parse::<u32>()
            && pid != 0
            && pid != u32::MAX
        {
            unsafe {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
        let _ = write(&mut *self.0.out.lock().unwrap(), &message);
    }

    pub fn send(&self, command: Command) {
        self.post(ToService::Command(command));
    }

    pub fn notice(&self, message: impl Into<String>) {
        self.send(Command::Notice(message.into()));
    }

    /// Cambia cada vez que llega un estado nuevo; leerlo no copia nada.
    pub fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> State {
        let shared = self.0.state.lock().unwrap();
        let mut state = shared.clone();
        state.revision = self.revision();
        state
    }

    pub fn take_captured(&self) -> Option<Binding> {
        self.0.captured.lock().unwrap().take()
    }

    pub fn talk_preview(&self, open: bool) {
        self.post(ToService::TalkPreview(open));
    }

    pub fn games(&self, games: &[String]) {
        self.post(ToService::Games(games.to_vec()));
    }

    pub fn open_main(&self, page: Page) {
        self.post(ToService::OpenMain(page));
    }

    pub fn open_library(&self) {
        self.post(ToService::OpenLibrary);
    }

    /// Se pidió traer la ventana al frente.
    pub fn take_show(&self) -> Option<Page> {
        self.0.show.lock().unwrap().take()
    }

    /// El proceso de fondo pidió cerrar la ventana o ya no está.
    pub fn quit(&self) -> bool {
        self.0.quit.load(Ordering::SeqCst)
    }
}
