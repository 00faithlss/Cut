//! Draws a decoded picture the way the export will show it.
use windows::{
    Win32::Graphics::{
        Direct3D::{
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D, Fxc::D3DCompile,
            ID3DBlob, ID3DInclude,
        },
        Direct3D11::*,
        Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
        },
    },
    core::{PCSTR, s},
};

use super::{
    model::{Bars, Fit, Framing},
    video::{describe, texture},
};
use crate::replay::Result;

/// How to draw one picture, in fractions of the visible source and of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub source: (f64, f64, f64, f64),
    pub place: (f64, f64, f64, f64),
    pub blur: bool,
    pub black: f64,
    /// Grey level of the black (the preview's black is a little lighter).
    pub ground: f64,
}

pub const WHOLE: (f64, f64, f64, f64) = (0., 0., 1., 1.);

impl View {
    pub fn on_canvas(framing: &Framing, source: (u32, u32), canvas: (u32, u32)) -> Self {
        let mut view = Self::output(framing, source);
        if !framing.changed() {
            let target = f64::from(canvas.0) / f64::from(canvas.1);
            let from = f64::from(source.0) / f64::from(source.1);
            let w = (from / target).min(1.);
            let h = (target / from).min(1.);
            view.place = ((1. - w) / 2., (1. - h) / 2., w, h);
        }
        view
    }
    pub fn plain(ground: f64) -> Self {
        Self {
            source: WHOLE,
            place: WHOLE,
            blur: false,
            black: 0.,
            ground,
        }
    }

    /// What the exported picture shows.
    pub fn output(framing: &Framing, source: (u32, u32)) -> Self {
        let mut view = Self::plain(0.);
        if !framing.changed() {
            return view;
        }
        match framing.fit {
            Fit::Crop => view.source = framing.crop_box(source),
            Fit::Whole => {
                let target = framing.aspect(source);
                let from = f64::from(source.0) / f64::from(source.1);
                let (w, h) = if target < from {
                    (1., target / from)
                } else {
                    (from / target, 1.)
                };
                view.place = ((1. - w) / 2., (1. - h) / 2., w, h);
                view.blur = framing.bars == Bars::Blur;
            }
            // La imagen entera ocupa toda la salida, aunque se deforme.
            Fit::Stretch => {}
        }
        view
    }

    /// What the preview shows: while cropping it keeps the whole picture, because the
    /// crop frame is drawn over it.
    #[cfg(test)]
    pub fn preview(framing: &Framing, source: (u32, u32)) -> Self {
        let mut view = if framing.changed() && framing.fit == Fit::Crop {
            Self::plain(0.)
        } else {
            Self::output(framing, source)
        };
        view.ground = 5. / 255.;
        view
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    source: [f32; 4],
    place: [f32; 4],
    limit: [f32; 4],
    blur: f32,
    black: f32,
    ground: f32,
    taps: f32,
}

struct Target {
    size: (u32, u32),
    texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
}

pub struct Compositor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    target: Option<Target>,
    /// A tiny copy of the picture, the base of the blurred background.
    soft: Option<(Target, ID3D11ShaderResourceView)>,
    planes: Option<(ID3D11Texture2D, [Option<ID3D11ShaderResourceView>; 2])>,
}

