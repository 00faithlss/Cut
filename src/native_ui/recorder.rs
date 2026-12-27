//! Grabación manual: su tarjeta en Captura y el indicador sobre el juego.
use super::{
    Studio,
    theme::{self, Theme, hex, hexa, px},
    widgets::{card, ghost, h2, icon, kbd, mono_text},
};
use crate::{controller::Command as C, library};
use gpui::{prelude::*, *};
use raw_window_handle::HasWindowHandle;
use std::{cell::Cell, rc::Rc, time::Duration};
use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
            LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW,
            SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos,
            WDA_EXCLUDEFROMCAPTURE, WM_PAINT, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

/// Separación del indicador con la esquina de la pantalla, en píxeles.
const MARGIN: i32 = 14;
/// Tamaño del indicador sin escala: cabe "10:00:00".
const SIZE: (f32, f32) = (112., 28.);

impl Studio {
    pub(super) fn record_card(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let key = self.prefs.record_key.map(|key| key.label());
        let recording = self.state.recording;
        let mut edge = th.record();
        edge.a = 0.35;
        let button_key = |d: Stateful<Div>, on_accent: bool| match &key {
            Some(key) => d.pr(px(10.)).child(kbd(th, key.clone(), on_accent)),
            None => d.pr(px(18.)),
        };
        let body = match recording {
            None => div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .mt(px(18.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .text_size(px(13.))
                        .line_height(relative(1.6))
                        .text_color(th.secondary)
                        .child(tr!("Graba desde ahora hasta que la detengas. Sirve para partidas completas o tutoriales.", "Records from now until you stop it. Great for full matches or tutorials.")),
                )
                .child(button_key(
                    ghost(th, "record-start")
                        .gap(px(12.))
                        .h(px(48.))
                        .pl(px(16.))
                        .rounded(px(15.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().size(px(12.)).rounded_full().bg(th.record()))
                        .child(tr!("Iniciar grabación", "Start recording"))
                        .on_click(cx.listener(|this, _, _, _| this.controller.send(C::Record))),
                    false,
                )),
            Some(now) => {
                let red = hex(0xD7322A);
                let red_hover = hex(0xC92B23);
                let p = &self.state.profile;
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap(px(16.))
                    .mt(px(18.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(th.record())
                                    .child(
                                        div()
                                            .size(px(10.))
                                            .rounded_full()
                                            .bg(th.record())
                                            .with_animation(
                                                "record-pulse",
                                                Animation::new(Duration::from_millis(1600))
                                                    .repeat(),
                                                |el, t| {
                                                    let wave = (t * std::f32::consts::TAU).cos();
                                                    el.opacity(0.775 + 0.225 * wave)
                                                },
                                            ),
                                    )
                                    .child(tr!("Grabando", "Recording")),
                            )
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(48.))
                                    .line_height(relative(0.95))
                                    .whitespace_nowrap()
                                    .child(library::clock_long(now.seconds)),
                            )
                            .child(mono_text(
                                format!(
                                    "≈ {} · {}p · {} FPS",
                                    library::size(now.bytes),
                                    p.height,
                                    p.fps
                                ),
                                12.,
                                th.muted,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                ghost(th, "record-discard")
                                    .h(px(48.))
                                    .px(px(16.))
                                    .rounded(px(15.))
                                    .text_size(px(13.))
                                    .child(tr!("Descartar", "Discard"))
                                    .on_click(cx.listener(|this, _, _, _| {
                                        this.controller.send(C::RecordDiscard);
                                    })),
                            )
                            .child(button_key(
                                div()
                                    .id("record-stop")
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .h(px(48.))
                                    .pl(px(16.))
                                    .rounded(px(15.))
                                    .bg(red)
                                    .hover(move |s| s.bg(red_hover))
                                    .cursor_pointer()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hex(0xFFFFFF))
                                    .whitespace_nowrap()
                                    .child(div().size(px(12.)).rounded(px(3.)).bg(hex(0xFFFFFF)))
                                    .child(tr!("Detener y guardar", "Stop and save"))
                                    .on_click(
                                        cx.listener(|this, _, _, _| {
                                            this.controller.send(C::Record);
                                        }),
                                    ),
                                true,
                            )),
                    )
            }
        };
        let done = self.state.recorded.clone();
        card(th)
            .flex_none()
            .py(px(24.))
            .px(px(28.))
            .when(recording.is_some(), |d| d.border_color(edge))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(h2(tr!("Grabación manual", "Manual recording")))
                    .child(div().text_size(px(12.)).text_color(th.muted).child(tr!(
                        "El replay sigue funcionando.",
                        "The replay keeps running."
                    ))),
            )
            .child(body)
            .when(!done.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .mt(px(16.))
                        .text_size(px(12.))
                        .line_height(relative(1.5))
                        .text_color(th.body())
                        .child(
                            div()
                                .flex_none()
                                .pt(px(2.))
                                .child(icon("check", 14., th.accent)),
                        )
                        .child(div().flex_1().min_w(px(0.)).child(done)),
                )
            })
    }
}

