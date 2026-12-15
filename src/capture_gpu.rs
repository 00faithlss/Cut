use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use win_native_media::{CaptureTarget, CapturedFrame};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus},
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D},
            Dxgi::{Common::*, *},
        },
        System::WinRT::{
            Direct3D11::IDirect3DDxgiInterfaceAccess,
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::IsWindow,
        },
    },
    core::{HSTRING, Interface, factory},
};
use windows_capture::{d3d11, monitor::Monitor};

use crate::{audio::Clock, compat::Capabilities, cursor::Cursor, replay::Result};

/// Dispositivos D3D11 libres, con la GPU a la que pertenecen (`None`: la predeterminada).
///
/// Cada dispositivo nuevo deja varios MB en el driver aunque se libere, así que la captura
/// vuelve a usar el suyo cada vez que se reinicia.
static SPARE: Mutex<Vec<(Option<u64>, ID3D11Device)>> = Mutex::new(Vec::new());

/// El driver sigue siendo el mismo y las pantallas no cambiaron desde que se creó: una
/// GPU abierta antes de conectar una pantalla no la ve.
fn usable(device: &ID3D11Device) -> bool {
    unsafe {
        device.GetDeviceRemovedReason().is_ok()
            && device
                .cast::<IDXGIDevice>()
                .and_then(|device| device.GetAdapter())
                .and_then(|adapter| adapter.GetParent::<IDXGIFactory1>())
                .is_ok_and(|factory| factory.IsCurrent().as_bool())
    }
}

/// Un dispositivo prestado a una sola captura: al soltarlo queda para la siguiente.
struct Device {
    adapter: Option<u64>,
    device: ID3D11Device,
}

impl Device {
    fn take(adapter: Option<u64>, create: impl FnOnce() -> Result<ID3D11Device>) -> Result<Self> {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.retain(|(_, device)| usable(device));
        let found = spare.iter().position(|(known, _)| *known == adapter);
        let device = match found {
            Some(index) => spare.swap_remove(index).1,
            None => create()?,
        };
        Ok(Self { adapter, device })
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            if let Ok(context) = self.device.GetImmediateContext() {
                context.ClearState();
                context.Flush();
            }
        }
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        if spare.len() < 2 {
            spare.push((self.adapter, self.device.clone()));
        }
    }
}

/// Una imagen del escritorio, válida hasta pedir la siguiente.
pub struct ScreenFrame<'a> {
    pub duplication: &'a IDXGIOutputDuplication,
    pub info: DXGI_OUTDUPL_FRAME_INFO,
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
}

/// Duplicación del escritorio de una pantalla.
pub struct ScreenCapture {
    duplication: IDXGIOutputDuplication,
    size: (u32, u32),
    wait_ms: u32,
    holding: bool,
    device: Device,
}

impl ScreenCapture {
    fn open(monitor: Monitor, fps: u32) -> Result<Self> {
        let device = Device::take(None, || Ok(d3d11::create_d3d_device()?.0))?;
        unsafe {
            // Sin esto Windows no ofrece la duplicación con todos los formatos; si el
            // proceso ya lo tiene activado, el error no importa.
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let adapter = device.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let mut index = 0;
            let output = loop {
                let output = adapter
                    .EnumOutputs(index)
                    .map_err(|_| "La GPU principal no muestra la pantalla elegida.")?;
                if output.GetDesc()?.Monitor.0 == monitor.as_raw_hmonitor() {
                    break output.cast::<IDXGIOutput5>()?;
                }
                index += 1;
            };
            let duplication = output.DuplicateOutput1(
                &device.device,
                0,
                &[
                    DXGI_FORMAT_R16G16B16A16_FLOAT,
                    DXGI_FORMAT_R8G8B8A8_UNORM,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                ],
            )?;
            let mode = duplication.GetDesc().ModeDesc;
            Ok(Self {
                duplication,
                size: (mode.Width, mode.Height),
                // Dar margen a una presentación tardía sin gastar un intervalo
                // completo ni consultar en bucle cuando el escritorio está quieto.
                wait_ms: (1000 / fps.max(1) / 3).min(6),
                holding: false,
                device,
            })
        }
    }

