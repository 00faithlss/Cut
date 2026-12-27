//! Pantallazos: un PNG de la pantalla o la ventana que se captura, a su tamaño original.
//!
//! Con el replay encendido, la imagen sale de la propia captura: DXGI no deja duplicar
//! dos veces la misma pantalla desde un proceso y así se guarda el instante en que se
//! pulsó el atajo. Si la captura está apagada, o la pantalla quieta no entrega imágenes
//! nuevas, se toma aparte.
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use win_native_media::{CaptureTarget, CapturedFrame};
use windows::{
    Win32::{
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, DXGI_ERROR_WAS_STILL_DRAWING},
            Gdi::*,
        },
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    },
    core::Interface,
};
use windows_capture::monitor::Monitor;

use crate::{audio::Clock, capture_gpu::Capture, clip_folder, clip_name, replay::Result};

/// Cuánto se espera la siguiente imagen del replay antes de tomarla aparte.
const STREAM_WAIT: Duration = Duration::from_millis(200);
/// Una captura recién abierta entrega su primera imagen casi enseguida.
const OPEN_WAIT: Duration = Duration::from_millis(600);

type Answer = std::result::Result<Pending, String>;
/// Pedido al hilo de captura: contesta con la siguiente imagen que reciba.
pub type Request = Sender<Answer>;

pub fn request() -> (Request, Receiver<Answer>) {
    mpsc::channel()
}

/// Atiende los pedidos pendientes con la imagen que acaba de llegar. Un pantallazo que
/// falla nunca detiene la captura.
pub fn serve(requests: &Receiver<Request>, frame: &CapturedFrame, turns: u8) {
    while let Ok(request) = requests.try_recv() {
        let _ = request.send(Pending::copy(frame, turns).map_err(|error| error.to_string()));
    }
}

/// Copia de una imagen que la GPU todavía puede estar terminando.
pub struct Pending {
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    format: DXGI_FORMAT,
    size: (usize, usize),
    /// Cuartos de vuelta hacia la derecha para ver derecha una pantalla girada.
    turns: u8,
}

// SAFETY: `copy` activa la protección multihilo del contexto y la textura es exclusiva
// de este pantallazo.
unsafe impl Send for Pending {}

impl Pending {
    fn copy(frame: &CapturedFrame, turns: u8) -> Result<Self> {
        unsafe {
            let device = frame.texture.GetDevice()?;
            let context = device.GetImmediateContext()?;
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            frame.texture.GetDesc(&mut desc);
            let (width, height) = (frame.width.min(desc.Width), frame.height.min(desc.Height));
            let mut texture = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.ok_or(tr!(
                "No se pudo preparar la imagen.",
                "Couldn't prepare the image."
            ))?;
            context.CopySubresourceRegion(
                &texture,
                0,
                0,
                0,
                0,
                &frame.texture,
                0,
                Some(&D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: width,
                    bottom: height,
                    back: 1,
                }),
            );
            context.Flush();
            Ok(Self {
                context,
                texture,
                format: desc.Format,
                size: (width as usize, height as usize),
                turns,
            })
        }
    }

    /// Espera a la GPU sin bloquear el contexto, que comparte con la captura.
    fn read(self, white: impl FnOnce() -> f32) -> Result<Image> {
        let (width, height) = self.size;
        let until = Instant::now() + Duration::from_secs(3);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        loop {
            match unsafe {
                self.context.Map(
                    &self.texture,
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut mapped),
                )
            } {
                Ok(()) => break,
                Err(error)
                    if error.code() == DXGI_ERROR_WAS_STILL_DRAWING && Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => return Err(error.into()),
            }
        }
        let pitch = mapped.RowPitch as usize;
        // SAFETY: la textura sigue mapeada hasta `Unmap` y mide `pitch * height` bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>().cast_const(), pitch * height)
        };
        let rows = || bytes.chunks_exact(pitch);
        let rgb = match self.format {
            DXGI_FORMAT_B8G8R8A8_UNORM => {
                Some(pixels(rows(), width, |p: &[u8; 4]| [p[2], p[1], p[0]]))
            }
            DXGI_FORMAT_R8G8B8A8_UNORM => {
                Some(pixels(rows(), width, |p: &[u8; 4]| [p[0], p[1], p[2]]))
            }
            DXGI_FORMAT_R16G16B16A16_FLOAT => {
                let table = sdr_table(white());
                Some(pixels(rows(), width, |p: &[u8; 8]| {
                    [0, 2, 4].map(|at| table[usize::from(u16::from_le_bytes([p[at], p[at + 1]]))])
                }))
            }
            _ => None,
        };
        unsafe { self.context.Unmap(&self.texture, 0) };
        let rgb = rgb.ok_or(tr!(
            "La pantalla usa un formato de color que Cut no reconoce.",
            "The display uses a color format Cut doesn't recognize."
        ))?;
        Ok(Image { width, height, rgb }.turned(self.turns))
    }
}