/// Argumento del proceso del indicador de grabación.
pub const INDICATOR: &str = "--indicador";

/// El indicador como proceso propio: el proceso de fondo lo abre al empezar una
/// grabación manual, le envía los segundos (uno por línea) y lo cierra al terminar.
/// Así Cut no necesita la interfaz gráfica cargada solo para este rótulo.
pub fn run_indicator(profile: &str) -> crate::replay::Result<()> {
    use std::{
        io::BufRead,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };
    let profile: crate::replay::Profile = serde_json::from_str(profile)?;
    let seconds = Arc::new(AtomicU64::new(0));
    let open = Arc::new(AtomicBool::new(true));
    let (reading, alive) = (seconds.clone(), open.clone());
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(value) = line.trim().parse() {
                reading.store(value, Ordering::Relaxed);
            }
        }
        alive.store(false, Ordering::Relaxed);
    });
    Application::new()
        .with_assets(super::assets::Assets)
        .run(move |cx: &mut App| {
            super::fonts::register(cx);
            let overlay = Overlay::open(seconds.load(Ordering::Relaxed), &profile, cx);
            if overlay.window.is_none() {
                crate::log_warn!("No se pudo mostrar el indicador de grabación.");
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let shown = overlay.seconds.clone();
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    if !open.load(Ordering::Relaxed) {
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                    shown.set(seconds.load(Ordering::Relaxed));
                }
            })
            .detach();
        });
    Ok(())
}

/// Ventana pequeña sobre el juego. No recibe el mouse ni el foco y Windows la deja
/// fuera de las capturas. Sin ventana si Windows no permite ocultarla del video.
struct Overlay {
    window: Option<WindowHandle<Badge>>,
    seconds: Rc<Cell<u64>>,
}

struct Badge {
    seconds: u64,
}

impl Render for Badge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().justify_end().size_full().child(
            div()
                .flex()
                .items_center()
                .gap(gpui::px(8.))
                .h(gpui::px(28.))
                .pl(gpui::px(10.))
                .pr(gpui::px(11.))
                .rounded(gpui::px(9.))
                .bg(hexa(0x080808, 0.78))
                .border_1()
                .border_color(hexa(0xFAFAF7, 0.12))
                .font_family(theme::mono())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(gpui::px(12.))
                .text_color(hex(0xF2F2EF))
                .whitespace_nowrap()
                // Sin parpadeo: cada cuadro animado le costaría trabajo al juego.
                .child(div().size(gpui::px(8.)).rounded_full().bg(hex(0xF2463B)))
                .child(library::clock_long(self.seconds)),
        )
    }
}