    fn release(&mut self) -> Result<()> {
        if std::mem::take(&mut self.holding) {
            unsafe { self.duplication.ReleaseFrame()? };
        }
        Ok(())
    }

    /// La imagen siguiente, si ya hay una.
    fn next(&mut self) -> Result<Option<ScreenFrame<'_>>> {
        self.release()?;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match unsafe {
            self.duplication
                .AcquireNextFrame(self.wait_ms, &mut info, &mut resource)
        } {
            Ok(()) => self.holding = true,
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let texture: ID3D11Texture2D = resource
            .ok_or("Windows no entregó la imagen de la pantalla.")?
            .cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        Ok(Some(ScreenFrame {
            duplication: &self.duplication,
            info,
            texture,
            width: desc.Width,
            height: desc.Height,
        }))
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

pub enum Capture {
    Monitor(Box<ScreenCapture>),
    Window(Box<WindowCapture>),
}

impl Capture {
    pub fn open(target: CaptureTarget, include_cursor: bool, fps: u32) -> Result<Self> {
        match target {
            CaptureTarget::Monitor(index) => {
                let monitor = Monitor::enumerate()?
                    .get(index)
                    .copied()
                    .ok_or("La pantalla ya no está conectada.")?;
                Ok(Self::Monitor(Box::new(ScreenCapture::open(monitor, fps)?)))
            }
            CaptureTarget::Window(handle) => Ok(Self::Window(Box::new(WindowCapture::open(
                HWND(handle as *mut _),
                include_cursor,
                fps,
            )?))),
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        match self {
            Self::Monitor(screen) => &screen.device.device,
            Self::Window(window) => &window.device.device,
        }
    }

    /// Cuartos de vuelta hacia la derecha para ver derecha la imagen: DXGI entrega la
    /// de una pantalla girada sin girar.
    pub fn turns(&self) -> u8 {
        match self {
            Self::Monitor(screen) => match unsafe { screen.duplication.GetDesc() }.Rotation {
                DXGI_MODE_ROTATION_ROTATE90 => 1,
                DXGI_MODE_ROTATION_ROTATE180 => 2,
                DXGI_MODE_ROTATION_ROTATE270 => 3,
                _ => 0,
            },
            Self::Window(_) => 0,
        }
    }

    /// Tamaño actual de la imagen de origen.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Monitor(screen) => screen.size,
            Self::Window(window) => (
                window.size.Width.max(1) as u32,
                window.size.Height.max(1) as u32,
            ),
        }
    }

    pub fn with_frame(
        &mut self,
        clock: &Clock,
        cursor: Option<&mut Cursor>,
        run: impl FnOnce(&CapturedFrame, Option<&Cursor>) -> Result<()>,
    ) -> Result<bool> {
        match self {
            Self::Monitor(screen) => match screen.next()? {
                Some(frame) => {
                    let cursor = if let Some(cursor) = cursor {
                        cursor.update(&frame)?;
                        Some(&*cursor)
                    } else if frame.info.LastPresentTime == 0 {
                        screen.release()?;
                        return Ok(false);
                    } else {
                        None
                    };
                    run(
                        &CapturedFrame {
                            texture: frame.texture.clone(),
                            width: frame.width,
                            height: frame.height,
                            timestamp: clock.counter_time(frame.info.LastPresentTime)?,
                        },
                        cursor,
                    )?;
                    // Devolver la superficie tras enviar el trabajo a la GPU.
                    // Así DXGI dispone de todo el intervalo hasta la próxima consulta.
                    screen.release()?;
                    Ok(true)
                }
                None => Ok(false),
            },
            Self::Window(window) => window.with_frame(clock, |frame| run(frame, None)),
        }
    }
}

/// Con dos búferes, a 120 FPS Windows a veces no tiene dónde dejar la imagen nueva
/// mientras Cut todavía escala la anterior.
const POOL_BUFFERS: i32 = 3;

/// Dispositivo D3D11 en la GPU conectada a la pantalla donde está la ventana.
fn device_for_window(hwnd: HWND) -> Option<Device> {
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice},
            Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
        },
    };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let mut output = 0;
            while let Ok(candidate) = adapter.EnumOutputs(output) {
                output += 1;
                if candidate.GetDesc().ok()?.Monitor != monitor {
                    continue;
                }
                let id = adapter.GetDesc1().ok()?.AdapterLuid;
                let id = (id.HighPart as u32 as u64) << 32 | u64::from(id.LowPart);
                return Device::take(Some(id), || {
                    let mut device = None;
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        None,
                    )?;
                    Ok(device.ok_or("Windows no devolvió un dispositivo.")?)
                })
                .ok();
            }
        }
        None
    }
}

