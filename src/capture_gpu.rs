use std::time::{Duration, Instant};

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
        Graphics::Direct3D11::ID3D11Device,
        System::WinRT::{
            Direct3D11::IDirect3DDxgiInterfaceAccess,
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::WindowsAndMessaging::IsWindow,
    },
    core::{HSTRING, Interface, factory},
};
use windows_capture::{
    d3d11,
    dxgi_duplication_api::{DxgiDuplicationApi, Error},
    monitor::Monitor,
};

use crate::{audio::Clock, compat::Capabilities, cursor::Cursor, replay::Result};

pub enum Capture {
    Monitor(Box<DxgiDuplicationApi>),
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
                Ok(Self::Monitor(Box::new(DxgiDuplicationApi::new(monitor)?)))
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
            Self::Monitor(screen) => screen.device(),
            Self::Window(window) => &window.device,
        }
    }

    /// Tamaño actual de la imagen de origen.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Monitor(screen) => (screen.width(), screen.height()),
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
            Self::Monitor(screen) => match screen.acquire_next_frame(0) {
                Ok(frame) => {
                    let cursor = if let Some(cursor) = cursor {
                        cursor.update(&frame)?;
                        Some(&*cursor)
                    } else if frame.frame_info().LastPresentTime == 0 {
                        return Ok(false);
                    } else {
                        None
                    };
                    run(
                        &CapturedFrame {
                            texture: frame.texture().clone(),
                            width: frame.width(),
                            height: frame.height(),
                            timestamp: clock.counter_time(frame.frame_info().LastPresentTime)?,
                        },
                        cursor,
                    )?;
                    Ok(true)
                }
                Err(Error::Timeout) => Ok(false),
                Err(error) => Err(error.into()),
            },
            Self::Window(window) => window.with_frame(clock, |frame| run(frame, None)),
        }
    }
}

/// Con dos búferes, a 120 FPS Windows a veces no tiene dónde dejar la imagen nueva
/// mientras Cut todavía escala la anterior.
const POOL_BUFFERS: i32 = 3;

/// Dispositivo D3D11 en la GPU conectada a la pantalla donde está la ventana.
fn device_for_window(hwnd: HWND) -> Option<ID3D11Device> {
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice},
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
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
                )
                .ok()?;
                return device;
            }
        }
        None
    }
}

pub struct WindowCapture {
    hwnd: HWND,
    device: ID3D11Device,
    winrt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    size: SizeInt32,
    last_check: Instant,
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
            None => d3d11::create_d3d_device()?.0,
        };
        let winrt = d3d11::create_direct3d_device(&device)?;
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
