//! Dibuja los textos del montaje con DirectWrite. La vista previa y la exportación usan
//! el mismo dibujo, así el texto queda igual en las dos.
use windows::{
    Win32::{
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
                },
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Factory,
                ID2D1RenderTarget,
            },
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
                WICBitmapCacheOnLoad,
            },
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{HSTRING, Interface, w},
};

use super::items::{Font, SIZES, Text};
use crate::{native_ui::fonts::EMBEDDED_FONTS, replay::Result};

/// Un texto ya dibujado: BGRA con el color multiplicado por la opacidad.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Aire alrededor del fondo, donde solo hay sombra.
    pub halo: u32,
    pub data: Vec<u8>,
}

/// Lo que cambia el dibujo de un texto; moverlo no obliga a dibujarlo otra vez.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    text: String,
    color: u32,
    size: usize,
    font: Font,
    back: bool,
    /// Ancho de la imagen donde va, en píxeles.
    canvas: u32,
}

impl Look {
    pub fn new(text: &Text, canvas: u32) -> Self {
        Self {
            text: text.text.clone(),
            color: text.color,
            size: text.size.min(SIZES.len() - 1),
            font: text.font,
            back: text.back,
            canvas,
        }
    }
}

/// Si el color es oscuro, su fondo tiene que ser claro.
fn dark(color: u32) -> bool {
    let part = |shift: u32| {
        let v = f64::from((color >> shift) & 255) / 255.;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) < 0.25
}

pub(super) fn solid(color: u32, a: f32) -> D2D1_COLOR_F {
    let part = |shift: u32| ((color >> shift) & 255) as f32 / 255.;
    D2D1_COLOR_F {
        r: part(16),
        g: part(8),
        b: part(0),
        a,
    }
}

pub struct Writer {
    write: IDWriteFactory5,
    draw: ID2D1Factory,
    wic: IWICImagingFactory,
    fonts: Option<IDWriteFontCollection1>,
    memory: IDWriteInMemoryFontFileLoader,
}

impl Writer {
    pub fn new() -> Result<Self> {
        unsafe {
            // Compartida: Direct2D vuelve a buscar las letras en la suya, y con una aislada no
            // encontraría las de Cut.
            let write: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let memory = write.CreateInMemoryFontFileLoader()?;
            write.RegisterFontFileLoader(&memory)?;
            let builder = write.CreateFontSetBuilder()?;
            for bytes in EMBEDDED_FONTS {
                let file = memory.CreateInMemoryFontFileReference(
                    &write,
                    bytes.as_ptr().cast(),
                    u32::try_from(bytes.len())?,
                    None,
                )?;
                builder.AddFontFile(&file)?;
            }
            let fonts = if EMBEDDED_FONTS.is_empty() {
                None
            } else {
                Some(write.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?)
            };
            Ok(Self {
                draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                fonts,
                write,
                memory,
            })
        }
    }

    pub(super) fn format(&self, font: Font, size: f32) -> Result<IDWriteTextFormat> {
        let (names, fallback, weight) = match font {
            Font::Title => (
                ["Bricolage Grotesque 14pt", "Bricolage Grotesque"],
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_BOLD,
            ),
            Font::Mono => (
                ["Martian Mono", "Martian Mono"],
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
            ),
        };
        unsafe {
            let found = self.fonts.as_ref().and_then(|fonts| {
                names.into_iter().map(HSTRING::from).find_map(|name| {
                    let (mut index, mut exists) = (0, false.into());
                    fonts
                        .FindFamilyName(&name, &mut index, &mut exists)
                        .ok()
                        .filter(|()| exists.as_bool())
                        .map(|()| (fonts.cast::<IDWriteFontCollection>().ok(), name))
                })
            });
            let create = |name: &HSTRING, fonts: Option<&IDWriteFontCollection>| {
                self.write.CreateTextFormat(
                    name,
                    fonts,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("es"),
                )
            };
            let format = match &found {
                Some((fonts, name)) => create(name, fonts.as_ref())?,
                None => create(&fallback.to_hstring(), None)?,
            };
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            Ok(format)
        }
    }

