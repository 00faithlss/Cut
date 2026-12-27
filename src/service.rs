//! El proceso de fondo de Cut: captura, atajos y bandeja, sin interfaz gráfica.
//!
//! La ventana (Captura, Clips y Ajustes) y la Biblioteca son otros dos procesos que se
//! abren desde la bandeja y se cierran del todo al cerrarlos. Mientras no están
//! abiertos, Cut no carga fuentes, texturas ni miniaturas: solo lo necesario para
//! guardar clips.
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use windows::Win32::{
    System::Threading::{CREATE_NO_WINDOW, GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
        PeekMessageW, PostThreadMessageW, QS_ALLINPUT, TranslateMessage, WM_NULL,
    },
};

use crate::{
    controller::{Command as C, Controller, State},
    link::{self, Page, ToService, ToWindow},
    native_ui::{preferences::Preferences, recorder, tray},
};

/// Argumento del inicio con Windows: Cut arranca en la bandeja sin abrir la ventana.
pub const BACKGROUND: &str = "--segundo-plano";

static WINDOW_OPEN: AtomicBool = AtomicBool::new(false);
/// Una ventana pidió abrir la otra; lo atiende el bucle principal.
static WANT_MAIN: Mutex<Option<Page>> = Mutex::new(None);
static WANT_LIBRARY: AtomicBool = AtomicBool::new(false);
static LIBRARY_OPEN: AtomicBool = AtomicBool::new(false);

pub fn library_open() -> bool {
    LIBRARY_OPEN.load(Ordering::SeqCst)
}

/// La ventana de Cut está abierta (aunque esté minimizada).
pub fn window_open() -> bool {
    WINDOW_OPEN.load(Ordering::SeqCst)
}