impl Overlay {
    fn open(seconds: u64, profile: &crate::replay::Profile, cx: &mut App) -> Self {
        let screen = screen(profile);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(gpui::px(0.), gpui::px(0.)),
                size(gpui::px(SIZE.0), gpui::px(SIZE.1)),
            ))),
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let shown = Rc::new(Cell::new(seconds));
        let Some(screen) = screen else {
            return Self {
                window: None,
                seconds: shown,
            };
        };
        let mut hwnd = 0isize;
        let window = cx
            .open_window(options, |window, cx| {
                if let Ok(handle) = window.window_handle()
                    && let raw_window_handle::RawWindowHandle::Win32(handle) = handle.as_raw()
                {
                    hwnd = handle.hwnd.get();
                }
                cx.new(|_| Badge { seconds })
            })
            .ok();
        if let Some(window) = window {
            let seconds = shown.clone();
            // Todo lo que cambia la ventana va fuera de una actualización de GPUI: si no,
            // no se entera del tamaño nuevo ni puede pintar.
            cx.spawn(async move |cx| {
                let hwnd = HWND(hwnd as *mut _);
                let mut placed = false;
                let mut drawn = None;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(if placed { 200 } else { 10 }))
                        .await;
                    let now = seconds.get();
                    let changed = drawn != Some(now);
                    let alive = window.update(cx, |badge, _, cx| {
                        if changed {
                            badge.seconds = now;
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                    if !placed {
                        placed = place(hwnd, screen);
                        if !placed {
                            crate::log_warn!("Windows no permite ocultar el indicador del video.");
                            let _ = window.update(cx, |_, window, _| window.remove_window());
                            break;
                        }
                    }
                    if changed {
                        drawn = Some(now);
                        // Windows no pide pintar esta ventana mientras la principal se anima
                        // sin parar: el mensaje se envía aquí.
                        unsafe { SendMessageW(hwnd, WM_PAINT, None, None) };
                    }
                }
            })
            .detach();
        }
        Self {
            window,
            seconds: shown,
        }
    }
}

/// La pantalla que se graba o donde está la ventana que se graba.
fn screen(profile: &crate::replay::Profile) -> Option<RECT> {
    let monitor = if profile.monitor {
        let index: usize = profile.id.parse().ok()?;
        HMONITOR(
            windows_capture::monitor::Monitor::enumerate()
                .ok()?
                .get(index)?
                .as_raw_hmonitor(),
        )
    } else {
        let window: isize = profile.id.parse().ok()?;
        unsafe { MonitorFromWindow(HWND(window as *mut _), MONITOR_DEFAULTTOPRIMARY) }
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcMonitor)
}

/// Esquina superior derecha, encima de todo y fuera de la grabación.
fn place(hwnd: HWND, screen: RECT) -> bool {
    unsafe {
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
            return false;
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, WS_POPUP.0 as isize);
        let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE)
            | (WS_EX_TRANSPARENT
                | WS_EX_LAYERED
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST)
                .0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, extended);
        if SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).is_err() {
            return false;
        }
        // Dos pasadas: al cambiar de pantalla puede cambiar la escala, y GPUI descuenta
        // del interior el borde que tendría una ventana normal.
        let mut border = (0, 0);
        for flags in [SWP_NOACTIVATE, SWP_NOACTIVATE | SWP_SHOWWINDOW] {
            let scale = GetDpiForWindow(hwnd) as f32 / 96.;
            let (width, height) = (
                (SIZE.0 * scale) as i32 + border.0,
                (SIZE.1 * scale) as i32 + border.1,
            );
            let moved = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                screen.right - width - MARGIN,
                screen.top + MARGIN,
                width,
                height,
                flags | SWP_FRAMECHANGED,
            );
            if moved.is_err() {
                return false;
            }
            let (mut outer, mut inner) = (RECT::default(), RECT::default());
            if GetWindowRect(hwnd, &mut outer).is_ok() && GetClientRect(hwnd, &mut inner).is_ok() {
                border = (
                    outer.right - outer.left - inner.right,
                    outer.bottom - outer.top - inner.bottom,
                );
            }
        }
        true
    }
}