    /// Una imagen transparente con lo que dibuje `draw`.
    pub(super) fn surface(
        &self,
        width: u32,
        height: u32,
        draw: impl FnOnce(&ID2D1RenderTarget) -> Result<()>,
    ) -> Result<Vec<u8>> {
        unsafe {
            let bitmap = self.wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let target = self.draw.CreateWicBitmapRenderTarget(
                &bitmap,
                &D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                    ..Default::default()
                },
            )?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(Some(&solid(0, 0.)));
            let drawn = draw(&target);
            target.EndDraw(None, None)?;
            drawn?;
            let row = width * 4;
            let mut data = vec![0u8; (row * height) as usize];
            bitmap.CopyPixels(std::ptr::null(), row, &mut data)?;
            Ok(data)
        }
    }

    pub fn paint(&self, look: &Look) -> Result<Picture> {
        let size = (look.canvas as f32 * SIZES[look.size].0 as f32).max(4.);
        // Un espacio conserva el alto cuando el texto todavía está vacío.
        let text = if look.text.trim().is_empty() {
            " "
        } else {
            &look.text
        };
        let letters: Vec<u16> = text.encode_utf16().collect();
        let format = self.format(look.font, size)?;
        unsafe {
            let (across, down) = (size * 0.5, size * 0.12);
            // Un texto largo baja de línea antes de salirse de la imagen.
            let room = (look.canvas as f32 * 0.94 - 2. * across).max(size);
            let layout = self
                .write
                .CreateTextLayout(&letters, &format, room, 10_000.)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            // Un punto de holgura para que al dibujar no cambie dónde baja de línea.
            let inner = metrics.widthIncludingTrailingWhitespace.min(room).ceil() + 1.;
            // Sin fondo, la sombra necesita aire alrededor.
            let halo = if look.back { 1. } else { (size * 0.35).ceil() };
            let width = (inner + 2. * (across + halo)).ceil();
            let height = (metrics.height + 2. * (down + halo)).ceil();
            let (width, height) = ((width as u32).clamp(2, 16_000), (height as u32).max(2));
            let mut data = self.surface(width, height, |target| {
                let ink = target.CreateSolidColorBrush(&solid(look.color, 1.), None)?;
                if look.back {
                    let shade = if dark(look.color) {
                        solid(0xFAFAF7, 0.86)
                    } else {
                        solid(0x080808, 0.62)
                    };
                    let radius = size * 0.22;
                    target.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: halo,
                                top: halo,
                                right: width as f32 - halo,
                                bottom: height as f32 - halo,
                            },
                            radiusX: radius,
                            radiusY: radius,
                        },
                        &target.CreateSolidColorBrush(&shade, None)?,
                    );
                }
                target.DrawText(
                    &letters,
                    &format,
                    &D2D_RECT_F {
                        left: halo + across,
                        top: halo + down,
                        right: halo + across + inner,
                        bottom: 10_000.,
                    },
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                Ok(())
            })?;
            if !look.back {
                shadow(&mut data, width as usize, height as usize, size);
            }
            Ok(Picture {
                width,
                height,
                halo: halo as u32,
                data,
            })
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.write.UnregisterFontFileLoader(&self.memory);
        }
    }
}

