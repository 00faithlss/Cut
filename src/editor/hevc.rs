//! Decodifica HEVC directamente con la GPU. Windows solo trae un decodificador si se
//! instala aparte, y Cut tiene que poder mostrar los clips que graba.
//!
//! Cubre lo que entregan los codificadores de captura: 8 bits 4:2:0 y sin reordenar.
use std::{fs::File, path::Path, rc::Rc};

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
    },
    core::{GUID, HRESULT, Interface},
};

use super::{
    clip::{self, Clip, Index, Sample},
    video::{self, describe, texture},
};
use crate::lang::{Label, text};
use crate::{
    codec::{Bits, Codec, hevc_kind, unescaped},
    replay::Result,
};

const NONE: u8 = 0xFF;
/// La GPU sigue ocupada con la imagen anterior.
const E_PENDING: HRESULT = HRESULT(0x8000_000Au32 as i32);
const UNSUPPORTED: Label = text(
    "Este video HEVC usa una función que Cut no admite.",
    "This HEVC video uses a feature Cut doesn't support.",
);

/// La GPU ofrece el decodificador HEVC de 8 bits.
pub fn available() -> bool {
    video::device().is_ok_and(|device| offers(&device))
}

fn offers(device: &ID3D11Device) -> bool {
    unsafe {
        device.cast::<ID3D11VideoDevice>().is_ok_and(|video| {
            video
                .CheckVideoDecoderFormat(&D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, DXGI_FORMAT_NV12)
                .is_ok_and(|found| found.as_bool())
        })
    }
}

/// Imágenes de referencia respecto de la actual.
#[derive(Clone, Debug, Default, PartialEq)]
struct RefSet {
    /// Diferencia de orden y si la usa la imagen actual; primero las anteriores.
    before: Vec<(i32, bool)>,
    after: Vec<(i32, bool)>,
}