impl Compositor {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let mut vertex = None;
            let code = compile(s!("vertex"), s!("vs_5_0"))?;
            device.CreateVertexShader(
                bytes(&code),
                None::<&ID3D11ClassLinkage>,
                Some(&mut vertex),
            )?;
            let mut pixel = None;
            let code = compile(s!("pixel"), s!("ps_5_0"))?;
            device.CreatePixelShader(
                bytes(&code),
                None::<&ID3D11ClassLinkage>,
                Some(&mut pixel),
            )?;
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut constants = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            Ok(Self {
                device: device.clone(),
                context: device.GetImmediateContext()?,
                vertex: vertex.ok_or("Falta el shader de vértices del editor.")?,
                pixel: pixel.ok_or("Falta el shader del editor.")?,
                sampler: sampler.ok_or("Falta el muestreador del editor.")?,
                constants: constants.ok_or("Falta el búfer del editor.")?,
                target: None,
                soft: None,
                planes: None,
            })
        }
    }

    fn surface(&self, size: (u32, u32)) -> Result<Target> {
        let mut desc = describe(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM);
        desc.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let color = texture(&self.device, &desc)?;
        desc.BindFlags = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let staging = texture(&self.device, &desc)?;
        let mut view = None;
        unsafe {
            self.device
                .CreateRenderTargetView(&color, None, Some(&mut view))?;
        }
        Ok(Target {
            size,
            texture: color,
            view: view.ok_or("No se pudo preparar la imagen.")?,
            staging,
        })
    }

    fn planes(
        &mut self,
        picture: &ID3D11Texture2D,
    ) -> Result<[Option<ID3D11ShaderResourceView>; 2]> {
        if let Some((known, views)) = &self.planes
            && known == picture
        {
            return Ok(views.clone());
        }
        let view = |format: DXGI_FORMAT| -> Result<Option<ID3D11ShaderResourceView>> {
            let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let mut view = None;
            unsafe {
                self.device
                    .CreateShaderResourceView(picture, Some(&desc), Some(&mut view))?;
            }
            Ok(view)
        };
        let views = [view(DXGI_FORMAT_R8_UNORM)?, view(DXGI_FORMAT_R8G8_UNORM)?];
        self.planes = Some((picture.clone(), views.clone()));
        Ok(views)
    }

    /// Draw `picture` (NV12, `coded` pixels of which `visible` are the image).
    pub fn draw(
        &mut self,
        picture: &ID3D11Texture2D,
        coded: (u32, u32),
        visible: (u32, u32),
        view: &View,
        size: (u32, u32),
    ) -> Result<ID3D11Texture2D> {
        let planes = self.planes(picture)?;
        let mut soft = None;
        if view.blur {
            if self.soft.is_none() {
                let target = self.surface((128, 72))?;
                let mut read = None;
                unsafe {
                    self.device
                        .CreateShaderResourceView(&target.texture, None, Some(&mut read))?;
                }
                let read = read.ok_or("No se pudo preparar el fondo.")?;
                self.soft = Some((target, read));
            }
            if let Some((target, read)) = &self.soft {
                let small = View::plain(0.);
                self.pass(target, &planes, None, coded, visible, &small);
                soft = Some(read.clone());
            }
        }
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.target = Some(self.surface(size)?);
        }
        let target = self.target.as_ref().ok_or("Todavía no hay imagen.")?;
        self.pass(target, &planes, soft, coded, visible, view);
        Ok(target.texture.clone())
    }

    fn pass(
        &self,
        target: &Target,
        planes: &[Option<ID3D11ShaderResourceView>; 2],
        soft: Option<ID3D11ShaderResourceView>,
        coded: (u32, u32),
        visible: (u32, u32),
        view: &View,
    ) {
        let size = target.size;
        let scale = (
            f64::from(visible.0) / f64::from(coded.0),
            f64::from(visible.1) / f64::from(coded.1),
        );
        let reduce = (view.source.2 * f64::from(visible.0) / (view.place.2 * f64::from(size.0)))
            .max(view.source.3 * f64::from(visible.1) / (view.place.3 * f64::from(size.1)));
        let four = |v: (f64, f64, f64, f64)| [v.0 as f32, v.1 as f32, v.2 as f32, v.3 as f32];
        let constants = Constants {
            source: four((
                view.source.0 * scale.0,
                view.source.1 * scale.1,
                view.source.2 * scale.0,
                view.source.3 * scale.1,
            )),
            place: four(view.place),
            limit: [
                ((f64::from(visible.0) - 0.5) / f64::from(coded.0)) as f32,
                ((f64::from(visible.1) - 0.5) / f64::from(coded.1)) as f32,
                size.0 as f32,
                size.1 as f32,
            ],
            blur: f32::from(u8::from(soft.is_some())),
            black: view.black as f32,
            ground: view.ground as f32,
            taps: reduce.ceil().clamp(1., 16.) as f32,
        };
        unsafe {
            let context = &self.context;
            context.UpdateSubresource(
                &self.constants,
                0,
                None,
                (&raw const constants).cast(),
                0,
                0,
            );
            context.OMSetRenderTargets(Some(&[Some(target.view.clone())]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size.0 as f32,
                Height: size.1 as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[planes[0].clone(), planes[1].clone(), soft]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None]));
            context.OMSetRenderTargets(None, None);
        }
    }
    /// The last drawn image as tightly packed BGRA rows.
    pub fn pixels(&self) -> Result<(u32, u32, Vec<u8>)> {
        let target = self.target.as_ref().ok_or("Todavía no hay imagen.")?;
        let (w, h) = target.size;
        let row = w as usize * 4;
        // Sin rellenar con ceros: cada byte se sobrescribe enseguida.
        let mut out = Vec::with_capacity(row * h as usize);
        unsafe {
            self.context.CopyResource(&target.staging, &target.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&target.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let base = mapped.pData.cast::<u8>();
            if mapped.RowPitch as usize == row {
                // Filas contiguas: una sola copia.
                out.extend_from_slice(std::slice::from_raw_parts(base, row * h as usize));
            } else {
                for y in 0..h as usize {
                    let from = base.add(y * mapped.RowPitch as usize);
                    out.extend_from_slice(std::slice::from_raw_parts(from, row));
                }
            }
            self.context.Unmap(&target.staging, 0);
        }
        Ok((w, h, out))
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let text = include_bytes!("compose.hlsl");
    let mut blob = None;
    let mut errors = None;
    let result = unsafe {
        D3DCompile(
            text.as_ptr().cast(),
            text.len(),
            PCSTR::null(),
            None,
            None::<&ID3DInclude>,
            entry,
            target,
            0,
            0,
            &mut blob,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let detail = errors.map_or_else(String::new, |e: ID3DBlob| {
            String::from_utf8_lossy(bytes(&e)).into_owned()
        });
        return Err(format!("Shader del editor: {error} {detail}").into());
    }
    blob.ok_or_else(|| "El shader del editor quedó vacío.".into())
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_salida_recorta_o_pone_franjas_segun_la_proporcion() {
        let source = (1920, 1080);
        let mut f = Framing::default();
        assert_eq!(View::output(&f, source), View::plain(0.));
        f.pick(1);
        let crop = View::output(&f, source);
        assert_eq!(crop.place, WHOLE);
        assert!((crop.source.2 - 0.31640625).abs() < 1e-9);
        // The preview shows everything while the frame is dragged over it.
        assert_eq!(View::preview(&f, source).source, WHOLE);
        f.fit = Fit::Whole;
        let bars = View::output(&f, source);
        assert_eq!(bars.source, WHOLE);
        assert!(bars.blur);
        assert!((bars.place.3 - 0.31640625).abs() < 1e-9);
        f.bars = Bars::Black;
        f.pick(6);
        let wide = View::output(&f, source);
        assert!(!wide.blur);
        assert!(wide.place.2 < 1. && (wide.place.3 - 1.).abs() < 1e-9);
    }

    #[test]
    fn estirar_muestra_todo_sin_recortes_ni_franjas() {
        let source = (1920, 1080);
        let mut f = Framing::default();
        f.pick(1);
        f.fit = Fit::Stretch;
        let view = View::output(&f, source);
        assert_eq!((view.source, view.place, view.blur), (WHOLE, WHOLE, false));
        // La salida mantiene la proporción elegida, no la del clip.
        assert_eq!(f.dims(1080, source), (1080, 1920));
        assert_eq!(View::on_canvas(&f, source, (1080, 1920)).place, WHOLE);
    }
}
