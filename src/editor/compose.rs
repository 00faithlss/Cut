//! Draws a decoded picture the way the export will show it.
use windows::{
    Win32::Graphics::{
        Direct3D::{
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            D3D_SRV_DIMENSION_TEXTURE2D, Fxc::D3DCompile, ID3DBlob, ID3DInclude,
        },
        Direct3D11::*,
        Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
        },
    },
    core::{PCSTR, s},
};

use super::{
    items::Text,
    model::{Bars, Fit, Framing, Tone},
    overlay::{Board, Layers, Overlay},
    text::{Look, Writer},
    video::{describe, texture},
};
use crate::replay::Result;

/// How to draw one picture, in fractions of the visible source and of the output.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct View {
    pub source: (f64, f64, f64, f64),
    pub place: (f64, f64, f64, f64),
    /// Part of the output that fills the screen: smaller than `WHOLE` with a zoom.
    pub window: (f64, f64, f64, f64),
    pub blur: bool,
    pub black: f64,
    /// Grey level of the black (the preview's black is a little lighter).
    pub ground: f64,
    #[serde(default, skip_serializing_if = "Tone::neutral")]
    pub tone: Tone,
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
            window: WHOLE,
            blur: false,
            black: 0.,
            ground,
            tone: Tone::default(),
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
    window: [f32; 4],
    limit: [f32; 4],
    blur: f32,
    black: f32,
    ground: f32,
    taps: f32,
    tone: [f32; 4],
}

struct Target {
    size: (u32, u32),
    texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    /// Para leer la imagen desde la CPU. La captura no la lee y no la necesita.
    staging: Option<ID3D11Texture2D>,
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
    /// Solo existe si hay algo que dibujar encima.
    labels: Option<Labels>,
}

struct Labels {
    writer: Writer,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    blend: ID3D11BlendState,
    known: Vec<(Drawing, Label)>,
    keyboard: Option<Layers>,
}

/// Lo que se dibuja encima de la imagen.
#[derive(PartialEq)]
enum Drawing {
    Text(Look),
    Keys(Board),
}

#[derive(Clone)]
struct Label {
    size: (u32, u32),
    halo: u32,
    view: ID3D11ShaderResourceView,
}

/// Cuántos dibujos se conservan: de sobra para los que están a la vista.
const KEPT_LABELS: usize = 24;