pub struct WindowCapture {
    hwnd: HWND,
    winrt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    size: SizeInt32,
    last_check: Instant,
    /// Al final: se devuelve cuando ya se soltó todo lo que lo usaba.
    device: Device,
}

impl WindowCapture {
    fn open(hwnd: HWND, include_cursor: bool, fps: u32) -> Result<Self> {
        let capabilities = Capabilities::current()?;
        capabilities.check_window_capture(include_cursor)?;
        if !GraphicsCaptureSession::IsSupported()? {
            return Err("Windows no permite capturar ventanas en este equipo o sesión. Prueba con la pantalla completa.".into());
        }
        // Sólo consultar: RequestAccessAsync(Borderless) puede abrir un diálogo
        // de privacidad. Iniciar la grabación no concede ni cambia ese permiso.
        let access = AppCapability::Create(&HSTRING::from("graphicsCaptureWithoutBorder"))
            .and_then(|capability| capability.CheckAccess())
            .map_err(|error| {
                format!(
                    "No se pudo comprobar el permiso de captura de ventana sin borde: {error}. Elige la pantalla completa (DXGI) para grabar sin borde amarillo."
                )
            })?;
        require_borderless_access(access)?;
        // En equipos con varias GPU, trabajar en la que muestra la ventana evita copiar
        // cada imagen entre adaptadores.
        let device = match device_for_window(hwnd) {
            Some(device) => device,
            None => Device::take(None, || Ok(d3d11::create_d3d_device()?.0))?,
        };
        let winrt = d3d11::create_direct3d_device(&device.device)?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_BUFFERS,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // Sin este ajuste Windows entrega como máximo unas 60 imágenes por segundo de
        // la ventana. Se pide el doble del objetivo para no perder imágenes por desfase.
        // Disponible desde Windows 11 24H2; en versiones anteriores se ignora.
        let interval = 10_000_000 / i64::from(fps.max(30) * 2);
        match session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: interval }) {
            Ok(()) => crate::log_info!(
                "Captura de ventana: intervalo mínimo {:.1} ms.",
                interval as f64 / 10_000.
            ),
            Err(error) => crate::log_warn!(
                "Esta versión de Windows no permite ajustar el intervalo de la captura de ventana ({error}); puede quedar limitada a unos 60 FPS."
            ),
        }
        session
            .SetIsCursorCaptureEnabled(include_cursor)
            .map_err(|error| {
                format!("No se pudo aplicar la opción del cursor a la captura de ventana: {error}")
            })?;
        // El setter puede tener éxito y ser ignorado sin permiso: comprobarlo
        // antes de crear la sesión no permite continuar silenciosamente con borde.
        // Otra aplicación que capture esta ventana puede exigir su propio borde.
        session.SetIsBorderRequired(false).map_err(|error| {
            format!(
                "Windows no permite quitar el borde de esta ventana: {error}. Elige la pantalla completa (DXGI) para grabar sin borde amarillo."
            )
        })?;
        if session.IsBorderRequired().map_err(|error| {
            format!(
                "No se pudo verificar la captura de ventana sin borde: {error}. Elige la pantalla completa (DXGI)."
            )
        })? {
            return Err("Windows exige un borde para esta ventana. Elige la pantalla completa (DXGI) para grabar sin borde amarillo.".into());
        }
        session.StartCapture()?;
        Ok(Self {
            hwnd,
            device,
            winrt,
            pool,
            session,
            _item: item,
            size,
            last_check: Instant::now(),
        })
    }

    fn with_frame(
        &mut self,
        clock: &Clock,
        run: impl FnOnce(&CapturedFrame) -> Result<()>,
    ) -> Result<bool> {
        let mut frame = match self.pool.TryGetNextFrame() {
            Ok(frame) => frame,
            Err(error) if error.code().0 == 0 => {
                self.wait_for_window()?;
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        };
        // Evita codificar un fotograma retrasado si otro búfer ya tiene uno más reciente.
        loop {
            match self.pool.TryGetNextFrame() {
                Ok(newest) => {
                    frame.Close()?;
                    frame = newest;
                }
                Err(error) if error.code().0 == 0 => break,
                Err(error) => return Err(error.into()),
            }
        }
        let size = frame.ContentSize()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Ok(false);
        }
        if (size.Width, size.Height) != (self.size.Width, self.size.Height) {
            frame.Close()?;
            self.pool.Recreate(
                &self.winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                POOL_BUFFERS,
                size,
            )?;
            self.size = size;
            return Ok(false);
        }
        let surface: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let result = run(&CapturedFrame {
            texture: unsafe { surface.GetInterface()? },
            width: size.Width as u32,
            height: size.Height as u32,
            timestamp: clock.hns_time(frame.SystemRelativeTime()?.Duration),
        });
        frame.Close()?;
        result.map(|()| true)
    }

    fn wait_for_window(&mut self) -> Result<()> {
        if self.last_check.elapsed() >= Duration::from_millis(250) {
            self.last_check = Instant::now();
            if !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                return Err("La ventana se cerró.".into());
            }
        }
        Ok(())
    }
}

