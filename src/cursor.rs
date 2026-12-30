use crate::{capture_gpu::ScreenFrame, replay::Result};
use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob, ID3DInclude},
        Direct3D11::*,
        Dxgi::{
            Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
            *,
        },
    },
    core::{PCSTR, s},
};

struct Shape {
    view: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    shader: usize,
}

pub struct Cursor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixels: [ID3D11PixelShader; 3],
    image: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    /// Copia de lo que tapa el puntero: el shader no puede leer la imagen en la que dibuja.
    behind: ID3D11Texture2D,
    desktop: ID3D11ShaderResourceView,
    shape: Option<Shape>,
    buffer: Vec<u8>,
    position: Option<(i32, i32)>,
    source: (u32, u32),
    output: (u32, u32),
}

impl Cursor {
    /// Dibuja el puntero sobre `image`, que mide `width` x `height`.
    pub fn new(
        device: &ID3D11Device,
        image: &ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        unsafe {
            let code = compile(s!("vertex"), s!("vs_5_0"))?;
            let mut vertex = None;
            device.CreateVertexShader(
                bytes(&code),
                None::<&ID3D11ClassLinkage>,
                Some(&mut vertex),
            )?;
            let mut pixels = Vec::new();
            for name in [s!("color"), s!("masked"), s!("monochrome")] {
                let code = compile(name, s!("ps_5_0"))?;
                let mut shader = None;
                device.CreatePixelShader(
                    bytes(&code),
                    None::<&ID3D11ClassLinkage>,
                    Some(&mut shader),
                )?;
                pixels.push(shader.ok_or(tr!(
                    "Falta el shader del cursor.",
                    "The cursor shader is missing."
                ))?);
            }
            let behind = texture(
                device,
                width,
                height,
                D3D11_BIND_SHADER_RESOURCE.0 as u32,
                None,
            )?;
            let mut view = None;
            device.CreateShaderResourceView(&behind, None, Some(&mut view))?;
            let mut target = None;
            device.CreateRenderTargetView(image, None, Some(&mut target))?;
            Ok(Self {
                device: device.clone(),
                context: device.GetImmediateContext()?,
                vertex: vertex.ok_or(tr!(
                    "Falta el shader de vértices del cursor.",
                    "The cursor's vertex shader is missing."
                ))?,
                pixels: pixels.try_into().map_err(|_| {
                    tr!("Faltan shaders del cursor.", "Cursor shaders are missing.")
                })?,
                desktop: view.ok_or(tr!(
                    "No se pudo leer la textura del escritorio.",
                    "Couldn't read the desktop texture."
                ))?,
                target: target.ok_or(tr!(
                    "No se pudo preparar la textura del cursor.",
                    "Couldn't prepare the cursor texture."
                ))?,
                image: image.clone(),
                behind,
                shape: None,
                buffer: Vec::new(),
                position: None,
                source: (width, height),
                output: (width, height),
            })
        }
    }