impl Labels {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let (mut vertex, mut pixel, mut blend) = (None, None, None);
        let mut desc = D3D11_BLEND_DESC::default();
        desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        unsafe {
            let code = compile(s!("label_vertex"), s!("vs_5_0"))?;
            device.CreateVertexShader(
                bytes(&code),
                None::<&ID3D11ClassLinkage>,
                Some(&mut vertex),
            )?;
            let code = compile(s!("label_pixel"), s!("ps_5_0"))?;
            device.CreatePixelShader(
                bytes(&code),
                None::<&ID3D11ClassLinkage>,
                Some(&mut pixel),
            )?;
            device.CreateBlendState(&desc, Some(&mut blend))?;
        }
        Ok(Self {
            writer: Writer::new()?,
            vertex: vertex.ok_or(tr!(
                "Falta el shader de los textos.",
                "The text shader is missing."
            ))?,
            pixel: pixel.ok_or(tr!(
                "Falta el shader de los textos.",
                "The text shader is missing."
            ))?,
            blend: blend.ok_or(tr!(
                "Falta la mezcla de los textos.",
                "The text blend state is missing."
            ))?,
            known: Vec::new(),
            keyboard: None,
        })
    }

    fn get(&mut self, device: &ID3D11Device, look: Drawing) -> Result<Label> {
        if let Some(i) = self.known.iter().position(|(known, _)| *known == look) {
            // Lo último en usarse va al final: así las combinaciones de teclas, que cambian
            // todo el tiempo, no desalojan los textos.
            let known = self.known.remove(i);
            let label = known.1.clone();
            self.known.push(known);
            return Ok(label);
        }
        let picture = match &look {
            Drawing::Text(look) => self.writer.paint(look)?,
            Drawing::Keys(board) => self.writer.assemble(board, &mut self.keyboard)?,
        };
        let mut desc = describe(picture.width, picture.height, DXGI_FORMAT_B8G8R8A8_UNORM);
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: picture.data.as_ptr().cast(),
            SysMemPitch: picture.width * 4,
            SysMemSlicePitch: 0,
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
            let texture = texture.ok_or(tr!(
                "No se pudo preparar el texto.",
                "Couldn't prepare the text."
            ))?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
        }
        let label = Label {
            size: (picture.width, picture.height),
            halo: picture.halo,
            view: view.ok_or(tr!(
                "No se pudo preparar el texto.",
                "Couldn't prepare the text."
            ))?,
        };
        if self.known.len() >= KEPT_LABELS {
            self.known.remove(0);
        }
        self.known.push((look, label.clone()));
        Ok(label)
    }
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
                vertex: vertex.ok_or(tr!(
                    "Falta el shader de vértices del editor.",
                    "The editor's vertex shader is missing."
                ))?,
                pixel: pixel.ok_or(tr!(
                    "Falta el shader del editor.",
                    "The editor's shader is missing."
                ))?,
                sampler: sampler.ok_or(tr!(
                    "Falta el muestreador del editor.",
                    "The editor's sampler is missing."
                ))?,
                constants: constants.ok_or(tr!(
                    "Falta el búfer del editor.",
                    "The editor's buffer is missing."
                ))?,
                target: None,
                soft: None,
                planes: None,
                labels: None,
            })
        }
    }

    fn surface(&self, size: (u32, u32)) -> Result<Target> {
        let mut desc = describe(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM);
        desc.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let color = texture(&self.device, &desc)?;
        let mut view = None;
        unsafe {
            self.device
                .CreateRenderTargetView(&color, None, Some(&mut view))?;
        }
        Ok(Target {
            size,
            texture: color,
            view: view.ok_or(tr!(
                "No se pudo preparar la imagen.",
                "Couldn't prepare the image."
            ))?,
            staging: None,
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
                let read = read.ok_or(tr!(
                    "No se pudo preparar el fondo.",
                    "Couldn't prepare the background."
                ))?;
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
        let target = self
            .target
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?;
        self.pass(target, &planes, soft, coded, visible, view);
        Ok(target.texture.clone())
    }

    /// Escribe los textos sobre la última imagen y devuelve dónde quedó cada uno, en
    /// fracciones de la salida.
    pub fn write(&mut self, texts: &[Text], black: f64) -> Result<Vec<(f64, f64, f64, f64)>> {
        let size = self
            .target
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?
            .size;
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let mut boxes = Vec::with_capacity(texts.len());
        for text in texts {
            let label = self.label(Drawing::Text(Look::new(text, size.0)))?;
            let (wide, high) = (f64::from(label.size.0), f64::from(label.size.1));
            // En píxeles enteros las letras quedan nítidas.
            let mut left = (text.x * w - wide / 2.).round();
            let mut top = (text.y * h - high / 2.).round();
            let mut halo = f64::from(label.halo);
            let (mut wide, mut high) = (wide, high);
            let mut alpha = 1.;
            if let Some(pose) = text.pose {
                alpha = pose.alpha;
                left += wide * (1. - pose.scale) / 2.;
                top += high * (1. - pose.scale) / 2. + pose.drop * h;
                (wide, high, halo) = (wide * pose.scale, high * pose.scale, halo * pose.scale);
            }
            boxes.push((
                (left + halo) / w,
                (top + halo) / h,
                (wide - 2. * halo) / w,
                (high - 2. * halo) / h,
            ));
            self.stamp(&label, (left, top, wide, high), black, alpha)?;
        }
        Ok(boxes)
    }

    /// Una copia de `image` (BGRA) con las teclas y el mouse encima, para la captura.
    pub fn over(
        &mut self,
        image: &ID3D11Texture2D,
        size: (u32, u32),
        keys: (Overlay, u32),
    ) -> Result<ID3D11Texture2D> {
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.target = Some(self.surface(size)?);
        }
        let copy = &self
            .target
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?
            .texture;
        let copy = copy.clone();
        unsafe { self.context.CopyResource(&copy, image) };
        self.keys(keys, 0.)?;
        Ok(copy)
    }

    /// Dibuja las teclas y el mouse sobre la última imagen.
    pub fn keys(&mut self, (overlay, pressed): (Overlay, u32), black: f64) -> Result<()> {
        let size = self
            .target
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?
            .size;
        let label = self.label(Drawing::Keys(overlay.board(pressed, size)))?;
        let (left, top) = overlay.corner(size, label.size);
        let (wide, high) = (f64::from(label.size.0), f64::from(label.size.1));
        self.stamp(&label, (left, top, wide, high), black, 1.)
    }

    fn label(&mut self, drawing: Drawing) -> Result<Label> {
        if self.labels.is_none() {
            self.labels = Some(Labels::new(&self.device)?);
        }
        let labels = self
            .labels
            .as_mut()
            .ok_or(tr!("No hay dibujos.", "There are no drawings."))?;
        labels.get(&self.device, drawing)
    }

    /// Pega un dibujo en un rectángulo de la salida, en píxeles.
    fn stamp(
        &self,
        label: &Label,
        (left, top, wide, high): (f64, f64, f64, f64),
        black: f64,
        alpha: f64,
    ) -> Result<()> {
        let target = self
            .target
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?;
        let labels = self
            .labels
            .as_ref()
            .ok_or(tr!("No hay dibujos.", "There are no drawings."))?;
        let (w, h) = (f64::from(target.size.0), f64::from(target.size.1));
        let constants = Constants {
            source: [0.; 4],
            place: [
                (left / w) as f32,
                (top / h) as f32,
                (wide / w) as f32,
                (high / h) as f32,
            ],
            window: [0.; 4],
            limit: [0.; 4],
            blur: 0.,
            black: (1. - (1. - black) * alpha) as f32,
            ground: 0.,
            taps: 1.,
            tone: [0.; 4],
        };
        unsafe {
            let context = &self.context;
            Self::begin(
                (&self.context, &self.constants, &self.sampler),
                target,
                &constants,
            );
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.OMSetBlendState(&labels.blend, None, u32::MAX);
            context.VSSetShader(&labels.vertex, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetShader(&labels.pixel, None);
            context.PSSetShaderResources(0, Some(&[None, None, Some(label.view.clone())]));
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None]));
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    /// Lo común a cada dibujo: dónde, con qué constantes y cómo se muestrea.
    unsafe fn begin(
        (context, buffer, sampler): (&ID3D11DeviceContext, &ID3D11Buffer, &ID3D11SamplerState),
        target: &Target,
        constants: &Constants,
    ) {
        unsafe {
            context.UpdateSubresource(buffer, 0, None, (&raw const *constants).cast(), 0, 0);
            context.OMSetRenderTargets(Some(&[Some(target.view.clone())]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: target.size.0 as f32,
                Height: target.size.1 as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            context.IASetInputLayout(None);
            context.PSSetConstantBuffers(0, Some(&[Some(buffer.clone())]));
            context.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
        }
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
        let along = |source: f64, visible: u32, place: f64, window: f64, size: u32| {
            source * f64::from(visible) * window / (place * f64::from(size))
        };
        let reduce = along(
            view.source.2,
            visible.0,
            view.place.2,
            view.window.2,
            size.0,
        )
        .max(along(
            view.source.3,
            visible.1,
            view.place.3,
            view.window.3,
            size.1,
        ));
        let four = |v: (f64, f64, f64, f64)| [v.0 as f32, v.1 as f32, v.2 as f32, v.3 as f32];
        let constants = Constants {
            source: four((
                view.source.0 * scale.0,
                view.source.1 * scale.1,
                view.source.2 * scale.0,
                view.source.3 * scale.1,
            )),
            place: four(view.place),
            window: four(view.window),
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
            tone: [
                view.tone.light as f32 / 100.,
                view.tone.contrast as f32 / 100.,
                view.tone.color as f32 / 100.,
                0.,
            ],
        };
        unsafe {
            let context = &self.context;
            Self::begin(
                (&self.context, &self.constants, &self.sampler),
                target,
                &constants,
            );
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetShaderResources(0, Some(&[planes[0].clone(), planes[1].clone(), soft]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None]));
            context.OMSetRenderTargets(None, None);
        }
    }
    /// The last drawn image as tightly packed BGRA rows.
    pub fn pixels(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let target = self
            .target
            .as_mut()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?;
        let (w, h) = target.size;
        if target.staging.is_none() {
            let mut desc = describe(w, h, DXGI_FORMAT_B8G8R8A8_UNORM);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            target.staging = Some(texture(&self.device, &desc)?);
        }
        let staging = target
            .staging
            .as_ref()
            .ok_or(tr!("Todavía no hay imagen.", "There's no image yet."))?;
        let row = w as usize * 4;
        // Sin rellenar con ceros: cada byte se sobrescribe enseguida.
        let mut out = Vec::with_capacity(row * h as usize);
        unsafe {
            self.context.CopyResource(staging, &target.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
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
            self.context.Unmap(staging, 0);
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
        return Err(trf!(
            "Shader del editor: {error} {detail}",
            "Editor shader: {error} {detail}"
        )
        .into());
    }
    blob.ok_or_else(|| {
        tr!(
            "El shader del editor quedó vacío.",
            "The editor's shader is empty."
        )
        .into()
    })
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