/// Lee un conjunto de referencias. En la cabecera de un fotograma, `index` es igual a la
/// cantidad de conjuntos del SPS. También devuelve cuántas referencias tenía su base.
fn ref_set(bits: &mut Bits, index: usize, known: &[RefSet]) -> Result<(RefSet, usize)> {
    let in_slice = index == known.len();
    if index > 0 && bits.flag() {
        let back = if in_slice { bits.ue() as usize + 1 } else { 1 };
        let base = index
            .checked_sub(back)
            .and_then(|i| known.get(i))
            .ok_or(UNSUPPORTED.get())?;
        let sign = bits.bit() as i32;
        let delta = (1 - 2 * sign) * (bits.ue() as i32 + 1);
        // Las referencias de la base en su orden, y al final la propia base.
        let all: Vec<i32> = base
            .before
            .iter()
            .chain(&base.after)
            .map(|entry| entry.0)
            .collect();
        let mut flags = Vec::with_capacity(all.len() + 1);
        for _ in 0..=all.len() {
            let used = bits.flag();
            let keep = used || bits.flag();
            flags.push((used, keep));
        }
        let first_after = base.before.len();
        let mut set = RefSet::default();
        let moved = |i: usize| all[i] + delta;
        let own = flags[all.len()];
        for i in (first_after..all.len()).rev() {
            if moved(i) < 0 && flags[i].1 {
                set.before.push((moved(i), flags[i].0));
            }
        }
        if delta < 0 && own.1 {
            set.before.push((delta, own.0));
        }
        for (i, flag) in flags.iter().enumerate().take(first_after) {
            if moved(i) < 0 && flag.1 {
                set.before.push((moved(i), flag.0));
            }
        }
        for i in (0..first_after).rev() {
            if moved(i) > 0 && flags[i].1 {
                set.after.push((moved(i), flags[i].0));
            }
        }
        if delta > 0 && own.1 {
            set.after.push((delta, own.0));
        }
        for (i, flag) in flags[..all.len()].iter().enumerate().skip(first_after) {
            if moved(i) > 0 && flag.1 {
                set.after.push((moved(i), flag.0));
            }
        }
        return Ok((set, all.len()));
    }
    let (before, after) = (bits.ue(), bits.ue());
    if before + after > 16 || bits.past_end() {
        return Err(UNSUPPORTED.get().into());
    }
    let mut set = RefSet::default();
    let mut poc = 0;
    for _ in 0..before {
        poc -= bits.ue() as i32 + 1;
        set.before.push((poc, bits.flag()));
    }
    poc = 0;
    for _ in 0..after {
        poc += bits.ue() as i32 + 1;
        set.after.push((poc, bits.flag()));
    }
    Ok((set, 0))
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Sps {
    width: u32,
    height: u32,
    /// Parte visible: izquierda, arriba, derecha y abajo, en píxeles recortados.
    crop: [u32; 4],
    poc_bits: u32,
    buffering: u32,
    no_reorder: bool,
    /// Bloque mínimo, diferencia, transformada mínima y diferencia, y profundidades.
    blocks: [u32; 6],
    scaling: bool,
    amp: bool,
    sao: bool,
    pcm: Option<[u32; 5]>,
    sets: Vec<RefSet>,
    long_term: bool,
    /// Orden y uso de cada referencia de largo plazo del SPS.
    long_refs: Vec<(u32, bool)>,
    temporal_mvp: bool,
    smoothing: bool,
}

fn profile_tier_level(bits: &mut Bits, layers: u32) {
    bits.skip(88 + 8);
    let present: Vec<_> = (0..layers).map(|_| (bits.flag(), bits.flag())).collect();
    if layers > 0 {
        bits.skip(2 * (8 - layers as usize));
    }
    for (profile, level) in present {
        bits.skip(88 * usize::from(profile) + 8 * usize::from(level));
    }
}

impl Sps {
    fn parse(nal: &[u8]) -> Result<Self> {
        let data = unescaped(nal);
        let mut bits = Bits::new(&data);
        bits.skip(16 + 4);
        let layers = bits.read(3);
        bits.skip(1);
        profile_tier_level(&mut bits, layers);
        bits.ue();
        // Solo 4:2:0.
        if bits.ue() != 1 {
            return Err(UNSUPPORTED.get().into());
        }
        let mut sps = Self {
            width: bits.ue(),
            height: bits.ue(),
            ..Self::default()
        };
        if bits.flag() {
            sps.crop = [bits.ue(), bits.ue(), bits.ue(), bits.ue()].map(|v| v * 2);
            let [left, right, top, bottom] = sps.crop;
            sps.crop = [left, top, right, bottom];
        }
        // Solo 8 bits.
        if bits.ue() != 0 || bits.ue() != 0 {
            return Err(UNSUPPORTED.get().into());
        }
        sps.poc_bits = bits.ue() + 4;
        let first = if bits.flag() { 0 } else { layers };
        for _ in first..=layers {
            sps.buffering = bits.ue();
            sps.no_reorder = bits.ue() == 0;
            bits.ue();
        }
        for block in &mut sps.blocks {
            *block = bits.ue();
        }
        sps.scaling = bits.flag();
        // Las matrices propias no las usa ningún codificador de captura.
        if sps.scaling && bits.flag() {
            return Err(UNSUPPORTED.get().into());
        }
        sps.amp = bits.flag();
        sps.sao = bits.flag();
        if bits.flag() {
            let (luma, chroma) = (bits.read(4), bits.read(4));
            sps.pcm = Some([luma, chroma, bits.ue(), bits.ue(), bits.bit()]);
        }
        let sets = bits.ue() as usize;
        if sets > 64 {
            return Err(UNSUPPORTED.get().into());
        }
        // Dentro del SPS, cada conjunto solo conoce los anteriores.
        for index in 0..sets {
            let mut padded = sps.sets.clone();
            // `ref_set` distingue así la cabecera de un fotograma del SPS.
            padded.resize(sets.max(index + 1), RefSet::default());
            sps.sets.push(ref_set(&mut bits, index, &padded)?.0);
        }
        sps.long_term = bits.flag();
        if sps.long_term {
            let count = bits.ue().min(32);
            sps.long_refs = (0..count)
                .map(|_| (bits.read(sps.poc_bits), bits.flag()))
                .collect();
        }
        sps.temporal_mvp = bits.flag();
        sps.smoothing = bits.flag();
        let sane = (16..=8192).contains(&sps.width)
            && (16..=8192).contains(&sps.height)
            && sps.poc_bits <= 16
            && sps.buffering < 16
            && sps.blocks[..2].iter().all(|b| *b < 4);
        if bits.past_end() || !sane {
            return Err(UNSUPPORTED.get().into());
        }
        Ok(sps)
    }

    fn visible(&self) -> (u32, u32) {
        let [left, top, right, bottom] = self.crop;
        (
            self.width.saturating_sub(left + right).max(2),
            self.height.saturating_sub(top + bottom).max(2),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Pps {
    dependent_slices: bool,
    output_flag: bool,
    extra_bits: u32,
    sign_hiding: bool,
    cabac_init: bool,
    /// Referencias por defecto de cada lista, menos una.
    refs: [u32; 2],
    qp: i32,
    constrained_intra: bool,
    transform_skip: bool,
    qp_delta: Option<u32>,
    chroma_qp: [i32; 2],
    slice_chroma_qp: bool,
    weighted: bool,
    weighted_bi: bool,
    bypass: bool,
    /// Columnas y filas menos una, y sus tamaños si no son uniformes.
    tiles: Option<(u32, u32, Vec<u32>, Vec<u32>)>,
    across_tiles: bool,
    sync: bool,
    across_slices: bool,
    deblocking_override: bool,
    deblocking_off: bool,
    beta: i32,
    tc: i32,
    lists_modification: bool,
    merge_level: u32,
    header_extension: bool,
}

impl Pps {
    fn parse(nal: &[u8]) -> Result<Self> {
        let data = unescaped(nal);
        let mut bits = Bits::new(&data);
        bits.skip(16);
        bits.ue();
        bits.ue();
        let mut pps = Self {
            dependent_slices: bits.flag(),
            output_flag: bits.flag(),
            extra_bits: bits.read(3),
            sign_hiding: bits.flag(),
            cabac_init: bits.flag(),
            refs: [bits.ue(), bits.ue()],
            qp: bits.se(),
            constrained_intra: bits.flag(),
            transform_skip: bits.flag(),
            across_tiles: true,
            ..Self::default()
        };
        if bits.flag() {
            pps.qp_delta = Some(bits.ue());
        }
        pps.chroma_qp = [bits.se(), bits.se()];
        pps.slice_chroma_qp = bits.flag();
        pps.weighted = bits.flag();
        pps.weighted_bi = bits.flag();
        pps.bypass = bits.flag();
        let tiles = bits.flag();
        pps.sync = bits.flag();
        if tiles {
            let (columns, rows) = (bits.ue(), bits.ue());
            if columns > 19 || rows > 21 {
                return Err(UNSUPPORTED.get().into());
            }
            let (mut widths, mut heights) = (Vec::new(), Vec::new());
            if !bits.flag() {
                widths = (0..columns).map(|_| bits.ue()).collect();
                heights = (0..rows).map(|_| bits.ue()).collect();
            }
            pps.across_tiles = bits.flag();
            pps.tiles = Some((columns, rows, widths, heights));
        }
        pps.across_slices = bits.flag();
        if bits.flag() {
            pps.deblocking_override = bits.flag();
            pps.deblocking_off = bits.flag();
            if !pps.deblocking_off {
                (pps.beta, pps.tc) = (bits.se(), bits.se());
            }
        }
        if bits.flag() {
            return Err(UNSUPPORTED.get().into());
        }
        pps.lists_modification = bits.flag();
        pps.merge_level = bits.ue();
        pps.header_extension = bits.flag();
        if bits.past_end() {
            return Err(UNSUPPORTED.get().into());
        }
        Ok(pps)
    }
}

/// Lo que hace falta de la cabecera del primer corte de una imagen.
#[derive(Debug, Default, PartialEq)]
struct Slice {
    kind: u8,
    /// Pertenece a una capa que se puede saltar.
    sublayer: bool,
    poc_lsb: u32,
    set: RefSet,
    /// Bits del conjunto escrito en la cabecera y referencias de su base.
    set_bits: usize,
    set_base: usize,
    /// Orden de cada referencia de largo plazo, si es completo, y si se usa ahora.
    long: Vec<(i32, bool, bool)>,
}

impl Slice {
    fn parse(nal: &[u8], sps: &Sps, pps: &Pps) -> Result<Self> {
        // Basta el principio: la cabecera cabe de sobra.
        let data = unescaped(&nal[..nal.len().min(512)]);
        let mut bits = Bits::new(&data);
        let kind = hevc_kind(nal);
        bits.skip(16);
        if !bits.flag() {
            return Err(tr!(
                "El fotograma HEVC está incompleto.",
                "The HEVC frame is incomplete."
            )
            .into());
        }
        if (16..=23).contains(&kind) {
            bits.skip(1);
        }
        bits.ue();
        bits.skip(pps.extra_bits as usize);
        bits.ue();
        if pps.output_flag {
            bits.skip(1);
        }
        let mut slice = Self {
            kind,
            sublayer: nal[1] & 7 > 1,
            ..Self::default()
        };
        if matches!(kind, 19 | 20) {
            return Ok(slice);
        }
        slice.poc_lsb = bits.read(sps.poc_bits);
        if bits.flag() {
            let width = usize::BITS - sps.sets.len().saturating_sub(1).leading_zeros();
            let index = if sps.sets.len() > 1 {
                bits.read(width) as usize
            } else {
                0
            };
            slice.set = sps.sets.get(index).cloned().ok_or(UNSUPPORTED.get())?;
        } else {
            let start = bits.at;
            (slice.set, slice.set_base) = ref_set(&mut bits, sps.sets.len(), &sps.sets)?;
            slice.set_bits = bits.at - start;
        }
        if sps.long_term {
            let known = sps.long_refs.len() as u32;
            let from_sps = if known > 0 { bits.ue() } else { 0 };
            let total = from_sps + bits.ue();
            if total > 16 {
                return Err(UNSUPPORTED.get().into());
            }
            let mut msb = 0;
            for i in 0..total {
                let (lsb, used) = if i < from_sps {
                    let width = u32::BITS - known.saturating_sub(1).leading_zeros();
                    let index = if known > 1 { bits.read(width) } else { 0 };
                    *sps.long_refs.get(index as usize).ok_or(UNSUPPORTED.get())?
                } else {
                    (bits.read(sps.poc_bits), bits.flag())
                };
                // La diferencia se acumula dentro de cada grupo.
                if i == 0 || i == from_sps {
                    msb = 0;
                }
                let exact = bits.flag();
                if exact {
                    msb += bits.ue() as i32;
                }
                slice.long.push((
                    if exact {
                        lsb as i32 - (msb << sps.poc_bits)
                    } else {
                        lsb as i32
                    },
                    exact,
                    used,
                ));
            }
        }
        if bits.past_end() {
            return Err(UNSUPPORTED.get().into());
        }
        Ok(slice)
    }
}

/// `DXVA_PicParams_HEVC`, tal como lo espera el controlador.
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct PicParams {
    width: u16,
    height: u16,
    format: u16,
    current: u8,
    buffering: u8,
    blocks: [u8; 6],
    sets: u8,
    long_refs: u8,
    refs: [u8; 2],
    qp: i8,
    set_base: u8,
    set_bits: u16,
    reserved2: u16,
    tools: u32,
    settings: u32,
    chroma_qp: [i8; 2],
    columns: u8,
    rows: u8,
    column_width: [u16; 19],
    row_height: [u16; 21],
    qp_depth: u8,
    beta: i8,
    tc: i8,
    merge_level: u8,
    poc: i32,
    list: [u8; 15],
    reserved5: u8,
    list_poc: [i32; 15],
    before: [u8; 8],
    after: [u8; 8],
    long: [u8; 8],
    reserved6: u16,
    reserved7: u16,
    feedback: u32,
}

const _: () = assert!(size_of::<PicParams>() == 232);

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct SliceControl {
    offset: u32,
    size: u32,
    chopping: u16,
}

/// Junta marcas de un bit (o de varios) desde el bit menos significativo.
fn packed(fields: &[(u32, u32)]) -> u32 {
    let mut at = 0;
    fields.iter().fold(0, |value, &(field, width)| {
        let shifted = (field & ((1 << width) - 1)) << at;
        at += width;
        value | shifted
    })
}

struct Reference {
    slot: usize,
    poc: i32,
    long: bool,
}

pub struct Decoder {
    device: ID3D11Device,
    video: ID3D11VideoContext,
    context: ID3D11DeviceContext,
    decoder: ID3D11VideoDecoder,
    surfaces: ID3D11Texture2D,
    views: Vec<ID3D11VideoDecoderOutputView>,
    sps: Sps,
    pps: Pps,
    references: Vec<Reference>,
    /// Orden de la última imagen que sirve de base para la siguiente.
    previous: i32,
    feedback: u32,
    /// Copias ya entregadas; se reutilizan cuando nadie las mira.
    spare: Vec<Rc<ID3D11Texture2D>>,
    file: File,
    samples: Vec<Sample>,
    next: usize,
    /// No se muestran las imágenes anteriores a la pedida.
    fresh: bool,
    packet: Vec<u8>,
}

impl Decoder {
    pub fn open(path: &Path, device: &ID3D11Device) -> Result<Self> {
        let index = clip::index(path)?
            .filter(|index| index.parameters.codec == Codec::Hevc)
            .ok_or(tr!(
                "Windows no puede reproducir este formato de video.",
                "Windows can't play this video format."
            ))?;
        Self::new(File::open(path)?, index, device)
    }

    fn new(file: File, index: Index, device: &ID3D11Device) -> Result<Self> {
        if !offers(device) {
            return Err(tr!(
                "Tu GPU no puede reproducir HEVC.",
                "Your GPU can't play HEVC."
            )
            .into());
        }
        let sps = Sps::parse(&index.parameters.sps)?;
        let pps = Pps::parse(&index.parameters.pps)?;
        // Una superficie por referencia, más la imagen actual y una de margen.
        let count = sps.buffering + 3;
        unsafe {
            let video: ID3D11VideoDevice = device.cast()?;
            let align = |size: u32| size.next_multiple_of(128);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: align(sps.width),
                Height: align(sps.height),
                MipLevels: 1,
                ArraySize: count,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_DECODER.0 as u32,
                ..Default::default()
            };
            let surfaces = texture(device, &desc)?;
            let wanted = D3D11_VIDEO_DECODER_DESC {
                Guid: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                SampleWidth: sps.width,
                SampleHeight: sps.height,
                OutputFormat: DXGI_FORMAT_NV12,
            };
            let config = (0..video.GetVideoDecoderConfigCount(&wanted)?)
                .filter_map(|i| {
                    let mut config = D3D11_VIDEO_DECODER_CONFIG::default();
                    video
                        .GetVideoDecoderConfig(&wanted, i, &mut config)
                        .ok()
                        .map(|()| config)
                })
                // Cortes en formato corto y sin cifrar.
                .find(|config| {
                    config.ConfigBitstreamRaw == 1
                        && config.guidConfigBitstreamEncryption == GUID::from_u128(NO_ENCRYPT)
                })
                .ok_or(tr!(
                    "La GPU no ofrece una configuración HEVC compatible.",
                    "The GPU has no compatible HEVC configuration."
                ))?;
            let decoder = video.CreateVideoDecoder(&wanted, &config)?;
            let views = (0..count)
                .map(|slice| {
                    let desc = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                        DecodeProfile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                        ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_VDOV { ArraySlice: slice },
                        },
                    };
                    let mut view = None;
                    video.CreateVideoDecoderOutputView(&surfaces, &desc, Some(&mut view))?;
                    view.ok_or_else(windows::core::Error::empty)
                })
                .collect::<windows::core::Result<Vec<_>>>()?;
            let context = device.GetImmediateContext()?;
            Ok(Self {
                device: device.clone(),
                video: context.cast()?,
                context,
                decoder,
                surfaces,
                views,
                sps,
                pps,
                references: Vec::new(),
                previous: 0,
                feedback: 0,
                spare: Vec::new(),
                file,
                samples: index.samples,
                next: 0,
                fresh: true,
                packet: Vec::new(),
            })
        }
    }

    /// Tamaño visible y tamaño de las texturas que entrega.
    pub fn sizes(&self) -> ((u32, u32), (u32, u32)) {
        let visible = self.sps.visible();
        let even = |v: u32| v.next_multiple_of(2);
        (visible, (even(visible.0), even(visible.1)))
    }

    pub fn seek(&mut self, time: f64) {
        let at = self
            .samples
            .partition_point(|sample| sample.time <= time + 1e-5)
            .saturating_sub(1);
        self.next = (0..=at).rev().find(|i| self.samples[*i].key).unwrap_or(0);
        self.fresh = true;
    }

    pub fn read(&mut self) -> Result<Option<(Rc<ID3D11Texture2D>, f64)>> {
        let Some(sample) = self.samples.get(self.next).copied() else {
            return Ok(None);
        };
        self.next += 1;
        let mut packet = std::mem::take(&mut self.packet);
        Clip::read(&mut self.file, &sample, &mut packet)?;
        let slot = self.decode(&packet);
        self.packet = packet;
        Ok(Some((self.copy(slot?)?, sample.time)))
    }

    /// Cada imagen sale del decodificador: su superficie se vuelve a usar enseguida.
    fn copy(&mut self, slot: usize) -> Result<Rc<ID3D11Texture2D>> {
        let (_, size) = self.sizes();
        let free = self
            .spare
            .iter()
            .position(|spare| Rc::strong_count(spare) == 1);
        let target = match free {
            Some(i) => self.spare[i].clone(),
            None => {
                let mut desc = describe(size.0, size.1, DXGI_FORMAT_NV12);
                desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                let fresh = Rc::new(texture(&self.device, &desc)?);
                self.spare.push(fresh.clone());
                fresh
            }
        };
        let [left, top, ..] = self.sps.crop;
        let area = RECT {
            left: left as i32,
            top: top as i32,
            right: (left + size.0) as i32,
            bottom: (top + size.1) as i32,
        };
        unsafe {
            self.context.CopySubresourceRegion(
                &*target,
                0,
                0,
                0,
                0,
                &self.surfaces,
                slot as u32,
                Some(&D3D11_BOX {
                    left: area.left as u32,
                    top: area.top as u32,
                    front: 0,
                    right: area.right as u32,
                    bottom: area.bottom as u32,
                    back: 1,
                }),
            );
        }
        Ok(target)
    }

    /// Decodifica una imagen y devuelve en qué superficie quedó.
    fn decode(&mut self, packet: &[u8]) -> Result<usize> {
        let mut slices = Vec::new();
        let mut rest = packet;
        while rest.len() > 4 {
            let size = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let nal = rest
                .get(4..4 + size)
                .filter(|nal| nal.len() > 2)
                .ok_or(tr!(
                    "El fotograma HEVC está dañado.",
                    "The HEVC frame is damaged."
                ))?;
            if hevc_kind(nal) < 32 {
                slices.push(nal);
            }
            rest = &rest[4 + size..];
        }
        let first = slices.first().ok_or(tr!(
            "Falta la imagen de un fotograma.",
            "A frame's image is missing."
        ))?;
        let slice = Slice::parse(first, &self.sps, &self.pps)?;
        let poc = self.order(&slice);
        let (before, after, long) = self.keep(&slice, poc);
        let slot = (0..self.views.len())
            .find(|slot| self.references.iter().all(|r| r.slot != *slot))
            .ok_or(tr!(
                "El video HEVC usa demasiadas referencias.",
                "The HEVC video uses too many references."
            ))?;
        let params = self.params(&slice, poc, slot, [&before, &after, &long]);
        self.submit(slot, &params, &slices)?;
        self.references.push(Reference {
            slot,
            poc,
            long: false,
        });
        Ok(slot)
    }

    /// Posición de la imagen en el orden de salida.
    fn order(&mut self, slice: &Slice) -> i32 {
        let irap = (16..=23).contains(&slice.kind);
        let restart = matches!(slice.kind, 16..=20) || (irap && self.fresh);
        let max = 1 << self.sps.poc_bits;
        let lsb = slice.poc_lsb as i32;
        let poc = if restart {
            lsb
        } else {
            let (low, high) = (self.previous & (max - 1), self.previous & !(max - 1));
            let high = if lsb < low && low - lsb >= max / 2 {
                high + max
            } else if lsb > low && lsb - low > max / 2 {
                high - max
            } else {
                high
            };
            high + lsb
        };
        if restart {
            self.references.clear();
        }
        self.fresh = false;
        // Las imágenes que nadie usa de referencia no marcan el orden.
        if !slice.sublayer && !matches!(slice.kind, 0 | 2 | 4 | 6..=10 | 12 | 14) {
            self.previous = poc;
        }
        poc
    }

    /// Descarta las referencias que ya no hacen falta y devuelve las superficies que usa
    /// la imagen: las anteriores, las posteriores y las de largo plazo.
    fn keep(&mut self, slice: &Slice, poc: i32) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
        let max = 1i32 << self.sps.poc_bits;
        let mut kept = Vec::new();
        let mut long = Vec::new();
        for &(order, exact, used) in &slice.long {
            let found = self.references.iter().position(|r| {
                if exact {
                    // El orden completo sale del inicio del ciclo actual.
                    r.poc == poc - slice.poc_lsb as i32 + order
                } else {
                    r.poc & (max - 1) == order
                }
            });
            if let Some(i) = found {
                let mut reference = self.references.remove(i);
                reference.long = true;
                if used {
                    long.push(reference.slot);
                }
                kept.push(reference);
            }
        }
        let mut short = |entries: &[(i32, bool)]| {
            let mut slots = Vec::new();
            for &(delta, used) in entries {
                let found = self.references.iter().position(|r| r.poc == poc + delta);
                if let Some(i) = found {
                    let reference = self.references.remove(i);
                    if used {
                        slots.push(reference.slot);
                    }
                    kept.push(reference);
                }
            }
            slots
        };
        let before = short(&slice.set.before);
        let after = short(&slice.set.after);
        self.references = kept;
        (before, after, long)
    }

    fn params(
        &mut self,
        slice: &Slice,
        poc: i32,
        slot: usize,
        used: [&Vec<usize>; 3],
    ) -> PicParams {
        let (sps, pps) = (&self.sps, &self.pps);
        let on = |flag: bool| (u32::from(flag), 1);
        let smallest = sps.blocks[0] + 3;
        let irap = (16..=23).contains(&slice.kind);
        let pcm = sps.pcm.unwrap_or_default();
        self.feedback = self.feedback.wrapping_add(1).max(1);
        let mut params = PicParams {
            width: (sps.width >> smallest) as u16,
            height: (sps.height >> smallest) as u16,
            format: packed(&[
                (1, 2),
                (0, 1),
                (0, 3),
                (0, 3),
                (sps.poc_bits - 4, 4),
                on(sps.no_reorder),
                (0, 2),
            ]) as u16,
            current: slot as u8,
            buffering: sps.buffering as u8,
            blocks: sps.blocks.map(|b| b as u8),
            sets: sps.sets.len() as u8,
            long_refs: sps.long_refs.len() as u8,
            refs: pps.refs.map(|r| r as u8),
            qp: pps.qp as i8,
            set_base: slice.set_base as u8,
            set_bits: slice.set_bits as u16,
            reserved2: 0,
            tools: packed(&[
                on(sps.scaling),
                on(sps.amp),
                on(sps.sao),
                on(sps.pcm.is_some()),
                (pcm[0], 4),
                (pcm[1], 4),
                (pcm[2], 2),
                (pcm[3], 2),
                (pcm[4], 1),
                on(sps.long_term),
                on(sps.temporal_mvp),
                on(sps.smoothing),
                on(pps.dependent_slices),
                on(pps.output_flag),
                (pps.extra_bits, 3),
                on(pps.sign_hiding),
                on(pps.cabac_init),
            ]),
            settings: packed(&[
                on(pps.constrained_intra),
                on(pps.transform_skip),
                on(pps.qp_delta.is_some()),
                on(pps.slice_chroma_qp),
                on(pps.weighted),
                on(pps.weighted_bi),
                on(pps.bypass),
                on(pps.tiles.is_some()),
                on(pps.sync),
                on(pps
                    .tiles
                    .as_ref()
                    .is_some_and(|t| t.2.is_empty() && t.3.is_empty())),
                on(pps.across_tiles),
                on(pps.across_slices),
                on(pps.deblocking_override),
                on(pps.deblocking_off),
                on(pps.lists_modification),
                on(pps.header_extension),
                on(irap),
                on(matches!(slice.kind, 19 | 20)),
                on(irap),
            ]),
            chroma_qp: pps.chroma_qp.map(|v| v as i8),
            columns: 0,
            rows: 0,
            column_width: [0; 19],
            row_height: [0; 21],
            qp_depth: pps.qp_delta.unwrap_or(0) as u8,
            beta: pps.beta as i8,
            tc: pps.tc as i8,
            merge_level: pps.merge_level as u8,
            poc,
            list: [NONE; 15],
            reserved5: 0,
            list_poc: [0; 15],
            before: [NONE; 8],
            after: [NONE; 8],
            long: [NONE; 8],
            reserved6: 0,
            reserved7: 0,
            feedback: self.feedback,
        };
        if let Some((columns, rows, widths, heights)) = &pps.tiles {
            (params.columns, params.rows) = (*columns as u8, *rows as u8);
            let (mut column_width, mut row_height) = ([0; 19], [0; 21]);
            for (to, from) in column_width.iter_mut().zip(widths) {
                *to = *from as u16;
            }
            for (to, from) in row_height.iter_mut().zip(heights) {
                *to = *from as u16;
            }
            (params.column_width, params.row_height) = (column_width, row_height);
        }
        let (mut list, mut list_poc) = ([NONE; 15], [0; 15]);
        for (i, reference) in self.references.iter().take(15).enumerate() {
            list[i] = reference.slot as u8 | u8::from(reference.long) << 7;
            list_poc[i] = reference.poc;
        }
        (params.list, params.list_poc) = (list, list_poc);
        let places = used.map(|slots| {
            let mut places = [NONE; 8];
            for (to, slot) in places.iter_mut().zip(slots) {
                let at = self.references.iter().position(|r| r.slot == *slot);
                *to = at.map_or(NONE, |at| at as u8);
            }
            places
        });
        [params.before, params.after, params.long] = places;
        params
    }

    fn submit(&self, slot: usize, params: &PicParams, slices: &[&[u8]]) -> Result<()> {
        let mut stream = Vec::with_capacity(slices.iter().map(|s| s.len() + 3).sum::<usize>());
        let mut control = Vec::with_capacity(slices.len());
        for slice in slices {
            let offset = stream.len();
            stream.extend_from_slice(&[0, 0, 1]);
            stream.extend_from_slice(slice);
            control.push(SliceControl {
                offset: offset as u32,
                size: (stream.len() - offset) as u32,
                chopping: 0,
            });
        }
        // El controlador lee en bloques de 128 bytes.
        let padding = stream.len().next_multiple_of(128) - stream.len();
        stream.resize(stream.len() + padding, 0);
        if let Some(last) = control.last_mut() {
            last.size += padding as u32;
        }
        unsafe {
            let mut attempts = 0;
            while let Err(error) =
                self.video
                    .DecoderBeginFrame(&self.decoder, &self.views[slot], 0, None)
            {
                attempts += 1;
                if error.code() != E_PENDING || attempts > 200 {
                    return Err(error.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let filled = (|| {
                let mut buffers = vec![
                    self.fill(
                        D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
                        bytes(std::slice::from_ref(params)),
                    )?,
                    self.fill(D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, &stream)?,
                    self.fill(D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, bytes(&control))?,
                ];
                if self.sps.scaling {
                    buffers.push(self.fill(
                        D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
                        &default_scaling(),
                    )?);
                }
                Ok::<_, Box<dyn std::error::Error>>(
                    self.video.SubmitDecoderBuffers(&self.decoder, &buffers)?,
                )
            })();
            self.video.DecoderEndFrame(&self.decoder)?;
            filled
        }
    }

    unsafe fn fill(
        &self,
        kind: D3D11_VIDEO_DECODER_BUFFER_TYPE,
        data: &[u8],
    ) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
        unsafe {
            let (mut size, mut target) = (0, std::ptr::null_mut());
            self.video
                .GetDecoderBuffer(&self.decoder, kind, &mut size, &mut target)?;
            let fits = data.len() <= size as usize;
            if fits {
                std::ptr::copy_nonoverlapping(data.as_ptr(), target.cast(), data.len());
            }
            self.video.ReleaseDecoderBuffer(&self.decoder, kind)?;
            if !fits {
                return Err(tr!(
                    "El fotograma HEVC es demasiado grande.",
                    "The HEVC frame is too large."
                )
                .into());
            }
            Ok(D3D11_VIDEO_DECODER_BUFFER_DESC {
                BufferType: kind,
                DataSize: data.len() as u32,
                ..Default::default()
            })
        }
    }
}

/// `DXVA_NoEncrypt`.
const NO_ENCRYPT: u128 = 0x1b81bed0_a0c7_11d3_b984_00c04f2e73c5;

fn bytes<T: Copy>(data: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), size_of_val(data)) }
}