pub fn run(background: bool) -> crate::replay::Result<()> {
    // Cut 0.2.x dejó aquí su mezclador sin escribir `seen_version`: si el archivo
    // existe antes de esta ejecución, es una actualización y no una instalación nueva.
    let returning = crate::mixer_cache::MixerCache::path().exists();
    let validation = std::env::var_os("CUT_NATIVE_VALIDATION").is_some();
    let instance = if validation {
        None
    } else {
        let Some(instance) = crate::instance::Instance::open(!background)? else {
            crate::logs::already_open();
            return Ok(());
        };
        crate::logs::check_previous();
        crate::controller::refresh_startup();
        Some(instance)
    };
    let controller = Controller::new();
    let mut tray = if validation {
        None
    } else {
        match tray::create() {
            Ok(icon) => Some(icon),
            Err(error) => {
                controller.send(C::Error(trf!(
                    "No se pudo crear la bandeja: {error}",
                    "Couldn't create the tray icon: {error}"
                )));
                None
            }
        }
    };
    let mut window = Window::new(Target::Main, returning, tray.is_some());
    let mut library = Window::new(Target::Library, returning, tray.is_some());
    if background && tray.is_some() {
        // Sin ventana no hace falta seguir los dispositivos ni los medidores.
        controller.send(C::Visible(false));
    } else {
        window.open(&controller, Page::Current);
    }
    let mut indicator = Indicator::default();
    let mut state = controller.snapshot();
    let mut msg = MSG::default();
    loop {
        unsafe {
            MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let asked = tray::poll(&controller);
        let page = WANT_MAIN.lock().unwrap().take();
        if asked.window
            || page.is_some()
            || instance
                .as_ref()
                .is_some_and(|instance| instance.take_open_request())
        {
            window.open(&controller, page.unwrap_or(Page::Current));
        }
        if asked.library || WANT_LIBRARY.swap(false, Ordering::SeqCst) {
            library.open(&controller, Page::Current);
        }
        library.check(&controller);
        if controller.revision(false) != state.shared_revision {
            state = controller.snapshot();
            if let Some(tray) = &mut tray {
                tray.sync(&state);
            }
        }
        if asked.editor {
            let light = Preferences::load().is_light();
            if let Err(error) = crate::native_ui::editor::launch(light, &state.directory) {
                controller.send(C::Notice(error.to_string()));
            }
        }
        // Sin bandeja, cerrar la ventana es salir de Cut.
        if window.check(&controller) && tray.is_none() {
            controller.send(C::Exit);
        }
        indicator.sync(&state);
        if state.exit_ready {
            indicator.stop();
            window.close();
            library.close();
            crate::telemetry::flush();
            crate::logs::closed();
            crate::logs::flush();
            break;
        }
    }
    drop(tray);
    drop(instance);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Main,
    Library,
}

/// Una ventana de Cut en su propio proceso, mientras está abierta.
struct Window {
    target: Target,
    child: Option<Child>,
    tx: Option<mpsc::Sender<ToWindow>>,
    opened: Instant,
    returning: bool,
    tray: bool,
}

impl Window {
    fn new(target: Target, returning: bool, tray: bool) -> Self {
        Self {
            target,
            child: None,
            tx: None,
            opened: Instant::now(),
            returning,
            tray,
        }
    }

    fn main(&self) -> bool {
        self.target == Target::Main
    }

    fn name(&self) -> &'static str {
        match self.target {
            Target::Main => "la ventana",
            Target::Library => "la Biblioteca",
        }
    }

    /// Deja en el registro que se cerró, cuánto estuvo abierta y si fue por un fallo.
    fn note_closed(&self, status: Option<std::process::ExitStatus>) {
        crate::telemetry::window(!self.main(), 0);
        let open = crate::telemetry::duration(self.opened.elapsed().as_secs_f64());
        match status {
            Some(status) if !status.success() => crate::log_error!(
                "Se cerró {} por un fallo ({status}) tras {open} abierta.",
                self.name()
            ),
            _ => crate::log_info!("Se cerró {} tras {open} abierta.", self.name()),
        }
    }

    fn open(&mut self, controller: &Controller, page: Page) {
        self.check(controller);
        if let (Some(child), Some(tx)) = (&self.child, &self.tx) {
            unsafe {
                let _ = AllowSetForegroundWindow(child.id());
            }
            let _ = tx.send(ToWindow::Show(page));
            return;
        }
        let spawned = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .env(link::SERVICE_PID, std::process::id().to_string())
                .arg(match self.target {
                    Target::Main => link::WINDOW,
                    Target::Library => link::LIBRARY,
                })
                .arg(if self.returning { "1" } else { "0" })
                .arg(if self.tray { "1" } else { "0" })
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        });
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                crate::log_error!("No se pudo abrir {}: {error}", self.name());
                controller.send(C::Notice(trf!(
                    "No se pudo abrir la ventana: {error}",
                    "Couldn't open the window: {error}"
                )));
                return;
            }
        };
        unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        }
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return;
        };
        let (tx, rx) = mpsc::channel();
        let writer = controller.clone();
        let main = self.main();
        std::thread::spawn(move || feed(input, rx, &writer, main));
        let reader = controller.clone();
        let service_thread = unsafe { GetCurrentThreadId() };
        // Atender la apertura sin esperar al siguiente sondeo del servicio.
        let wake = move || unsafe {
            let _ = PostThreadMessageW(
                service_thread,
                WM_NULL,
                Default::default(),
                Default::default(),
            );
        };
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str(&line) {
                    Ok(ToService::Command(command)) => reader.send(command),
                    Ok(ToService::TalkPreview(open)) => crate::hotkey::set_talk_preview(open),
                    Ok(ToService::Games(games)) => crate::clip_folder::set_added(&games),
                    Ok(ToService::OpenMain(page)) => {
                        *WANT_MAIN.lock().unwrap() = Some(page);
                        wake();
                    }
                    Ok(ToService::OpenLibrary) => {
                        WANT_LIBRARY.store(true, Ordering::SeqCst);
                        wake();
                    }
                    Err(error) => crate::log_warn!("Mensaje inválido de la ventana: {error}"),
                }
            }
        });
        if self.main() {
            // Mientras la ventana está abierta, el motor sigue dispositivos y medidores.
            controller.send(C::Visible(true));
            WINDOW_OPEN.store(true, Ordering::SeqCst);
            if page != Page::Current {
                let _ = tx.send(ToWindow::Show(page));
            }
        } else {
            LIBRARY_OPEN.store(true, Ordering::SeqCst);
        }
        crate::log_info!("Se abrió {}.", self.name());
        crate::telemetry::window(!self.main(), child.id());
        self.opened = Instant::now();
        self.child = Some(child);
        self.tx = Some(tx);
    }

    /// Suelta la ventana si se cerró. Devuelve `true` en ese momento.
    fn check(&mut self, controller: &Controller) -> bool {
        let ended = match self.child.as_mut().map(Child::try_wait) {
            None | Some(Ok(None)) => None,
            Some(status) => Some(status.ok().flatten()),
        };
        let closed = ended.is_some();
        if let Some(status) = ended {
            self.note_closed(status);
            self.child = None;
            self.tx = None;
        }
        if closed && self.main() {
            WINDOW_OPEN.store(false, Ordering::SeqCst);
            // La ventana se cerró (o falló): nada queda a medio editar ni escuchando.
            crate::hotkey::set_talk_preview(false);
            controller.send(C::Editing(false));
            controller.send(C::MicPreview(false));
            controller.send(C::Visible(false));
        } else if closed {
            LIBRARY_OPEN.store(false, Ordering::SeqCst);
        }
        closed
    }

    /// Pide a la ventana que guarde lo pendiente y salga; la cierra si no responde.
    fn close(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(ToWindow::Quit);
        }
        let until = Instant::now() + Duration::from_secs(4);
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        if matches!(child.try_wait(), Ok(None)) {
            crate::log_warn!("No respondió {} al cerrar Cut: se terminó.", self.name());
        }
        let _ = child.kill();
        let _ = child.wait();
        self.note_closed(None);
        if self.main() {
            WINDOW_OPEN.store(false, Ordering::SeqCst);
        } else {
            LIBRARY_OPEN.store(false, Ordering::SeqCst);
        }
    }
}