/// Sombra suave detrás de las letras para que se lean sobre cualquier escena.
fn shadow(data: &mut [u8], width: usize, height: usize, size: f32) {
    let radius = ((size * 0.11) as usize).max(1);
    let drop = (size * 0.04).round() as usize;
    let mut mask: Vec<f32> = (0..width * height)
        .map(|i| f32::from(data[i * 4 + 3]) / 255.)
        .collect();
    // Dos pasadas de promedio en cada eje se parecen mucho a un desenfoque gaussiano.
    for _ in 0..2 {
        mask = blur(&mask, width, height, radius, false);
        mask = blur(&mask, width, height, radius, true);
    }
    for y in 0..height {
        for x in 0..width {
            let under = y
                .checked_sub(drop)
                .map_or(0., |above| mask[above * width + x]);
            let shade = (under * 1.6).min(1.) * 0.7;
            let pixel = &mut data[(y * width + x) * 4..][..4];
            let alpha = f32::from(pixel[3]) / 255.;
            // Negro debajo: solo suma opacidad.
            pixel[3] = ((alpha + shade * (1. - alpha)) * 255.).round() as u8;
        }
    }
}

fn blur(from: &[f32], width: usize, height: usize, radius: usize, vertical: bool) -> Vec<f32> {
    let mut out = vec![0.; from.len()];
    let (lines, length) = if vertical {
        (width, height)
    } else {
        (height, width)
    };
    let index = |line: usize, i: usize| {
        if vertical {
            i * width + line
        } else {
            line * width + i
        }
    };
    let full = (2 * radius + 1) as f32;
    for line in 0..lines {
        let mut sum: f32 = (0..radius.min(length)).map(|i| from[index(line, i)]).sum();
        for i in 0..length {
            if i + radius < length {
                sum += from[index(line, i + radius)];
            }
            if i > radius {
                sum -= from[index(line, i - radius - 1)];
            }
            out[index(line, i)] = sum / full;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(text: &str, back: bool, canvas: u32) -> Look {
        Look {
            text: text.into(),
            color: 0xFF5B14,
            size: 1,
            font: Font::Title,
            back,
            canvas,
        }
    }

    #[test]
    fn el_texto_se_dibuja_con_su_color_y_crece_con_la_imagen() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let small = writer.paint(&look("ACE CON DEAGLE", true, 960)).unwrap();
        let large = writer.paint(&look("ACE CON DEAGLE", true, 1920)).unwrap();
        let ratio = f64::from(large.width) / f64::from(small.width);
        assert!((ratio - 2.).abs() < 0.05, "{ratio}");
        // Letras naranjas opacas y fondo oscuro translúcido.
        let pixels = || large.data.as_chunks::<4>().0.iter();
        assert!(pixels().any(|p| p == &[0x14, 0x5B, 0xFF, 0xFF]));
        let center = ((large.height / 2) * large.width + large.width / 60) as usize * 4;
        assert!((150..170).contains(&large.data[center + 3]));
        // Esquinas redondeadas.
        assert_eq!(large.data[3], 0);
        // Nunca hay más color que opacidad.
        assert!(pixels().all(|p| p[..3].iter().all(|c| *c <= p[3])));
        let letters = writer.paint(&look("Ñandú", true, 1920)).unwrap();
        assert!(letters.width < large.width && letters.height == large.height);
        let long = writer
            .paint(&look(&"palabra ".repeat(7), true, 1080))
            .unwrap();
        let short = writer.paint(&look("palabra", true, 1080)).unwrap();
        assert!(long.width <= 1080 && long.height > short.height * 3 / 2);
    }

    #[test]
    fn cada_letra_elegida_se_dibuja_distinta() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let width = |font| {
            let look = Look {
                font,
                ..look("TU TEXTO WMI", true, 1920)
            };
            writer.paint(&look).unwrap().width
        };
        assert_ne!(width(Font::Title), width(Font::Mono));
    }

    #[test]
    fn sin_fondo_lleva_sombra_y_vacio_no_falla() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let plain = writer.paint(&look("GG", false, 1920)).unwrap();
        let soft = plain
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 8 && p[3] < 160 && p[..3] == [0, 0, 0])
            .count();
        assert!(soft > 200, "{soft}");
        writer.paint(&look("", true, 1920)).unwrap();
        assert!(dark(0x111110) && !dark(0xFFD23F));
    }
}