    pub fn update(&mut self, frame: &ScreenFrame<'_>) -> Result<()> {
        let info = &frame.info;
        self.source = (frame.width, frame.height);
        if info.LastMouseUpdateTime != 0 {
            let state = info.PointerPosition;
            self.position = state
                .Visible
                .as_bool()
                .then_some((state.Position.x, state.Position.y));
        }
        if info.PointerShapeBufferSize == 0 {
            return Ok(());
        }
        self.buffer.resize(info.PointerShapeBufferSize as usize, 0);
        let mut required = 0;
        let mut geometry = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        unsafe {
            frame.duplication.GetFramePointerShape(
                info.PointerShapeBufferSize,
                self.buffer.as_mut_ptr().cast(),
                &mut required,
                &mut geometry,
            )?;
        }
        let monochrome = geometry.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
        let (width, pitch) = (geometry.Width, geometry.Pitch as usize);
        let height = if monochrome {
            geometry.Height / 2
        } else {
            geometry.Height
        };
        let needed_pitch = if monochrome {
            width.div_ceil(8)
        } else {
            width.saturating_mul(4)
        };
        if width == 0
            || height == 0
            || pitch < needed_pitch as usize
            || pitch.saturating_mul(geometry.Height as usize) > required as usize
            || required as usize > self.buffer.len()
        {
            return Err(tr!(
                "Windows devolvió una forma de cursor inválida.",
                "Windows returned an invalid cursor shape."
            )
            .into());
        }
        let mut mask = Vec::new();
        let (data, row_bytes, shader) = if monochrome {
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let bit = 0x80 >> (x % 8);
                    let at = y * pitch + x / 8;
                    let and = u8::from(self.buffer[at] & bit != 0) * 255;
                    let xor = u8::from(self.buffer[at + height as usize * pitch] & bit != 0) * 255;
                    mask.extend_from_slice(&[0, xor, and, 255]);
                }
            }
            (mask.as_slice(), width * 4, 2)
        } else {
            let masked = geometry.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
            (self.buffer.as_slice(), geometry.Pitch, usize::from(masked))
        };
        let texture = texture(
            &self.device,
            width,
            height,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
            Some(&D3D11_SUBRESOURCE_DATA {
                pSysMem: data.as_ptr().cast(),
                SysMemPitch: row_bytes,
                SysMemSlicePitch: 0,
            }),
        )?;
        let mut view = None;
        unsafe {
            self.device
                .CreateShaderResourceView(&texture, None, Some(&mut view))?;
        }
        self.shape = Some(Shape {
            view: view.ok_or(tr!(
                "Falta la textura del puntero.",
                "The pointer texture is missing."
            ))?,
            width,
            height,
            shader,
        });
        Ok(())
    }

    pub fn needs_composition(&self) -> bool {
        self.position.is_some() && self.shape.is_some()
    }

    /// Dibuja el puntero en la imagen. Copia solo lo que tapa: copiarla entera en cada
    /// fotograma le quita tiempo de gráfica al juego.
    pub fn render(&self) {
        let (Some((x, y)), Some(shape)) = (self.position, &self.shape) else {
            return;
        };
        let scale_x = self.output.0 as f32 / self.source.0 as f32;
        let scale_y = self.output.1 as f32 / self.source.1 as f32;
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x as f32 * scale_x,
            TopLeftY: y as f32 * scale_y,
            Width: shape.width as f32 * scale_x,
            Height: shape.height as f32 * scale_y,
            MinDepth: 0.,
            MaxDepth: 1.,
        };
        let Some(covered) = covered(&viewport, self.output) else {
            return;
        };
        unsafe {
            self.context.CopySubresourceRegion(
                &self.behind,
                0,
                covered.left,
                covered.top,
                0,
                &self.image,
                0,
                Some(&covered),
            );
            self.context.OMSetRenderTargets(
                Some(&[Some(self.target.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            self.context.RSSetViewports(Some(&[viewport]));
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex, None);
            self.context.PSSetShader(&self.pixels[shape.shader], None);
            self.context.PSSetShaderResources(
                0,
                Some(&[Some(self.desktop.clone()), Some(shape.view.clone())]),
            );
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None, None]));
            self.context
                .OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        }
    }
}

/// Los píxeles de la imagen que toca el puntero; `None` si queda fuera.
fn covered(viewport: &D3D11_VIEWPORT, (width, height): (u32, u32)) -> Option<D3D11_BOX> {
    let (left, top) = (viewport.TopLeftX, viewport.TopLeftY);
    // La conversión a entero deja en 0 lo que se sale por arriba o por la izquierda.
    let area = D3D11_BOX {
        left: left.floor() as u32,
        top: top.floor() as u32,
        front: 0,
        right: ((left + viewport.Width).ceil() as u32).min(width),
        bottom: ((top + viewport.Height).ceil() as u32).min(height),
        back: 1,
    };
    (area.left < area.right && area.top < area.bottom).then_some(area)
}

fn texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    bind: u32,
    source: Option<&D3D11_SUBRESOURCE_DATA>,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind,
        ..Default::default()
    };
    let mut result = None;
    unsafe {
        device.CreateTexture2D(&desc, source.map(std::ptr::from_ref), Some(&mut result))?;
    }
    result.ok_or_else(|| {
        tr!(
            "No se pudo crear la textura del cursor.",
            "Couldn't create the cursor texture."
        )
        .into()
    })
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let text = include_bytes!("cursor.hlsl");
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
        return Err(errors
            .map_or_else(
                || error.to_string(),
                |info| String::from_utf8_lossy(bytes(&info)).into_owned(),
            )
            .into());
    }
    blob.ok_or_else(|| {
        tr!(
            "El compilador no devolvió el shader.",
            "The compiler didn't return the shader."
        )
        .into()
    })
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copia_solo_lo_que_tapa_el_puntero() {
        let area = |x, y, side| {
            let viewport = D3D11_VIEWPORT {
                TopLeftX: x,
                TopLeftY: y,
                Width: side,
                Height: side,
                MinDepth: 0.,
                MaxDepth: 1.,
            };
            covered(&viewport, (1920, 1080)).map(|a| (a.left, a.top, a.right, a.bottom))
        };
        assert_eq!(area(400., 300., 32.), Some((400, 300, 432, 332)));
        // Con la imagen reducida, el borde cae entre dos píxeles.
        assert_eq!(area(10.5, 20.25, 21.5), Some((10, 20, 32, 42)));
        // A medias fuera de la pantalla.
        assert_eq!(area(-9., -5., 32.), Some((0, 0, 23, 27)));
        assert_eq!(area(1913., 1069., 32.), Some((1913, 1069, 1920, 1080)));
        // Del todo fuera, como cuando está en otra pantalla.
        assert_eq!(area(-40., 5., 32.), None);
        assert_eq!(area(5000., 10., 32.), None);
    }
}