/// Las matrices de la norma cuando el video las usa sin definir las suyas.
fn default_scaling() -> Vec<u8> {
    const INTRA: [u8; 64] = [
        16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19,
        20, 21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35,
        35, 31, 29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
    ];
    const INTER: [u8; 64] = [
        16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20,
        20, 20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28,
        28, 28, 28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
    ];
    let mut data = vec![16; 6 * 16];
    for _ in 0..2 {
        for matrix in [INTRA, INTRA, INTRA, INTER, INTER, INTER] {
            data.extend(matrix);
        }
    }
    data.extend(INTRA);
    data.extend(INTER);
    data.extend([16; 8]);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Escribe bits para construir cabeceras de prueba.
    #[derive(Default)]
    struct Writer(Vec<bool>);
    impl Writer {
        fn bits(&mut self, value: u32, count: u32) -> &mut Self {
            self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
            self
        }
        fn ue(&mut self, value: u32) -> &mut Self {
            let length = u32::BITS - (value + 1).leading_zeros();
            self.bits(0, length - 1).bits(value + 1, length)
        }
        fn bytes(&self) -> Vec<u8> {
            let byte =
                |c: &[bool]| (0..8).fold(0, |v, i| v << 1 | u8::from(c.get(i) == Some(&true)));
            self.0.chunks(8).map(byte).collect()
        }
    }

    #[test]
    fn un_conjunto_de_referencias_puede_salir_del_anterior() {
        let known = [RefSet {
            before: vec![(-1, true), (-3, true)],
            after: vec![(2, true)],
        }];
        let mut data = Writer::default();
        // Predicho del anterior, con un paso de -1 y conservando todo.
        data.bits(1, 1).ue(0).bits(1, 1).ue(0).bits(0b1111, 4);
        let data = data.bytes();
        let mut bits = Bits::new(&data);
        let (set, base) = ref_set(&mut bits, 1, &known).unwrap();
        assert_eq!(set.before, [(-1, true), (-2, true), (-4, true)]);
        assert_eq!(set.after, [(1, true)]);
        assert_eq!(base, 3);
        // Un conjunto que apunta a otro que no existe no provoca un fallo.
        let mut data = Writer::default();
        data.bits(1, 1).ue(9);
        assert!(ref_set(&mut Bits::new(&data.bytes()), 1, &known).is_err());
    }

    #[test]
    fn las_cabeceras_incompletas_se_rechazan() {
        assert!(Sps::parse(&[0x42, 1]).is_err());
        assert!(Pps::parse(&[0x44]).is_err());
        assert_eq!(default_scaling().len(), 6 * 16 + 12 * 64 + 2 * 64 + 8);
        assert_eq!(packed(&[(1, 2), (0, 1), (3, 2)]), 0b11001);
    }

    /// Pasa a HEVC los primeros segundos de un clip real, como lo haría la captura.
    fn record(source: &Clip, target: &Path, frames: usize) -> Result<()> {
        use crate::{gpu::Encoder, mp4};
        use std::time::Duration;
        let device = video::device()?;
        let mut reader = video::Reader::open(&source.path, &device)?;
        let r = source.recorded;
        let config = win_native_media::VideoConfig {
            width: r.w,
            height: r.h,
            fps: r.fps,
            bitrate: 24_000_000,
            keyframe_interval: r.fps,
        };
        let mut encoder = Encoder::new(&device, config, Codec::Hevc)?;
        let mut packets = Vec::new();
        for i in 0..frames {
            let picture = reader.read()?.ok_or("El clip es muy corto.")?;
            let frame = loop {
                encoder.poll(&mut packets)?;
                if encoder.accepts_input()
                    && let Some(frame) = encoder.input_frame()?
                {
                    break frame;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            reader.copy_to(&picture, &frame.texture, frame.index, (r.w, r.h))?;
            encoder.submit(&frame, Duration::from_secs_f64(i as f64 / f64::from(r.fps)))?;
        }
        encoder.drain(&mut packets)?;
        let video = mp4::Video {
            width: r.w,
            height: r.h,
            fps: r.fps,
            parameters: encoder.parameters.clone(),
        };
        let mut mux = mp4::Mux::create(target, File::create(target)?, &video, std::iter::empty())?;
        let step = u64::from(mp4::VIDEO_CLOCK / r.fps);
        for (i, packet) in packets.iter().enumerate() {
            let sample = video.parameters.sample(&packet.data)?;
            mux.video(i as u64 * step, step, packet.is_keyframe, sample)?;
        }
        mux.finish()
    }

    #[test]
    #[ignore = "Requiere una GPU con HEVC y un MP4 real de más de 6 s indicado en CUT_VERIFY_MP4"]
    fn graba_y_reproduce_hevc() -> Result<()> {
        use super::super::{
            export,
            model::{Doc, Edit, Framing, Settings},
        };
        let path = std::path::PathBuf::from(std::env::var_os("CUT_VERIFY_MP4").unwrap());
        let _com = crate::com::Mta::enter()?;
        let source = Clip::open(&path)?;
        let folder = std::env::temp_dir().join("cut-hevc");
        std::fs::create_dir_all(&folder)?;
        let target = folder.join("hevc.mp4");
        let frames = 6 * source.recorded.fps as usize;
        record(&source, &target, frames)?;
        let clip = Clip::open(&target)?;
        assert_eq!(clip.recorded.codec, Codec::Hevc);
        assert_eq!(
            (clip.recorded.w, clip.recorded.h),
            (source.recorded.w, source.recorded.h)
        );
        assert_eq!(clip.index.as_ref().unwrap().samples.len(), frames);

        // Cada imagen se parece a la original, también al saltar por el clip.
        let same = |a: &Clip, at: f64, b: &Clip, bt: f64| -> Result<u64> {
            let shot = |clip: &Clip, t| {
                let edit = Edit::fresh(clip.dur, clip.tracks.len());
                export::frame(clip, &[], &edit, &Framing::default(), t)
            };
            let (first, second) = (shot(a, at)?, shot(b, bt)?);
            assert_eq!((first.0, first.1), (second.0, second.1));
            let pairs = first.2.iter().zip(&second.2);
            let total: u64 = pairs.map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            Ok(total * 100 / first.2.len() as u64)
        };
        for t in [0., 0.5, 1.99, 3.3, 5.9] {
            let difference = same(&clip, t, &source, t)?;
            println!("t={t}: {difference} centésimas");
            assert!(difference < 300, "t={t}: {difference}");
        }
        let device = video::device()?;
        let mut decoder = Decoder::open(&target, &device)?;
        let start = std::time::Instant::now();
        let mut count = 0;
        while decoder.read()?.is_some() {
            count += 1;
        }
        assert_eq!(count, frames);
        println!(
            "{:.0} imágenes/s",
            count as f64 / start.elapsed().as_secs_f64()
        );

        // Un recorte en fotogramas clave se copia; con efectos sale en H.264.
        let mut doc = Doc::new(clip.dur, f64::from(clip.recorded.fps), Vec::new());
        let request = |doc: &Doc, name: &str| export::Request {
            edit: doc.edit.clone(),
            framing: Framing::default(),
            settings: Settings::default(),
            name: name.into(),
        };
        doc.t = 2.;
        doc.trim_here(super::super::model::Side::In);
        let copied = export::render(&clip, &[], &request(&doc, "copia"), &folder, &mut |_| true)?;
        let copied = Clip::open(&copied.path)?;
        assert_eq!(copied.recorded.codec, Codec::Hevc);
        assert!(same(&copied, 1., &source, 3.)? < 300);
        doc.set_speed(0, 0.5);
        let slow = export::render(&clip, &[], &request(&doc, "lento"), &folder, &mut |_| true)?;
        let slow = Clip::open(&slow.path)?;
        assert_eq!(slow.recorded.codec, Codec::H264);
        assert!(same(&slow, 2., &source, 3.)? < 300);
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
