use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GetForegroundWindow, IsIconic, IsWindowVisible, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
        SetForegroundWindow, SetWindowTextW, ShowWindow,
    },
};
pub fn active(hwnd: isize) -> bool {
    unsafe { GetForegroundWindow().0 as isize == hwnd }
}
pub fn visible(hwnd: isize) -> bool {
    unsafe { IsWindowVisible(HWND(hwnd as _)).as_bool() && !IsIconic(HWND(hwnd as _)).as_bool() }
}
pub fn hide(hwnd: isize) {
    unsafe {
        let _ = ShowWindow(HWND(hwnd as _), SW_HIDE);
    }
}
pub fn minimize(hwnd: isize) {
    unsafe {
        let _ = ShowWindow(HWND(hwnd as _), SW_MINIMIZE);
    }
}
/// El nombre de la ventana en la barra de tareas.
pub fn rename(hwnd: isize, title: &str) {
    unsafe {
        let _ = SetWindowTextW(HWND(hwnd as _), &windows::core::HSTRING::from(title));
    }
}
pub fn show(hwnd: isize) {
    unsafe {
        let hwnd = HWND(hwnd as _);
        let mode = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, mode);
        let _ = SetForegroundWindow(hwnd);
    }
}
/// Lo que muestra la bandeja.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Recording,
    Active,
    Waiting,
    /// Nadie usa el equipo.
    Resting,
    Paused,
    Starting,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    status: Status,
    /// Se graba sin juego: el menú ofrece volver a esperar.
    forced: bool,
    /// Para rehacer el menú al cambiar el idioma.
    english: bool,
}

pub struct Tray {
    icon: TrayIcon,
    look: Look,
    tooltip: String,
}

impl Tray {
    /// Lleva el estado del replay al icono, al texto y al menú; solo si algo cambió.
    pub fn sync(&mut self, state: &crate::controller::State) {
        let look = Look {
            status: if state.recording.is_some() {
                Status::Recording
            } else if state.paused {
                Status::Paused
            } else if state.waiting && state.away {
                Status::Resting
            } else if state.waiting {
                Status::Waiting
            } else if state.active {
                Status::Active
            } else {
                Status::Starting
            },
            forced: state.forced,
            english: crate::lang::english(),
        };
        let tooltip = match (look.status, &state.game) {
            (Status::Recording, _) => trf!(
                "Cut · Grabando {}",
                "Cut · Recording {}",
                crate::library::clock_long(state.recording.map_or(0, |r| r.seconds))
            ),
            (Status::Active, Some(game)) => trf!("Cut · Grabando {game}", "Cut · Recording {game}"),
            (Status::Active, None) => tr!("Cut · Captura activa", "Cut · Capture on").into(),
            (Status::Waiting, _) => {
                tr!("Cut · Esperando un juego", "Cut · Waiting for a game").into()
            }
            (Status::Resting, _) => {
                tr!("Cut · El replay descansa", "Cut · Replay is resting").into()
            }
            (Status::Paused, _) => tr!("Cut · Captura en pausa", "Cut · Capture paused").into(),
            (Status::Starting, _) => "Cut".into(),
        };
        if tooltip != self.tooltip {
            let _ = self.icon.set_tooltip(Some(&tooltip));
            self.tooltip = tooltip;
        }
        if look == self.look {
            return;
        }
        if let Ok(menu) = menu(look) {
            self.icon.set_menu(Some(Box::new(menu)));
        }
        if look.status != self.look.status
            && let Ok(icon) = icon(look.status)
        {
            let _ = self.icon.set_icon(Some(icon));
        }
        self.look = look;
    }
}

