//! Pantallazos en la Biblioteca: leerlos, recortarlos, guardarlos y copiarlos.
use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

use image::{RgbaImage, imageops};

use crate::{clip_name, replay::Result};

/// Lo más grande que se abre, ya descomprimido: una imagen de 11 500 × 11 500.
const MAX_BYTES: usize = 512 << 20;
/// Un recorte más chico casi siempre es un arrastre sin querer.
const MIN_CROP: u32 = 8;

pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn reader(path: &Path) -> Result<png::Reader<BufReader<File>>> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    decoder.set_limits(png::Limits { bytes: MAX_BYTES });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    Ok(decoder.read_info()?)
}

/// Ancho y alto, sin descomprimir la imagen.
pub fn size(path: &Path) -> Result<(u32, u32)> {
    let reader = reader(path)?;
    Ok(reader.info().size())
}

/// Una imagen en BGRA, como la quiere GPUI.
pub struct Photo(RgbaImage);

impl Photo {
    pub fn open(path: &Path) -> Result<Self> {
        let mut reader = reader(path)?;
        let (width, height) = reader.info().size();
        let bytes = reader
            .output_buffer_size()
            .filter(|bytes| {
                *bytes <= MAX_BYTES && width as usize * height as usize * 4 <= MAX_BYTES
            })
            .ok_or(tr!(
                "La imagen es demasiado grande.",
                "The image is too large."
            ))?;
        let mut raw = vec![0; bytes];
        let info = reader.next_frame(&mut raw)?;
        raw.truncate(info.buffer_size());
        let data: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => {
                for pixel in raw.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                raw
            }
            png::ColorType::Rgb => {
                let pixels = raw.as_chunks::<3>().0;
                pixels
                    .iter()
                    .flat_map(|p| [p[2], p[1], p[0], 255])
                    .collect()
            }
            png::ColorType::GrayscaleAlpha => {
                let pixels = raw.as_chunks::<2>().0;
                pixels
                    .iter()
                    .flat_map(|p| [p[0], p[0], p[0], p[1]])
                    .collect()
            }
            _ => raw.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        };
        Ok(Self(RgbaImage::from_raw(width, height, data).ok_or(
            tr!("La imagen está incompleta.", "The image is incomplete."),
        )?))
    }

    pub fn size(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    /// Una copia de `width` × `height`, o del tamaño original si se pide más grande.
    pub fn fitted(&self, width: u32, height: u32) -> RgbaImage {
        let (w, h) = self.size();
        if width >= w || height >= h {
            return self.0.clone();
        }
        imageops::thumbnail(&self.0, width.max(1), height.max(1))
    }

    /// La imagen entera centrada en una miniatura, sobre el fondo de las tarjetas.
    pub fn poster(&self, (width, height): (u32, u32)) -> RgbaImage {
        let (w, h) = self.size();
        let scale = (f64::from(width) / f64::from(w))
            .min(f64::from(height) / f64::from(h))
            .min(1.);
        let side = |v: u32, max: u32| ((f64::from(v) * scale).round() as u32).clamp(1, max);
        let small = self.fitted(side(w, width), side(h, height));
        let mut out = RgbaImage::from_pixel(width, height, image::Rgba([5, 5, 5, 255]));
        let at = |space: u32, used: u32| i64::from((space - used.min(space)) / 2);
        imageops::overlay(
            &mut out,
            &small,
            at(width, small.width()),
            at(height, small.height()),
        );
        out
    }

    pub fn cropped(&self, crop: Crop) -> Self {
        Self(
            imageops::crop_imm(&self.0, crop.left, crop.top, crop.width(), crop.height())
                .to_image(),
        )
    }

    fn encode(&self, out: impl Write) -> Result<()> {
        let pixels = self.0.as_raw().as_chunks::<4>().0;
        // Los pantallazos de Cut no tienen transparencia: sin ella el archivo pesa menos.
        let opaque = pixels.iter().all(|p| p[3] == 255);
        let mut encoder = png::Encoder::new(out, self.0.width(), self.0.height());
        encoder.set_color(if opaque {
            png::ColorType::Rgb
        } else {
            png::ColorType::Rgba
        });
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        let data: Vec<u8> = if opaque {
            pixels.iter().flat_map(|p| [p[2], p[1], p[0]]).collect()
        } else {
            pixels
                .iter()
                .flat_map(|p| [p[2], p[1], p[0], p[3]])
                .collect()
        };
        writer.write_image_data(&data)?;
        Ok(writer.finish()?)
    }

    /// Guarda la imagen como un archivo nuevo, sin reemplazar ninguno.
    pub fn save(&self, directory: &Path, name: &str) -> Result<PathBuf> {
        let (temporary, file) = clip_name::create_temporary_as(directory, name, "png")?;
        let mut out = BufWriter::new(file);
        let result = self
            .encode(&mut out)
            .and_then(|()| Ok(out.flush()?))
            .and_then(|()| {
                drop(out);
                Ok(clip_name::publish_as(&temporary, directory, name, "png")?)
            });
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    /// La imagen en los dos formatos que leen las aplicaciones al pegar.
    pub fn clipboard(&self) -> Result<Copied> {
        let mut png = Vec::new();
        self.encode(&mut png)?;
        Ok(Copied {
            png,
            dib: self.dib(),
        })
    }

    /// CF_DIB: cabecera BITMAPINFOHEADER y filas BGR de abajo arriba, alineadas a 4 bytes.
    fn dib(&self) -> Vec<u8> {
        let (width, height) = (self.0.width() as usize, self.0.height() as usize);
        let stride = (width * 3).next_multiple_of(4);
        let mut out = Vec::with_capacity(40 + stride * height);
        out.extend(40u32.to_le_bytes());
        out.extend((width as i32).to_le_bytes());
        out.extend((height as i32).to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(24u16.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(((stride * height) as u32).to_le_bytes());
        out.extend([0; 16]);
        for (i, row) in self.0.as_raw().chunks_exact(width * 4).rev().enumerate() {
            out.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            out.resize(40 + stride * (i + 1), 0);
        }
        out
    }
}

pub struct Copied {
    pub png: Vec<u8>,
    pub dib: Vec<u8>,
}

/// Qué parte del recorte se arrastra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Sides {
        left: bool,
        top: bool,
        right: bool,
        bottom: bool,
    },
    Whole,
    /// Dibuja un recorte nuevo.
    New,
}

/// La parte elegida de una imagen, en píxeles; `right` y `bottom` quedan fuera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Crop {
    pub fn whole((width, height): (u32, u32)) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    pub fn width(&self) -> u32 {
        self.right - self.left
    }

    pub fn height(&self) -> u32 {
        self.bottom - self.top
    }

    /// Qué toma un clic en `(x, y)`; `reach` es la distancia a un borde que todavía lo toma.
    pub fn grip(&self, (x, y): (f32, f32), reach: f32, size: (u32, u32)) -> Grip {
        let [left, top, right, bottom] =
            [self.left, self.top, self.right, self.bottom].map(|v| v as f32);
        let along = |v: f32, from: f32, to: f32| v >= from - reach && v <= to + reach;
        // De dos bordes a mano, el más cercano. Por dentro se toman desde más cerca si el
        // recorte es chico: en el medio siempre queda dónde moverlo.
        let nearest = |v: f32, from: f32, to: f32| {
            let inside = reach.min((to - from) / 4.);
            let (a, b) = (v - from, to - v);
            let near = |d: f32| d >= -reach && d <= inside;
            (near(a) && a <= b, near(b) && b < a)
        };
        if along(x, left, right) && along(y, top, bottom) {
            let (l, r) = nearest(x, left, right);
            let (t, b) = nearest(y, top, bottom);
            if l || r || t || b {
                return Grip::Sides {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                };
            }
            // Con toda la imagen elegida no hay adónde moverla.
            if *self != Self::whole(size) {
                return Grip::Whole;
            }
        }
        Grip::New
    }

    /// El recorte después de arrastrar `grip` desde `from` hasta `to`.
    pub fn dragged(
        &self,
        grip: Grip,
        from: (f32, f32),
        to: (f32, f32),
        (width, height): (u32, u32),
    ) -> Self {
        let min = (MIN_CROP.min(width), MIN_CROP.min(height));
        let shift = |v: u32, by: f32, low: u32, high: u32| {
            (v as f32 + by).round().clamp(low as f32, high as f32) as u32
        };
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        match grip {
            Grip::Sides {
                left,
                top,
                right,
                bottom,
            } => {
                let mut out = *self;
                if left {
                    out.left = shift(self.left, dx, 0, self.right - min.0);
                }
                if right {
                    out.right = shift(self.right, dx, self.left + min.0, width);
                }
                if top {
                    out.top = shift(self.top, dy, 0, self.bottom - min.1);
                }
                if bottom {
                    out.bottom = shift(self.bottom, dy, self.top + min.1, height);
                }
                out
            }
            Grip::Whole => {
                let left = shift(self.left, dx, 0, width - self.width());
                let top = shift(self.top, dy, 0, height - self.height());
                Self {
                    left,
                    top,
                    right: left + self.width(),
                    bottom: top + self.height(),
                }
            }
            Grip::New => {
                let span = |a: f32, b: f32, size: u32, min: u32| {
                    let edge = |v: f32| v.round().clamp(0., size as f32) as u32;
                    let low = edge(a.min(b)).min(size - min);
                    (low, edge(a.max(b)).max(low + min))
                };
                let (left, right) = span(from.0, to.0, width, min.0);
                let (top, bottom) = span(from.1, to.1, height, min.1);
                Self {
                    left,
                    top,
                    right,
                    bottom,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (200, 100);

    /// Cada píxel lleva su posición en el color.
    fn sample(width: u32, height: u32) -> Photo {
        Photo(RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([x as u8, y as u8, 7, 255])
        }))
    }

    #[test]
    fn guardar_un_recorte_conserva_los_pixeles() -> Result<()> {
        let directory = std::env::temp_dir().join(format!("cut-foto-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let crop = Crop {
            left: 20,
            top: 10,
            right: 51,
            bottom: 30,
        };
        let first = sample(200, 100)
            .cropped(crop)
            .save(&directory, "a_recorte")?;
        let second = sample(200, 100)
            .cropped(crop)
            .save(&directory, "a_recorte")?;
        assert_ne!(first, second);
        assert_eq!(size(&first)?, (31, 20));
        let back = Photo::open(&first)?;
        assert_eq!(back.0.get_pixel(0, 0).0, [20, 10, 7, 255]);
        assert_eq!(back.0.get_pixel(30, 19).0, [50, 29, 7, 255]);
        assert_eq!(std::fs::read_dir(&directory)?.count(), 2);
        std::fs::remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn la_copia_lleva_las_filas_de_abajo_arriba() {
        let dib = sample(3, 2).dib();
        // 3 píxeles de 3 bytes, alineados a 12.
        assert_eq!(dib.len(), 40 + 12 * 2);
        assert_eq!(dib[40..43], [0, 1, 7]);
        assert_eq!(dib[52..55], [0, 0, 7]);
        assert_eq!(dib[58..61], [2, 0, 7]);
    }

    #[test]
    fn la_miniatura_deja_la_imagen_entera() {
        let poster = sample(100, 200).poster((160, 90));
        assert_eq!(poster.dimensions(), (160, 90));
        assert_eq!(poster.get_pixel(0, 45).0, [5, 5, 5, 255]);
        assert_eq!(poster.get_pixel(80, 45).0[2], 7);
        // Una imagen chica no se agranda.
        let small = sample(10, 10).poster((160, 90));
        assert_eq!(small.get_pixel(60, 45).0, [5, 5, 5, 255]);
    }

    #[test]
    fn el_recorte_no_sale_de_la_imagen() {
        let crop = Crop {
            left: 50,
            top: 20,
            right: 150,
            bottom: 80,
        };
        let moved = crop.dragged(Grip::Whole, (100., 50.), (500., -500.), SIZE);
        assert_eq!((moved.left, moved.top, moved.right), (100, 0, 200));
        assert_eq!(moved.height(), 60);
        let left = Grip::Sides {
            left: true,
            top: false,
            right: false,
            bottom: false,
        };
        let squeezed = crop.dragged(left, (50., 50.), (190., 50.), SIZE);
        assert_eq!((squeezed.left, squeezed.right), (142, 150));
        let new = crop.dragged(Grip::New, (260., 90.), (120., 40.), SIZE);
        assert_eq!(
            (new.left, new.top, new.right, new.bottom),
            (120, 40, 200, 90)
        );
        let corner = crop.dragged(Grip::New, (200., 100.), (200., 100.), SIZE);
        assert_eq!((corner.width(), corner.height()), (8, 8));
    }

    #[test]
    fn el_clic_toma_bordes_interior_o_nada() {
        let crop = Crop {
            left: 50,
            top: 20,
            right: 150,
            bottom: 80,
        };
        assert_eq!(
            crop.grip((52., 81.), 6., SIZE),
            Grip::Sides {
                left: true,
                top: false,
                right: false,
                bottom: true
            }
        );
        assert_eq!(crop.grip((100., 50.), 6., SIZE), Grip::Whole);
        assert_eq!(crop.grip((10., 50.), 6., SIZE), Grip::New);
        assert_eq!(Crop::whole(SIZE).grip((100., 50.), 6., SIZE), Grip::New);
    }
}