fn pixels<'a, const N: usize>(
    rows: impl Iterator<Item = &'a [u8]>,
    width: usize,
    color: impl Fn(&[u8; N]) -> [u8; 3],
) -> Vec<u8> {
    rows.flat_map(|row| row.as_chunks::<N>().0[..width].iter())
        .flat_map(color)
        .collect()
}

/// Color de 8 bits para cada valor de 16 bits de una pantalla HDR. `white` es el blanco
/// de las aplicaciones normales en esa pantalla: lo que brilla más queda en blanco.
fn sdr_table(white: f32) -> Vec<u8> {
    (0..=u16::MAX)
        .map(|bits| {
            let linear = (half(bits) / white).clamp(0., 1.);
            let encoded = if linear <= 0.003_130_8 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1. / 2.4) - 0.055
            };
            (encoded * 255.).round() as u8
        })
        .collect()
}

/// Un `f16` como `f32`; lo que no es un número cuenta como negro.
fn half(bits: u16) -> f32 {
    let fraction = f32::from(bits & 0x3ff) / 1024.;
    let value = match i32::from(bits >> 10 & 0x1f) {
        0 => fraction * 2f32.powi(-14),
        31 if fraction == 0. => f32::INFINITY,
        31 => 0.,
        exponent => (1. + fraction) * 2f32.powi(exponent - 15),
    };
    if bits >> 15 == 1 { -value } else { value }
}

struct Image {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Image {
    /// La imagen girada `turns` cuartos de vuelta hacia la derecha.
    fn turned(self, turns: u8) -> Self {
        let (w, h) = (self.width, self.height);
        let (width, height) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        if turns.is_multiple_of(4) {
            return self;
        }
        let source = self.rgb.as_chunks::<3>().0;
        let rgb = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let (x, y) = match turns % 4 {
                    1 => (y, h - 1 - x),
                    2 => (w - 1 - x, h - 1 - y),
                    _ => (w - 1 - y, x),
                };
                source[y * w + x]
            })
            .collect();
        Self { width, height, rgb }
    }

    fn save(&self, directory: &Path, name: &str) -> Result<PathBuf> {
        std::fs::create_dir_all(directory)?;
        let (temporary, file) = clip_name::create_temporary_as(directory, name, "png")?;
        let write = || -> Result<()> {
            let mut encoder = png::Encoder::new(
                std::io::BufWriter::new(file),
                self.width as u32,
                self.height as u32,
            );
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&self.rgb)?;
            Ok(writer.finish()?)
        };
        let result = write().and_then(|()| {
            clip_name::publish_as(&temporary, directory, name, "png").map_err(Into::into)
        });
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}

/// Guarda el pantallazo en la carpeta elegida. `stream` es la respuesta pendiente del
/// replay, si está encendido.
pub fn save(
    target: CaptureTarget,
    stream: Option<Receiver<Answer>>,
    directory: &Path,
) -> Result<PathBuf> {
    // La carpeta se decide ahora: al terminar, el juego puede no estar delante.
    let folder = clip_folder::current(match target {
        CaptureTarget::Window(handle) => Some(handle),
        CaptureTarget::Monitor(_) => None,
    });
    take(target, stream)?.save(
        &crate::native_ui::preferences::Preferences::load().capture_directory(directory, &folder),
        &clip_name::new_name(Some(&folder)),
    )
}

fn take(target: CaptureTarget, stream: Option<Receiver<Answer>>) -> Result<Image> {
    let white = || match target {
        CaptureTarget::Monitor(index) => monitor(index).ok().and_then(sdr_white).unwrap_or(1.),
        CaptureTarget::Window(_) => 1.,
    };
    if let Some(Ok(answer)) = stream.map(|stream| stream.recv_timeout(STREAM_WAIT)) {
        match answer
            .map_err(Into::into)
            .and_then(|frame| frame.read(white))
        {
            Ok(image) => return Ok(image),
            Err(error) => crate::log_warn!("Pantallazo desde el replay: {error}"),
        }
    }
    let error = match capture_once(target).and_then(|frame| frame.read(white)) {
        Ok(image) => return Ok(image),
        Err(error) => error,
    };
    match target {
        // Una pantalla quieta no entrega imágenes nuevas, y mientras el replay la
        // duplica no se puede abrir otra vez: Windows da una copia de lo que muestra.
        CaptureTarget::Monitor(index) => desktop(monitor(index)?),
        CaptureTarget::Window(_) => Err(error),
    }
}