fn menu(look: Look) -> crate::replay::Result<Menu> {
    let menu = Menu::new();
    let waiting = look.status == Status::Waiting;
    let item = |id: &str, label: &str, on: bool| MenuItem::with_id(id, label, on, None);
    menu.append(&item(
        "save",
        if waiting {
            tr!(
                "Guardar clip (sin juego abierto)",
                "Save clip (no game open)"
            )
        } else {
            tr!("Guardar clip", "Save clip")
        },
        !waiting && look.status != Status::Resting,
    ))?;
    if look.status != Status::Paused {
        let label = if look.status == Status::Recording {
            tr!("Detener y guardar la grabación", "Stop and save recording")
        } else {
            tr!("Iniciar grabación manual", "Start manual recording")
        };
        menu.append(&item("record", label, true))?;
    }
    if waiting {
        menu.append(&item(
            "force",
            tr!("Grabar igual ahora", "Record anyway"),
            true,
        ))?;
    } else if look.forced {
        menu.append(&item(
            "unforce",
            tr!("Volver a esperar un juego", "Go back to waiting for a game"),
            true,
        ))?;
    }
    let pause = if look.status == Status::Paused {
        tr!("Reanudar captura", "Resume capture")
    } else {
        tr!("Pausar captura", "Pause capture")
    };
    menu.append_items(&[
        &item("capture", pause, true),
        &PredefinedMenuItem::separator(),
        &item("show", tr!("Abrir Cut", "Open Cut"), true),
        &item("library", tr!("Abrir Biblioteca", "Open Library"), true),
        &item("editor", tr!("Abrir Cut Editor", "Open Cut Editor"), true),
        &item("exit", tr!("Salir de Cut", "Quit Cut"), true),
    ])?;
    Ok(menu)
}

/// El icono de Cut con un punto que dice si graba o espera.
fn icon(status: Status) -> crate::replay::Result<Icon> {
    // cut.ico lleva una sola imagen: un PNG después de los 22 bytes de cabecera.
    const ICO: &[u8] = include_bytes!("../../scripts/installer/cut.ico");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&ICO[22..])).read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or(tr!("Icono inválido.", "Invalid icon."))?
    ];
    let info = reader.next_frame(&mut pixels)?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(tr!("Icono inválido.", "Invalid icon.").into());
    }
    pixels.truncate(info.buffer_size());
    let (dark, gray, accent) = ([10u8, 10, 10], [143u8, 143, 138], [255u8, 91, 20]);
    let (inner, ring) = match status {
        Status::Recording => ([242, 70, 59], dark),
        Status::Active => (accent, dark),
        Status::Waiting | Status::Resting => (dark, gray),
        Status::Paused | Status::Starting => {
            return Ok(Icon::from_rgba(pixels, info.width, info.height)?);
        }
    };
    let side = info.width.min(info.height) as f32;
    let radius = side * 0.21;
    let center = side - radius;
    for y in 0..info.height {
        for x in 0..info.width {
            let distance = (x as f32 + 0.5 - center).hypot(y as f32 + 0.5 - center);
            // Cobertura suave en el borde para que el punto no salga dentado.
            let cover = (radius - distance + 0.5).clamp(0., 1.);
            if cover == 0. {
                continue;
            }
            let fill = (radius * 0.6 - distance + 0.5).clamp(0., 1.);
            let at = ((y * info.width + x) * 4) as usize;
            for c in 0..3 {
                let dot = f32::from(inner[c]) * fill + f32::from(ring[c]) * (1. - fill);
                pixels[at + c] =
                    (dot * cover + f32::from(pixels[at + c]) * (1. - cover)).round() as u8;
            }
            pixels[at + 3] = pixels[at + 3].max((cover * 255.) as u8);
        }
    }
    Ok(Icon::from_rgba(pixels, info.width, info.height)?)
}

pub fn create() -> crate::replay::Result<Tray> {
    let look = Look {
        status: Status::Starting,
        forced: false,
        english: crate::lang::english(),
    };
    let icon = TrayIconBuilder::new()
        .with_tooltip("Cut")
        .with_menu(Box::new(menu(look)?))
        .with_icon(icon(look.status)?)
        .build()?;
    Ok(Tray {
        icon,
        look,
        tooltip: "Cut".into(),
    })
}
/// Lo que pidió el menú de la bandeja además de las órdenes a la captura.
#[derive(Default)]
pub struct Asked {
    pub window: bool,
    pub library: bool,
    pub editor: bool,
}

/// Atiende el menú de la bandeja.
pub fn poll(controller: &crate::controller::Controller) -> Asked {
    let mut asked = Asked::default();
    while let Ok(event) = MenuEvent::receiver().try_recv() {
        use crate::controller::Command as C;
        match event.id().as_ref() {
            "show" => asked.window = true,
            "library" => asked.library = true,
            "editor" => asked.editor = true,
            "capture" => controller.send(C::Toggle),
            "save" => controller.send(C::Save),
            "record" => controller.send(C::Record),
            "force" => controller.send(C::Force(true)),
            "unforce" => controller.send(C::Force(false)),
            "exit" => controller.send(C::Exit),
            _ => {}
        }
    }
    asked
}