fn require_borderless_access(access: AppCapabilityAccessStatus) -> Result<()> {
    if access != AppCapabilityAccessStatus::Allowed {
        return Err("Windows no ha autorizado la captura de ventana sin borde. Se requiere el permiso de captura sin borde para Cut; elige la pantalla completa (DXGI) para grabar sin borde amarillo.".into());
    }
    Ok(())
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requiere la ventana de prueba animada «Cut WGC 4x3 test pattern» y una pantalla de más de 60 Hz"]
    fn ventana_entrega_mas_de_60_imagenes_por_segundo() -> Result<()> {
        let _com = crate::com::Mta::enter()?;
        let window = windows_capture::window::Window::from_name("Cut WGC 4x3 test pattern")?;
        let mut capture = Capture::open(
            CaptureTarget::Window(window.as_raw_hwnd() as isize),
            false,
            120,
        )?;
        let clock = Clock::new()?;
        let start = Instant::now();
        let mut fresh = 0_u32;
        while start.elapsed() < Duration::from_secs(3) {
            if capture.with_frame(&clock, None, |_, _| Ok(()))? {
                fresh += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let rate = f64::from(fresh) / start.elapsed().as_secs_f64();
        println!("Ventana: {rate:.1} imágenes nuevas por segundo");
        assert!(rate > 70., "{rate:.1} imágenes/s");
        Ok(())
    }

    #[test]
    fn only_confirmed_borderless_permission_allows_window_capture() {
        assert!(require_borderless_access(AppCapabilityAccessStatus::Allowed).is_ok());
        for status in [
            AppCapabilityAccessStatus::DeniedBySystem,
            AppCapabilityAccessStatus::NotDeclaredByApp,
            AppCapabilityAccessStatus::DeniedByUser,
            AppCapabilityAccessStatus::UserPromptRequired,
            AppCapabilityAccessStatus(-1),
        ] {
            let error = require_borderless_access(status).unwrap_err().to_string();
            assert!(error.contains("permiso"), "{status:?}: {error}");
            assert!(error.contains("pantalla completa"), "{status:?}: {error}");
        }
    }
}