/// Envía a la ventana el estado cada vez que cambia y los mensajes pedidos. Solo la
/// ventana principal cambia atajos: solo ella recibe la tecla elegida.
fn feed(mut input: ChildStdin, rx: mpsc::Receiver<ToWindow>, controller: &Controller, main: bool) {
    // Remote::connect espera el estado antes de atender los enlaces de la
    // Biblioteca. No perder un destino que llegó durante el arranque.
    let mut initial = controller.snapshot();
    initial.talk = main && crate::hotkey::talk_open();
    let mut sent = (
        if main {
            initial.revision
        } else {
            initial.shared_revision
        },
        initial.talk,
    );
    if link::write(&mut input, &ToWindow::State(Box::new(initial))).is_err() {
        return;
    }
    let mut pressure = false;
    loop {
        let current = crate::replay::under_pressure();
        if current != pressure {
            if link::write(&mut input, &ToWindow::CapturePressure(current)).is_err() {
                return;
            }
            pressure = current;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => {
                if link::write(&mut input, &message).is_err() {
                    return;
                }
                if matches!(message, ToWindow::Quit) {
                    return;
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if let Some(binding) = main.then(crate::hotkey::take_captured).flatten()
            && link::write(&mut input, &ToWindow::Captured(binding)).is_err()
        {
            return;
        }
        let now = (
            controller.revision(main),
            main && crate::hotkey::talk_open(),
        );
        if sent == now {
            continue;
        }
        let mut state: State = controller.snapshot();
        state.talk = now.1;
        if link::write(&mut input, &ToWindow::State(Box::new(state))).is_err() {
            return;
        }
        sent = now;
    }
}

/// El indicador de grabación sobre el juego: un proceso mínimo mientras se graba.
#[derive(Default)]
struct Indicator {
    child: Option<(Child, ChildStdin)>,
    /// Ya se decidió para esta grabación (abierto, desactivado o sin poder abrirse).
    decided: bool,
    shown: Option<u64>,
}

impl Indicator {
    fn sync(&mut self, state: &State) {
        let Some(recording) = state.recording else {
            self.stop();
            return;
        };
        if !self.decided {
            self.decided = true;
            if Preferences::load().record_overlay {
                self.child = Self::spawn(&state.profile);
            }
        }
        if let Some((_, input)) = &mut self.child
            && self.shown != Some(recording.seconds)
        {
            self.shown = Some(recording.seconds);
            if writeln!(input, "{}", recording.seconds)
                .and_then(|()| input.flush())
                .is_err()
            {
                self.stop_child();
            }
        }
    }

    fn spawn(profile: &crate::replay::Profile) -> Option<(Child, ChildStdin)> {
        let profile = serde_json::to_string(profile).ok()?;
        let mut child = Command::new(std::env::current_exe().ok()?)
            .arg(recorder::INDICATOR)
            .arg(profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .inspect_err(|error| {
                crate::log_warn!("No se pudo mostrar el indicador de grabación: {error}")
            })
            .ok()?;
        let input = child.stdin.take()?;
        Some((child, input))
    }

    fn stop_child(&mut self) {
        if let Some((mut child, input)) = self.child.take() {
            // Sin entrada, el indicador se cierra solo; si no, se termina.
            drop(input);
            let until = Instant::now() + Duration::from_millis(500);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop(&mut self) {
        self.stop_child();
        self.decided = false;
        self.shown = None;
    }
}
