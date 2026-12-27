//! Decodes the clip's video frame by frame, on the GPU when it can.
use std::path::Path;

use windows::{
    Win32::{
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::*,
        System::Com::StructuredStorage::PROPVARIANT,
    },
    core::{GUID, Interface},
};

use super::{clip, hevc};
use crate::replay::Result;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// A device of its own, so editing never waits for the capture's.
pub fn device() -> Result<ID3D11Device> {
    let mut last = None;
    for (driver, flags) in [
        (
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ),
        (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
    ] {
        let mut device = None;
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                Default::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        match (result, device) {
            (Ok(()), Some(device)) => {
                unsafe {
                    let context: ID3D11Multithread = device.GetImmediateContext()?.cast()?;
                    let _ = context.SetMultithreadProtected(true);
                }
                return Ok(device);
            }
            (Err(error), _) => last = Some(error),
            _ => {}
        }
    }
    Err(trf!(
        "No se pudo iniciar Direct3D 11: {last:?}",
        "Couldn't start Direct3D 11: {last:?}"
    )
    .into())
}

pub fn texture(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
) -> windows::core::Result<ID3D11Texture2D> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture))? };
    texture.ok_or_else(windows::core::Error::empty)
}

pub fn describe(
    w: u32,
    h: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    }
}

enum Image {
    Sample(IMFSample),
    Texture(std::rc::Rc<ID3D11Texture2D>),
}

/// One decoded picture.
pub struct Picture {
    image: Image,
    /// Presentation time in seconds.
    pub time: f64,
}

enum Source {
    Media(IMFSourceReader),
    /// HEVC where Windows has no decoder for it.
    Hevc(Box<hevc::Decoder>),
}

pub struct Reader {
    source: Source,
    context: ID3D11DeviceContext,
    /// Visible and padded size of the picture.
    pub size: (u32, u32),
    pub coded: (u32, u32),
    /// The last picture decoded, kept so the caller can show it again.
    surface: ID3D11Texture2D,
    ended: bool,
}

impl Reader {
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        Self::media(path, device).or_else(|error| {
            let decoder = hevc::Decoder::open(path, device).map_err(|own| {
                crate::log_warn!("No se pudo decodificar el video: {error}; {own}");
                own
            })?;
            let (size, coded) = decoder.sizes();
            let mut desc = describe(coded.0, coded.1, DXGI_FORMAT_NV12);
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
            Ok(Self {
                source: Source::Hevc(Box::new(decoder)),
                context: unsafe { device.GetImmediateContext()? },
                size,
                coded,
                surface: texture(device, &desc)?,
                ended: false,
            })
        })
    }

    fn media(path: &Path, device: &ID3D11Device) -> Result<Self> {
        unsafe {
            clip::start()?;
            let options = clip::attributes()?;
            let mut manager = None;
            let mut token = 0;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(tr!(
                "Media Foundation no devolvió un administrador D3D11.",
                "Media Foundation didn't return a D3D11 manager."
            ))?;
            manager.ResetDevice(device, token)?;
            options.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            options.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let reader = clip::open_reader(path, Some(&options))
                // Without a GPU decoder the frames arrive in system memory.
                .or_else(|_| clip::open_reader(path, None))?;
            reader.SetStreamSelection(clip::ALL, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
            let actual = reader.GetCurrentMediaType(VIDEO)?;
            let coded = clip::pair(&actual, &MF_MT_FRAME_SIZE).ok_or(tr!(
                "No se pudo leer el tamaño del video.",
                "Couldn't read the video size."
            ))?;
            let size = clip::visible_size(&actual)
                .filter(|s| s.0 <= coded.0 && s.1 <= coded.1)
                .unwrap_or(coded);
            let mut desc = describe(coded.0, coded.1, DXGI_FORMAT_NV12);
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
            Ok(Self {
                source: Source::Media(reader),
                context: device.GetImmediateContext()?,
                size,
                coded,
                surface: texture(device, &desc)?,
                ended: false,
            })
        }
    }

    /// Move to the key frame at or before `time`; the next `read` returns from there.
    pub fn seek(&mut self, time: f64) -> Result<()> {
        match &mut self.source {
            Source::Media(reader) => {
                let position = PROPVARIANT::from((time.max(0.) * 1e7) as i64);
                unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position)? };
            }
            Source::Hevc(decoder) => decoder.seek(time.max(0.)),
        }
        self.ended = false;
        Ok(())
    }

    pub fn read(&mut self) -> Result<Option<Picture>> {
        let reader = match &mut self.source {
            Source::Media(reader) => reader,
            Source::Hevc(decoder) => {
                let found = decoder.read()?;
                return Ok(found.map(|(texture, time)| Picture {
                    image: Image::Texture(texture),
                    time,
                }));
            }
        };
        while !self.ended {
            let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
            unsafe {
                reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                self.ended = true;
            }
            if let Some(sample) = sample {
                return Ok(Some(Picture {
                    image: Image::Sample(sample),
                    time: time as f64 / 1e7,
                }));
            }
        }
        Ok(None)
    }

    /// Bring a picture to the surface the compositor reads.
    pub fn upload(&self, picture: &Picture) -> Result<&ID3D11Texture2D> {
        self.copy_to(picture, &self.surface, 0, self.coded)?;
        Ok(&self.surface)
    }

    /// Copy the decoded picture as it is, without converting its colours.
    pub fn copy_to(
        &self,
        picture: &Picture,
        target: &ID3D11Texture2D,
        index: u32,
        size: (u32, u32),
    ) -> Result<()> {
        let area = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: size.0,
            bottom: size.1,
            back: 1,
        };
        let copy = |source: &ID3D11Texture2D, slice: u32| unsafe {
            self.context
                .CopySubresourceRegion(target, index, 0, 0, 0, source, slice, Some(&area));
        };
        let sample = match &picture.image {
            Image::Sample(sample) => sample,
            Image::Texture(texture) => {
                copy(texture, 0);
                return Ok(());
            }
        };
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() {
                let mut raw = std::ptr::null_mut();
                dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                copy(&ID3D11Texture2D::from_raw(raw), dxgi.GetSubresourceIndex()?);
                return Ok(());
            }
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let pitch = self.coded.0 as usize;
            let needed = pitch * self.coded.1 as usize * 3 / 2;
            let result = if length as usize >= needed && size == self.coded {
                self.context
                    .UpdateSubresource(target, index, None, data.cast(), pitch as u32, 0);
                Ok(())
            } else if length as usize >= needed {
                // The padding rows at the bottom of the picture are left out.
                let mut tight = vec![0u8; (size.0 * size.1 * 3 / 2) as usize];
                let source = std::slice::from_raw_parts(data, needed);
                let (w, h) = (size.0 as usize, size.1 as usize);
                for row in 0..h {
                    tight[row * w..][..w].copy_from_slice(&source[row * pitch..][..w]);
                }
                for row in 0..h / 2 {
                    let from = (self.coded.1 as usize + row) * pitch;
                    tight[(h + row) * w..][..w].copy_from_slice(&source[from..][..w]);
                }
                self.context.UpdateSubresource(
                    target,
                    index,
                    None,
                    tight.as_ptr().cast(),
                    size.0,
                    0,
                );
                Ok(())
            } else {
                Err(tr!(
                    "El decodificador devolvió un fotograma incompleto.",
                    "The decoder returned an incomplete frame."
                )
                .into())
            };
            let _ = buffer.Unlock();
            result
        }
    }
}