fn capture_once(target: CaptureTarget) -> Result<Pending> {
    let _com = crate::com::Mta::enter()?;
    let clock = Clock::new()?;
    let mut capture = Capture::open(target, false, 60)?;
    let turns = capture.turns();
    let until = Instant::now() + OPEN_WAIT;
    let mut image = None;
    while image.is_none() {
        let received = capture.with_frame(&clock, None, |frame, _| {
            image = Some(Pending::copy(frame, turns)?);
            Ok(())
        })?;
        if !received {
            if Instant::now() >= until {
                return Err(tr!("No llegó ninguna imagen. Si capturas una ventana, comprueba que no esté minimizada.", "No image arrived. If you're capturing a window, make sure it isn't minimized.").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    image.ok_or_else(|| tr!("No llegó ninguna imagen.", "No image arrived.").into())
}

pub fn monitor(index: usize) -> Result<HMONITOR> {
    let monitor = Monitor::enumerate()?.get(index).copied().ok_or(tr!(
        "La pantalla ya no está conectada.",
        "The display is no longer connected."
    ))?;
    Ok(HMONITOR(monitor.as_raw_hmonitor()))
}

fn monitor_info(monitor: HMONITOR) -> Result<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.ok()?;
    Ok(info)
}

/// Lo que muestra la pantalla según el escritorio de Windows.
fn desktop(monitor: HMONITOR) -> Result<Image> {
    unsafe {
        // Con escala, sin esto las medidas llegarían reducidas.
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let area = monitor_info(monitor).map(|info| info.monitorInfo.rcMonitor);
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let image = area.and_then(|area| {
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negativo: la primera fila es la de arriba.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(memory, bitmap.into());
            let copied = BitBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                area.left,
                area.top,
                SRCCOPY,
            );
            let _ = GdiFlush();
            let (width, height) = (width as usize, height as usize);
            let image = copied.map(|()| {
                let bytes = std::slice::from_raw_parts(bits.cast::<u8>(), width * height * 4);
                Image {
                    width,
                    height,
                    rgb: pixels(bytes.chunks_exact(width * 4), width, |p: &[u8; 4]| {
                        [p[2], p[1], p[0]]
                    }),
                }
            });
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
            Ok(image?)
        });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        SetThreadDpiAwarenessContext(previous);
        image
    }
}

/// Brillo del blanco normal de una pantalla HDR, en múltiplos del blanco de referencia
/// (80 nits). `None` si Windows no lo informa.
fn sdr_white(monitor: HMONITOR) -> Option<f32> {
    use windows::Win32::Devices::Display::*;
    let device = monitor_info(monitor).ok()?.szDevice;
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes)
            .ok()
            .ok()?;
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path.as_mut_ptr(),
            &mut modes,
            mode.as_mut_ptr(),
            None,
        )
        .ok()
        .ok()?;
        path.truncate(paths as usize);
        path.iter().find_map(|path| {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of_val(&name) as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut name.header) != 0 || name.viewGdiDeviceName != device
            {
                return None;
            }
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of_val(&white) as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            (DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0)
                .then(|| white.SDRWhiteLevel as f32 / 1000.)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn una_pantalla_girada_se_guarda_derecha() {
        // 1 2 3
        // 4 5 6
        let image = || Image {
            width: 3,
            height: 2,
            rgb: (1..=6).flat_map(|v| [v; 3]).collect(),
        };
        for (turns, size, expected) in [
            (0, (3, 2), [1, 2, 3, 4, 5, 6]),
            (1, (2, 3), [4, 1, 5, 2, 6, 3]),
            (2, (3, 2), [6, 5, 4, 3, 2, 1]),
            (3, (2, 3), [3, 6, 2, 5, 1, 4]),
        ] {
            let turned = image().turned(turns);
            assert_eq!((turned.width, turned.height), size);
            let values: Vec<u8> = turned.rgb.iter().step_by(3).copied().collect();
            assert_eq!(values, expected, "{turns} cuartos de vuelta");
        }
    }

    #[test]
    fn el_hdr_conserva_el_blanco_y_el_negro_de_windows() {
        assert_eq!(half(0x3c00), 1.);
        assert_eq!(half(0x4100), 2.5);
        assert_eq!(half(0xbc00), -1.);
        let table = sdr_table(2.5);
        assert_eq!(table[0], 0);
        assert_eq!(table[0x4100], 255);
        // Más brillante que el blanco normal, infinito y colores fuera de rango.
        assert_eq!(table[0x4900], 255);
        assert_eq!(table[0x7c00], 255);
        assert_eq!(table[0xbc00], 0);
        // La mitad de la luz es 188 en sRGB.
        assert_eq!(table[0x3d00], 188);
    }

    #[test]
    fn dos_pantallazos_del_mismo_dia_conservan_ambos() -> Result<()> {
        let directory = std::env::temp_dir().join(format!("cut-pantallazo-{}", std::process::id()));
        let image = Image {
            width: 2,
            height: 1,
            rgb: vec![255, 0, 0, 0, 0, 255],
        };
        let first = image.save(&directory, "Cut_Juego_15-12-2026")?;
        let second = image.save(&directory, "Cut_Juego_15-12-2026")?;
        assert_eq!(first.file_name().unwrap(), "Cut_Juego_15-12-2026.png");
        assert_eq!(second.file_name().unwrap(), "Cut_Juego_15-12-2026_02.png");
        let mut reader =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&first)?)).read_info()?;
        let mut rgb = vec![0; 6];
        reader.next_frame(&mut rgb)?;
        assert_eq!(rgb, image.rgb);
        assert_eq!(std::fs::read_dir(&directory)?.count(), 2);
        std::fs::remove_dir_all(directory)?;
        Ok(())
    }

    /// Diferencia media por canal entre dos imágenes del mismo tamaño.
    fn difference(a: &Image, b: &Image) -> f64 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let total: u64 = a
            .rgb
            .iter()
            .zip(&b.rgb)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        total as f64 / a.rgb.len() as f64
    }

    #[test]
    #[ignore = "Requiere una sesión interactiva de Windows; compara las tres formas de tomarlo"]
    fn el_pantallazo_coincide_con_el_escritorio() -> Result<()> {
        use crate::replay::{Profile, Replay, Storage};
        let target = CaptureTarget::Monitor(0);
        let start = Instant::now();
        let reference = desktop(monitor(0)?)?;
        println!(
            "Escritorio: {}x{} en {:?}",
            reference.width,
            reference.height,
            start.elapsed()
        );
        assert!(reference.rgb.iter().any(|v| *v > 40), "Imagen negra");

        let start = Instant::now();
        let alone = take(target, None)?;
        println!(
            "Sin replay: {:?}, diferencia {:.2}",
            start.elapsed(),
            difference(&reference, &alone)
        );
        assert!(difference(&reference, &alone) < 8.);

        let replay = Replay::start(
            Profile {
                id: "0".into(),
                monitor: true,
                height: 720,
                fps: 60,
                bitrate: 10,
                seconds: 15,
                cursor: false,
                codec: Default::default(),
                storage: Storage::Memory,
            },
            Default::default(),
        )?;
        std::thread::sleep(Duration::from_secs(2));
        for _ in 0..3 {
            let start = Instant::now();
            let live = take(target, replay.screenshot())?;
            println!(
                "Con replay: {:?}, diferencia {:.2}",
                start.elapsed(),
                difference(&reference, &live)
            );
            assert!(difference(&reference, &live) < 8.);
        }
        // El replay no contesta, como con la pantalla quieta, y sigue duplicándola.
        let (_request, silent) = request();
        let start = Instant::now();
        let still = take(target, Some(silent))?;
        println!(
            "Pantalla quieta: {:?}, diferencia {:.2}",
            start.elapsed(),
            difference(&reference, &still)
        );
        assert!(difference(&reference, &still) < 8.);

        let start = Instant::now();
        let directory = std::env::temp_dir().join(format!("cut-pantallazo-{}", std::process::id()));
        let path = reference.save(&directory, "prueba")?;
        println!(
            "PNG: {:.1} MB en {:?}",
            std::fs::metadata(&path)?.len() as f64 / 1e6,
            start.elapsed()
        );
        // Es una imagen de la pantalla real: no se deja en el disco.
        std::fs::remove_dir_all(directory)?;
        assert!(!replay.stalled());
        Ok(())
    }
}
