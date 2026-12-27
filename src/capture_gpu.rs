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

fn duplicate(device: &ID3D11Device, monitor: Monitor) -> Result<IDXGIOutputDuplication> {
    unsafe {
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let mut index = 0;
        let output = loop {
            let output = adapter.EnumOutputs(index).map_err(|_| {
                tr!(
                    "La GPU principal no muestra la pantalla elegida.",
                    "The main GPU doesn't drive the chosen display."
                )
            })?;
            if output.GetDesc()?.Monitor.0 == monitor.as_raw_hmonitor() {
                break output.cast::<IDXGIOutput5>()?;
            }
            index += 1;
        };
        Ok(output.DuplicateOutput1(
            device,
            0,
            &[
                DXGI_FORMAT_R16G16B16A16_FLOAT,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_FORMAT_B8G8R8A8_UNORM,
            ],
        )?)
    }
}

/// Windows invalida la duplicación al cambiar la resolución, la rotación o el modo de
/// pantalla completa de un juego (`DXGI_ERROR_ACCESS_LOST`).
fn access_lost(error: &(dyn std::error::Error + 'static)) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|error| error.code() == DXGI_ERROR_ACCESS_LOST)
}

/// Reabre la duplicación sin soltar el dispositivo, con un límite de tiempo por corte
/// y de cortes seguidos para no quedar reintentando para siempre.
struct AccessRecovery {
    lost_since: Option<Instant>,
    next_attempt: Instant,
    attempts: u32,
    without_frame: usize,
}

impl AccessRecovery {
    /// Entre intentos: un cambio de modo tarda en asentarse.
    const RETRY: Duration = Duration::from_millis(200);
    /// Tras este tiempo sin poder reabrir, la captura vuelve a iniciarse desde cero.
    const DEADLINE: Duration = Duration::from_secs(10);
    /// Solo cuentan las reaperturas que no han entregado ninguna imagen.
    const MAX_RECOVERIES: usize = 6;

    fn new(now: Instant) -> Self {
        Self {
            lost_since: None,
            next_attempt: now,
            attempts: 0,
            without_frame: 0,
        }
    }

    fn lost(&self) -> bool {
        self.lost_since.is_some()
    }

    /// Registra un corte; falla si se repiten demasiado.
    fn lose(&mut self, now: Instant) -> Result<()> {
        if self.without_frame >= Self::MAX_RECOVERIES {
            return Err(trf!(
                "La pantalla se reabrió {} veces sin entregar video (DXGI_ERROR_ACCESS_LOST).", "The display was reopened {} times without delivering video (DXGI_ERROR_ACCESS_LOST).",
                self.without_frame
            )
            .into());
        }
        if self.lost_since.is_none() {
            self.lost_since = Some(now);
            self.next_attempt = now;
            self.attempts = 0;
        }
        Ok(())
    }

    /// Si toca reintentar ahora; falla al agotar el plazo.
    fn due(&self, now: Instant) -> Result<bool> {
        let Some(since) = self.lost_since else {
            return Ok(false);
        };
        if now.duration_since(since) >= Self::DEADLINE {
            return Err(trf!(
                "No se pudo retomar la captura de la pantalla tras {} intentos (DXGI_ERROR_ACCESS_LOST).", "Couldn't resume display capture after {} attempts (DXGI_ERROR_ACCESS_LOST).",
                self.attempts
            )
            .into());
        }
        Ok(now >= self.next_attempt)
    }

    fn failed(&mut self, now: Instant) {
        self.attempts += 1;
        self.next_attempt = now + Self::RETRY;
    }

    fn recovered(&mut self) {
        self.lost_since = None;
        self.attempts = 0;
        self.without_frame += 1;
    }

    fn received_frame(&mut self) {
        self.without_frame = 0;
    }
}

#[cfg(test)]
pub(crate) static SIMULATE_ACCESS_LOST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
pub(crate) static RECOVERED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Duplicación del escritorio de una pantalla.
pub struct ScreenCapture {
    duplication: Option<IDXGIOutputDuplication>,
    size: (u32, u32),
    wait_ms: u32,
    holding: bool,
    /// Windows puede cambiar el identificador y reordenar la lista de pantallas.
    device_name: Option<String>,
    monitor: Monitor,
    recovery: AccessRecovery,
    /// Cambia cada vez que se reabre la duplicación.
    generation: u32,
    device: Device,
}

impl ScreenCapture {
    fn open(monitor: Monitor, fps: u32) -> Result<Self> {
        let device = Device::take(None, || Ok(d3d11::create_d3d_device()?.0))?;
        // Sin esto Windows no ofrece la duplicación con todos los formatos; si el
        // proceso ya lo tiene activado, el error no importa.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let duplication = duplicate(&device.device, monitor)?;
        let mode = unsafe { duplication.GetDesc() }.ModeDesc;
        Ok(Self {
            duplication: Some(duplication),
            size: (mode.Width, mode.Height),
            // Dar margen a una presentación tardía sin gastar un intervalo
            // completo ni consultar en bucle cuando el escritorio está quieto.
            wait_ms: (1000 / fps.max(1) / 3).min(6),
            holding: false,
            device_name: monitor.device_name().ok(),
            monitor,
            recovery: AccessRecovery::new(Instant::now()),
            generation: 0,
            device,
        })
    }

    /// Vuelve a duplicar la pantalla con el mismo dispositivo, del que dependen el
    /// codificador y el escalado.
    fn reopen(&mut self) -> Result<()> {
        unsafe { self.device.device.GetDeviceRemovedReason() }.map_err(|error| {
            trf!(
                "Se perdió el dispositivo de la GPU: {error}",
                "The GPU device was lost: {error}"
            )
        })?;
        let duplication = match duplicate(&self.device.device, self.monitor) {
            Ok(duplication) => duplication,
            Err(first) => {
                // Un cambio de modo puede dar un identificador nuevo a la pantalla.
                let Some(name) = self.device_name.as_deref() else {
                    return Err(first);
                };
                let monitor = Monitor::enumerate()?
                    .into_iter()
                    .find(|candidate| candidate.device_name().is_ok_and(|id| id == name))
                    .ok_or(tr!(
                        "La pantalla ya no está conectada.",
                        "The display is no longer connected."
                    ))?;
                if monitor.as_raw_hmonitor() == self.monitor.as_raw_hmonitor() {
                    return Err(first);
                }
                let duplication = duplicate(&self.device.device, monitor)?;
                self.monitor = monitor;
                duplication
            }
        };
        let mode = unsafe { duplication.GetDesc() }.ModeDesc;
        self.duplication = Some(duplication);
        self.size = (mode.Width, mode.Height);
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }

    /// Suelta la duplicación inválida y reintenta dentro del límite.
    fn recover(&mut self) -> Result<()> {
        let now = Instant::now();
        if !self.recovery.due(now)? {
            return Ok(());
        }
        match self.reopen() {
            Ok(()) => {
                crate::log_info!(
                    "Captura de pantalla retomada en {}x{} tras {} intentos.",
                    self.size.0,
                    self.size.1,
                    self.recovery.attempts + 1
                );
                self.recovery.recovered();
                #[cfg(test)]
                RECOVERED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }
            Err(error) => {
                // Sin dispositivo no se puede seguir con el mismo codificador.
                if unsafe { self.device.device.GetDeviceRemovedReason() }.is_err() {
                    return Err(error);
                }
                self.recovery.failed(Instant::now());
                Ok(())
            }
        }
    }

    fn lose(&mut self, error: &(dyn std::error::Error + 'static)) -> Result<()> {
        crate::log_warn!("Windows interrumpió la captura de la pantalla ({error}); se reabre.");
        // DXGI solo admite una duplicación por salida y proceso.
        let _ = self.release();
        self.duplication = None;
        self.recovery.lose(Instant::now())
    }

    fn with_frame(
        &mut self,
        clock: &Clock,
        cursor: Option<&mut Cursor>,
        run: impl FnOnce(&CapturedFrame, Option<&Cursor>) -> Result<()>,
    ) -> Result<bool> {
        #[cfg(test)]
        if SIMULATE_ACCESS_LOST.swap(false, std::sync::atomic::Ordering::Relaxed) {
            let error: Box<dyn std::error::Error> =
                windows::core::Error::from(DXGI_ERROR_ACCESS_LOST).into();
            self.lose(error.as_ref())?;
        }
        if self.recovery.lost() {
            self.recover()?;
            // El escalado debe adaptarse al tamaño nuevo antes de la próxima imagen.
            return Ok(false);
        }
        match self.grab(clock, cursor, run) {
            Ok(true) => {
                self.recovery.received_frame();
                Ok(true)
            }
            Err(error) if access_lost(error.as_ref()) => {
                self.lose(error.as_ref())?;
                Ok(false)
            }
            result => result,
        }
    }

    fn grab(
        &mut self,
        clock: &Clock,
        cursor: Option<&mut Cursor>,
        run: impl FnOnce(&CapturedFrame, Option<&Cursor>) -> Result<()>,
    ) -> Result<bool> {
        let Some(frame) = self.next()? else {
            return Ok(false);
        };
        let cursor = if let Some(cursor) = cursor {
            cursor.update(&frame)?;
            Some(&*cursor)
        } else if frame.info.LastPresentTime == 0 {
            self.release()?;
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
        self.release()?;
        Ok(true)
    }

    fn release(&mut self) -> Result<()> {
        if std::mem::take(&mut self.holding)
            && let Some(duplication) = &self.duplication
        {
            unsafe { duplication.ReleaseFrame()? };
        }
        Ok(())
    }

    /// La imagen siguiente, si ya hay una.
    fn next(&mut self) -> Result<Option<ScreenFrame<'_>>> {
        self.release()?;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let duplication = self
            .duplication
            .as_ref()
            .ok_or(tr!("Pantalla en recuperación.", "Display recovering."))?;
        match unsafe { duplication.AcquireNextFrame(self.wait_ms, &mut info, &mut resource) } {
            Ok(()) => self.holding = true,
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let texture: ID3D11Texture2D = resource
            .ok_or(tr!(
                "Windows no entregó la imagen de la pantalla.",
                "Windows didn't deliver the display image."
            ))?
            .cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        Ok(Some(ScreenFrame {
            duplication,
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
                let monitor = Monitor::enumerate()?.get(index).copied().ok_or(tr!(
                    "La pantalla ya no está conectada.",
                    "The display is no longer connected."
                ))?;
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
            Self::Monitor(screen) => match screen
                .duplication
                .as_ref()
                .map(|d| unsafe { d.GetDesc() }.Rotation)
            {
                Some(DXGI_MODE_ROTATION_ROTATE90) => 1,
                Some(DXGI_MODE_ROTATION_ROTATE180) => 2,
                Some(DXGI_MODE_ROTATION_ROTATE270) => 3,
                _ => 0,
            },
            Self::Window(_) => 0,
        }
    }

    /// Cambia cuando la captura se reabrió y el tamaño o el giro pueden ser otros.
    pub fn generation(&self) -> u32 {
        match self {
            Self::Monitor(screen) => screen.generation,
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
            Self::Monitor(screen) => screen.with_frame(clock, cursor, run),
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
                    Ok(device.ok_or(tr!(
                        "Windows no devolvió un dispositivo.",
                        "Windows didn't return a device."
                    ))?)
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
            return Err(tr!("Windows no permite capturar ventanas en este equipo o sesión. Prueba con la pantalla completa.", "Windows doesn't allow capturing windows on this PC or session. Try full screen.").into());
        }
        // Sólo consultar: RequestAccessAsync(Borderless) puede abrir un diálogo
        // de privacidad. Iniciar la grabación no concede ni cambia ese permiso.
        let access = AppCapability::Create(&HSTRING::from("graphicsCaptureWithoutBorder"))
            .and_then(|capability| capability.CheckAccess())
            .map_err(|error| {
                trf!(
                    "No se pudo comprobar el permiso de captura de ventana sin borde: {error}. Elige la pantalla completa (DXGI) para grabar sin borde amarillo.", "Couldn't check the borderless window capture permission: {error}. Choose full screen (DXGI) to record without a yellow border."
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
                "Captura de ventana: intervalo mínimo {} ms.",
                crate::logs::tenths(interval as f64 / 10_000.)
            ),
            Err(error) => crate::log_warn!(
                "Esta versión de Windows no permite ajustar el intervalo de la captura de ventana ({error}); puede quedar limitada a unos 60 FPS."
            ),
        }
        session
            .SetIsCursorCaptureEnabled(include_cursor)
            .map_err(|error| {
                trf!(
                    "No se pudo aplicar la opción del cursor a la captura de ventana: {error}",
                    "Couldn't apply the cursor option to the window capture: {error}"
                )
            })?;
        // El setter puede tener éxito y ser ignorado sin permiso: comprobarlo
        // antes de crear la sesión no permite continuar silenciosamente con borde.
        // Otra aplicación que capture esta ventana puede exigir su propio borde.
        session.SetIsBorderRequired(false).map_err(|error| {
            trf!(
                "Windows no permite quitar el borde de esta ventana: {error}. Elige la pantalla completa (DXGI) para grabar sin borde amarillo.", "Windows doesn't allow removing this window's border: {error}. Choose full screen (DXGI) to record without a yellow border."
            )
        })?;
        if session.IsBorderRequired().map_err(|error| {
            trf!(
                "No se pudo verificar la captura de ventana sin borde: {error}. Elige la pantalla completa (DXGI).", "Couldn't verify borderless window capture: {error}. Choose full screen (DXGI)."
            )
        })? {
            return Err(tr!("Windows exige un borde para esta ventana. Elige la pantalla completa (DXGI) para grabar sin borde amarillo.", "Windows requires a border for this window. Choose full screen (DXGI) to record without a yellow border.").into());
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
                return Err(tr!("La ventana se cerró.", "The window closed.").into());
            }
        }
        Ok(())
    }
}

fn require_borderless_access(access: AppCapabilityAccessStatus) -> Result<()> {
    if access != AppCapabilityAccessStatus::Allowed {
        return Err(tr!("Windows no ha autorizado la captura de ventana sin borde. Se requiere el permiso de captura sin borde para Cut; elige la pantalla completa (DXGI) para grabar sin borde amarillo.", "Windows hasn't authorized borderless window capture. Cut needs the borderless capture permission; choose full screen (DXGI) to record without a yellow border.").into());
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
    fn reconoce_solo_la_perdida_de_acceso_de_dxgi() {
        let lost: Box<dyn std::error::Error> =
            windows::core::Error::from(DXGI_ERROR_ACCESS_LOST).into();
        assert!(access_lost(lost.as_ref()));
        let other: Box<dyn std::error::Error> =
            windows::core::Error::from(DXGI_ERROR_DEVICE_REMOVED).into();
        assert!(!access_lost(other.as_ref()));
        let text: Box<dyn std::error::Error> = "DXGI_ERROR_ACCESS_LOST".into();
        assert!(!access_lost(text.as_ref()));
    }

    #[test]
    fn la_recuperacion_reintenta_con_pausa_y_se_rinde_a_tiempo() {
        let start = Instant::now();
        let mut recovery = AccessRecovery::new(start);
        assert!(!recovery.lost());
        assert!(!recovery.due(start).unwrap());
        recovery.lose(start).unwrap();
        assert!(
            recovery.due(start).unwrap(),
            "El primer intento es inmediato"
        );
        recovery.failed(start);
        assert!(!recovery.due(start + Duration::from_millis(50)).unwrap());
        assert!(recovery.due(start + AccessRecovery::RETRY).unwrap());
        // Otro error durante el mismo corte no reinicia el plazo.
        recovery.lose(start + Duration::from_secs(5)).unwrap();
        let error = recovery.due(start + AccessRecovery::DEADLINE).unwrap_err();
        assert!(error.to_string().contains("ACCESS_LOST"), "{error}");
    }

    #[test]
    fn la_recuperacion_limita_los_cortes_seguidos() {
        let start = Instant::now();
        let mut recovery = AccessRecovery::new(start);
        for second in 0..AccessRecovery::MAX_RECOVERIES as u64 {
            let at = start + Duration::from_secs(second);
            recovery.lose(at).unwrap();
            recovery.recovered();
            assert!(!recovery.lost());
        }
        let at = start + Duration::from_secs(AccessRecovery::MAX_RECOVERIES as u64);
        assert!(
            recovery.lose(at).is_err(),
            "Debe dejar paso al reinicio completo"
        );
        // Cambiar de resolución repetidamente es válido si llega video entre cambios.
        for _ in 0..20 {
            recovery.received_frame();
            recovery.lose(at).unwrap();
            recovery.recovered();
        }
    }

    #[test]
    #[ignore = "Requiere una sesión interactiva de Windows con la pantalla 0"]
    fn pantalla_se_reabre_con_el_mismo_dispositivo() -> Result<()> {
        let _com = crate::com::Mta::enter()?;
        let mut capture = Capture::open(CaptureTarget::Monitor(0), false, 60)?;
        let device = capture.device().clone();
        let clock = Clock::new()?;
        let Capture::Monitor(screen) = &mut capture else {
            unreachable!()
        };
        screen.lose(&windows::core::Error::from(DXGI_ERROR_ACCESS_LOST))?;
        assert!(screen.duplication.is_none());
        screen.recover()?;
        assert_eq!(screen.generation, 1);
        assert_eq!(
            capture.device(),
            &device,
            "El codificador depende del dispositivo"
        );
        let start = Instant::now();
        let mut frames = 0;
        while frames < 3 && start.elapsed() < Duration::from_secs(5) {
            if capture.with_frame(&clock, None, |_, _| Ok(()))? {
                frames += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            frames > 0,
            "No llegó una imagen nueva tras recuperar la pantalla"
        );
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
