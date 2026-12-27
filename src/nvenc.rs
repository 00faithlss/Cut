//! El codificador H.264 de NVIDIA sin pasar por Windows.
//!
//! Media Foundation solo ofrece su modo de captura en vivo. Al exportar no hay prisa: aquí se
//! usan fotogramas B, un análisis de lo que viene y dos pasadas, que con el mismo tamaño dan
//! una imagen más limpia. Si el controlador no lo permite, se sigue usando el de Windows.
//!
//! La interfaz sale de `nvEncodeAPI.h` del Video Codec SDK, Copyright (c) 2010-2023 NVIDIA
//! Corporation, publicado con licencia MIT.
use std::{
    collections::VecDeque,
    ffi::c_void,
    mem::{offset_of, size_of, zeroed},
    ptr::null_mut,
    sync::OnceLock,
};

use windows::{
    Win32::{
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{GUID, Interface, s, w},
};

use crate::{
    codec::{Codec, Parameters},
    replay::Result,
};

/// Fotogramas que analiza por adelantado para repartir los bits.
const LOOKAHEAD: u16 = 32;
const B_FRAMES: i32 = 3;
/// Cada cuánto va un fotograma clave: deja saltar por el video sin gastar de más.
pub const KEY_SECONDS: u64 = 5;
/// Tope de las escenas más difíciles, para que cualquier teléfono pueda reproducirlas.
const MAX_BITRATE: u32 = 50_000_000;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Compresión de todo el video, como el CRF de otros codificadores: más es más pequeño.
    /// Sube 6 y el archivo queda en torno a la mitad.
    pub quality: f64,
}

pub struct Packet {
    pub data: Vec<u8>,
    /// Número del fotograma en el orden en que se ve; los paquetes salen en el de decodificar.
    pub shown: u64,
    pub key: bool,
}

// ---------- la interfaz de nvEncodeAPI.h, versión 12.1 ----------

const API: u32 = 12 | 1 << 24;
const fn version(number: u32) -> u32 {
    API | number << 16 | 7 << 28
}
const LAST: u32 = 1 << 31;

const H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
const HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
/// Con dos pasadas completas, los modos más lentos (P5 a P7) no mejoran la imagen y tardan
/// el doble.
const P4: GUID = GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681);
const HIGH_QUALITY: u32 = 1;
const NV12: u32 = 1;
const VBR: u32 = 1;
const FULL_TWO_PASS: u32 = 2;
const PICTURE_FRAME: u32 = 1;
const PICTURE_IDR: u32 = 3;
const FORCE_KEY: u32 = 2;
const END_OF_STREAM: u32 = 8;
const NEED_MORE_INPUT: i32 = 17;
const CAPS_MAX_B: u32 = 0;
const CAPS_LOOKAHEAD: u32 = 37;
const CAPS_TEMPORAL_AQ: u32 = 38;
const CAPS_B_REFERENCE: u32 = 43;

#[repr(C)]
#[derive(Clone, Copy)]
struct Rate {
    version: u32,
    mode: u32,
    constant: [u32; 3],
    average: u32,
    max: u32,
    buffer: u32,
    initial: u32,
    flags: u32,
    min_qp: [u32; 3],
    max_qp: [u32; 3],
    first_qp: [u32; 3],
    layers: u32,
    layer_qp: [u8; 8],
    quality: u8,
    quality_fraction: u8,
    lookahead: u16,
    key_scale: u8,
    dc_offsets: [i8; 3],
    qp_map: u32,
    passes: u32,
    alpha: u32,
    chroma_offsets: [i8; 2],
    reserved: u16,
    reserved2: [u32; 4],
}

const SPATIAL_AQ: u32 = 1 << 3;
const AHEAD: u32 = 1 << 5;
const TEMPORAL_AQ: u32 = 1 << 8;

#[repr(C)]
#[derive(Clone, Copy)]
struct ColorInfo {
    overscan: [u32; 2],
    signal_present: u32,
    video_format: u32,
    full_range: u32,
    colour_present: u32,
    primaries: u32,
    transfer: u32,
    matrix: u32,
    chroma: [u32; 3],
    restriction: u32,
    timing: [u32; 3],
    reserved: [u32; 12],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct H264Config {
    flags: u32,
    level: u32,
    idr_period: u32,
    colour_plane: u32,
    no_deblock: u32,
    layers: u32,
    ids: [u32; 2],
    transform: u32,
    fmo: u32,
    direct: u32,
    entropy: u32,
    stereo: u32,
    intra_refresh: [u32; 2],
    references: u32,
    slices: [u32; 2],
    color: ColorInfo,
    ltr: [u32; 2],
    chroma_format: u32,
    max_layers: u32,
    b_references: u32,
    lists: [u32; 2],
    reserved: [u32; 267],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EncodeConfig {
    version: u32,
    profile: GUID,
    gop: u32,
    /// Distancia entre fotogramas P: uno más que los B seguidos.
    distance: i32,
    monochrome: u32,
    field: u32,
    precision: u32,
    rate: Rate,
    h264: H264Config,
    reserved: [u32; 278],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct PresetConfig {
    version: u32,
    config: EncodeConfig,
    reserved: [u32; 255],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct Start {
    version: u32,
    codec: GUID,
    preset: GUID,
    size: [u32; 2],
    aspect: [u32; 2],
    rate: [u32; 2],
    asynchronous: u32,
    /// El propio codificador decide el tipo de cada fotograma.
    decides: u32,
    flags: u32,
    private_size: u32,
    private: *mut c_void,
    config: *mut EncodeConfig,
    max_size: [u32; 2],
    hints: [[u32; 4]; 2],
    tuning: u32,
    format: u32,
    states: u32,
    stats: u32,
    reserved: [u32; 285],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct Session {
    version: u32,
    device_type: u32,
    device: *mut c_void,
    reserved: *mut c_void,
    api: u32,
    reserved1: [u32; 253],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct CapsParam {
    version: u32,
    query: u32,
    reserved: [u32; 62],
}

#[repr(C)]
struct NewBitstream {
    version: u32,
    unused: [u32; 3],
    buffer: *mut c_void,
    pointer: *mut c_void,
    reserved1: [u32; 58],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct Register {
    version: u32,
    kind: u32,
    size: [u32; 2],
    pitch: u32,
    slice: u32,
    resource: *mut c_void,
    registered: *mut c_void,
    format: u32,
    usage: u32,
    fence: *mut c_void,
    chroma: [u32; 2],
    reserved1: [u32; 245],
    reserved2: [*mut c_void; 61],
}

#[repr(C)]
struct Map {
    version: u32,
    slice: u32,
    input: *mut c_void,
    registered: *mut c_void,
    mapped: *mut c_void,
    format: u32,
    reserved1: [u32; 251],
    reserved2: [*mut c_void; 63],
}

#[repr(C)]
struct PictureParams {
    version: u32,
    size: [u32; 2],
    pitch: u32,
    flags: u32,
    index: u32,
    time: u64,
    duration: u64,
    input: *mut c_void,
    output: *mut c_void,
    event: *mut c_void,
    format: u32,
    structure: u32,
    kind: u32,
    /// Ajustes por fotograma de cada códec: todos en cero.
    codec: [u64; 194],
    hints: [[u32; 4]; 2],
    external_hints: *mut c_void,
    reserved1: [u32; 6],
    reserved2: [*mut c_void; 2],
    qp_map: *mut c_void,
    qp_map_size: u32,
    flags2: u32,
    distances: [u16; 2],
    alpha: *mut c_void,
    superblock_hints: *mut c_void,
    superblock_count: u32,
    state: u32,
    reconstruction: *mut c_void,
    reserved3: [u32; 284],
    reserved4: [*mut c_void; 57],
}

#[repr(C)]
struct Lock {
    version: u32,
    flags: u32,
    output: *mut c_void,
    offsets: *mut u32,
    index: u32,
    status: u32,
    slices: u32,
    bytes: u32,
    time: u64,
    duration: u64,
    pointer: *mut c_void,
    kind: u32,
    structure: u32,
    details: [u32; 11],
    stats_size: u32,
    stats: *mut c_void,
    shown: u32,
    reserved1: [u32; 220],
    reserved2: [*mut c_void; 63],
    reserved3: [u32; 8],
}

// Un campo mal puesto haría escribir al controlador fuera de la estructura.
const _: () = {
    assert!(size_of::<Rate>() == 128);
    assert!(size_of::<H264Config>() == 1792);
    assert!(size_of::<EncodeConfig>() == 3584);
    assert!(size_of::<PresetConfig>() == 5128);
    assert!(size_of::<PictureParams>() == 3360);
    assert!(size_of::<Session>() == 1552);
    assert!(size_of::<Register>() == 1536);
    assert!(size_of::<Map>() == 1544);
    assert!(offset_of!(EncodeConfig, h264) == 168);
    assert!(offset_of!(Lock, pointer) == 56);
};

type Handle = *mut c_void;
type Status = i32;

/// La tabla de funciones, en el orden de `NV_ENCODE_API_FUNCTION_LIST`.
#[repr(C)]
struct Api {
    version: u32,
    reserved: u32,
    unused1: [usize; 7],
    caps: unsafe extern "system" fn(Handle, GUID, *mut CapsParam, *mut i32) -> Status,
    unused2: [usize; 3],
    initialize: unsafe extern "system" fn(Handle, *mut Start) -> Status,
    unused3: [usize; 2],
    create_bitstream: unsafe extern "system" fn(Handle, *mut NewBitstream) -> Status,
    destroy_bitstream: unsafe extern "system" fn(Handle, *mut c_void) -> Status,
    encode: unsafe extern "system" fn(Handle, *mut PictureParams) -> Status,
    lock: unsafe extern "system" fn(Handle, *mut Lock) -> Status,
    unlock: unsafe extern "system" fn(Handle, *mut c_void) -> Status,
    unused4: [usize; 6],
    map: unsafe extern "system" fn(Handle, *mut Map) -> Status,
    unmap: unsafe extern "system" fn(Handle, *mut c_void) -> Status,
    destroy: unsafe extern "system" fn(Handle) -> Status,
    unused5: usize,
    open: unsafe extern "system" fn(*mut Session, *mut Handle) -> Status,
    register: unsafe extern "system" fn(Handle, *mut Register) -> Status,
    unregister: unsafe extern "system" fn(Handle, *mut c_void) -> Status,
    unused6: [usize; 7],
    preset: unsafe extern "system" fn(Handle, GUID, GUID, u32, *mut PresetConfig) -> Status,
    unused7: [usize; 3],
    reserved2: [usize; 275],
}

fn check(status: Status, action: &str) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(trf!(
            "NVENC no pudo {action} (código {status}).",
            "NVENC couldn't {action} (code {status})."
        )
        .into())
    }
}

/// Las funciones del controlador; se cargan una vez. Sin GPU de NVIDIA no están.
fn api() -> Result<&'static Api> {
    static FOUND: OnceLock<Option<Box<Api>>> = OnceLock::new();
    FOUND
        .get_or_init(|| unsafe {
            let library =
                LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let create = GetProcAddress(library, s!("NvEncodeAPICreateInstance"))?;
            let create: unsafe extern "system" fn(*mut c_void) -> Status =
                std::mem::transmute(create);
            // Los punteros a función no pueden ser nulos: la tabla se llena antes de leerla.
            let mut table = Box::new(std::mem::MaybeUninit::<Api>::zeroed());
            (*table.as_mut_ptr().cast::<u32>()) = version(2);
            if create(table.as_mut_ptr().cast()) != 0 {
                return None;
            }
            let words = std::slice::from_raw_parts(table.as_ptr().cast::<usize>(), 41);
            if words[1..]
                .iter()
                .enumerate()
                .any(|(i, f)| *f == 0 && i != 33)
            {
                return None;
            }
            Some(table.assume_init())
        })
        .as_deref()
        .ok_or_else(|| tr!("Este equipo no tiene NVENC.", "This PC doesn't have NVENC.").into())
}

// ---------- el codificador ----------

struct Slot {
    texture: ID3D11Texture2D,
    registered: *mut c_void,
    mapped: *mut c_void,
    output: *mut c_void,
}

pub struct Encoder {
    api: &'static Api,
    handle: Handle,
    slots: Vec<Slot>,
    /// Fotogramas entregados al codificador cuya salida falta leer, en orden.
    waiting: VecDeque<usize>,
    next: usize,
    /// Cuántos puede retener para analizarlos antes de entregar el más antiguo.
    held: usize,
    sent: u64,
    pub parameters: Parameters,
    config: Config,
    _device: ID3D11Device,
}

impl Encoder {
    pub fn open(device: &ID3D11Device, config: Config) -> Result<Self> {
        let api = api()?;
        unsafe {
            let mut handle = null_mut();
            let mut session = Session {
                version: version(1),
                device: device.as_raw(),
                api: API,
                ..zeroed()
            };
            let status = (api.open)(&mut session, &mut handle);
            // Desde aquí, soltar el codificador cierra lo que se haya abierto.
            let mut encoder = Self {
                api,
                handle,
                slots: Vec::new(),
                waiting: VecDeque::new(),
                next: 0,
                held: 0,
                sent: 0,
                parameters: Parameters::new(Codec::H264),
                config,
                _device: device.clone(),
            };
            check(status, tr!("abrir una sesión", "open a session"))?;
            encoder.start(device)?;
            Ok(encoder)
        }
    }

    fn can(&self, query: u32) -> i32 {
        let mut value = 0;
        unsafe {
            let mut param = CapsParam {
                version: version(1),
                query,
                ..zeroed()
            };
            if (self.api.caps)(self.handle, H264, &mut param, &mut value) != 0 {
                return 0;
            }
        }
        value
    }

    unsafe fn start(&mut self, device: &ID3D11Device) -> Result<()> {
        unsafe {
            let Config {
                width,
                height,
                fps,
                quality,
            } = self.config;
            let mut preset = PresetConfig {
                version: version(4) | LAST,
                ..zeroed()
            };
            preset.config.version = version(8) | LAST;
            check(
                (self.api.preset)(self.handle, H264, P4, HIGH_QUALITY, &mut preset),
                tr!("leer su configuración", "read its configuration"),
            )?;
            let mut encode = preset.config;
            encode.profile = HIGH;
            encode.gop = fps * KEY_SECONDS as u32;
            let between = B_FRAMES.min(self.can(CAPS_MAX_B));
            encode.distance = between + 1;
            let rate = &mut encode.rate;
            rate.mode = VBR;
            // Pedir calidad y no bitrate reparte los bits entre todas las escenas. El bitrate
            // medio además iría a saltos: el controlador lo redondea a 1 KB por fotograma.
            (rate.average, rate.max) = (0, MAX_BITRATE);
            (rate.buffer, rate.initial) = (0, 0);
            rate.quality = quality as u8;
            rate.quality_fraction = (quality.fract() * 256.) as u8;
            rate.passes = FULL_TWO_PASS;
            // Mover bits a las zonas lisas empeora el detalle a los bitrates de Discord.
            rate.flags &= !SPATIAL_AQ;
            if self.can(CAPS_TEMPORAL_AQ) != 0 {
                rate.flags |= TEMPORAL_AQ;
            }
            let ahead = self.can(CAPS_LOOKAHEAD) != 0;
            if ahead {
                rate.flags |= AHEAD;
                rate.lookahead = LOOKAHEAD;
            }
            encode.h264.idr_period = encode.gop;
            if between > 0 && self.can(CAPS_B_REFERENCE) & 2 != 0 {
                encode.h264.b_references = 2;
            }
            let color = &mut encode.h264.color;
            color.signal_present = 1;
            color.video_format = 5;
            color.colour_present = 1;
            (color.primaries, color.transfer, color.matrix) = (1, 1, 1);
            let ahead = u32::from(encode.rate.lookahead) * u32::from(ahead);
            let mut start = Start {
                version: version(6) | LAST,
                codec: H264,
                preset: P4,
                size: [width, height],
                aspect: [width, height],
                rate: [fps, 1],
                decides: 1,
                config: &mut encode,
                max_size: [width, height],
                tuning: HIGH_QUALITY,
                ..zeroed()
            };
            check(
                (self.api.initialize)(self.handle, &mut start),
                tr!("empezar a codificar", "start encoding"),
            )?;
            // Con margen, para no quedarse esperando a la GPU en cada fotograma.
            self.held = ahead as usize + encode.distance as usize + 3;
            for _ in 0..=self.held {
                self.add_slot(device)?;
            }
        }
        Ok(())
    }

    unsafe fn add_slot(&mut self, device: &ID3D11Device) -> Result<()> {
        unsafe {
            let mut desc = crate::editor::video::describe(
                self.config.width,
                self.config.height,
                DXGI_FORMAT_NV12,
            );
            desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
            let texture = crate::editor::video::texture(device, &desc)?;
            let mut register = Register {
                version: version(4),
                size: [self.config.width, self.config.height],
                resource: texture.as_raw(),
                format: NV12,
                ..zeroed()
            };
            check(
                (self.api.register)(self.handle, &mut register),
                tr!("usar la memoria de video", "use video memory"),
            )?;
            self.slots.push(Slot {
                texture,
                registered: register.registered,
                mapped: null_mut(),
                output: null_mut(),
            });
            let mut bitstream = NewBitstream {
                version: version(1),
                ..zeroed()
            };
            check(
                (self.api.create_bitstream)(self.handle, &mut bitstream),
                tr!("reservar su salida", "allocate its output"),
            )?;
            self.slots.last_mut().unwrap().output = bitstream.buffer;
        }
        Ok(())
    }

    /// Dónde dibujar el próximo fotograma, en NV12.
    pub fn target(&self) -> &ID3D11Texture2D {
        &self.slots[self.next].texture
    }

    /// Codifica lo dibujado en `target`; `key` lo hace fotograma clave. Los paquetes llegan
    /// con retraso.
    pub fn submit(&mut self, key: bool, packets: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            let slot = &mut self.slots[self.next];
            let mut map = Map {
                version: version(4),
                registered: slot.registered,
                ..zeroed()
            };
            check(
                (self.api.map)(self.handle, &mut map),
                tr!("leer el fotograma", "read the frame"),
            )?;
            slot.mapped = map.mapped;
            let mut picture = PictureParams {
                version: version(6) | LAST,
                size: [self.config.width, self.config.height],
                pitch: self.config.width,
                flags: if key { FORCE_KEY } else { 0 },
                index: self.sent as u32,
                time: self.sent,
                duration: 1,
                input: map.mapped,
                output: slot.output,
                format: map.format,
                structure: PICTURE_FRAME,
                ..zeroed()
            };
            self.waiting.push_back(self.next);
            self.next = (self.next + 1) % self.slots.len();
            self.sent += 1;
            match (self.api.encode)(self.handle, &mut picture) {
                0 | NEED_MORE_INPUT => {}
                status => check(status, tr!("codificar un fotograma", "encode a frame"))?,
            }
            self.collect(self.held, packets)
        }
    }

    pub fn finish(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            let mut picture = PictureParams {
                version: version(6) | LAST,
                flags: END_OF_STREAM,
                ..zeroed()
            };
            check(
                (self.api.encode)(self.handle, &mut picture),
                tr!("terminar el video", "finish the video"),
            )?;
            self.collect(0, packets)
        }
    }

    /// Lee los más antiguos y deja `held` dentro del codificador.
    unsafe fn collect(&mut self, held: usize, packets: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            while self.waiting.len() > held {
                let index = self.waiting[0];
                let slot = &mut self.slots[index];
                let mut lock = Lock {
                    version: version(1) | LAST,
                    output: slot.output,
                    ..zeroed()
                };
                check(
                    (self.api.lock)(self.handle, &mut lock),
                    tr!("leer su salida", "read its output"),
                )?;
                let data =
                    std::slice::from_raw_parts(lock.pointer.cast::<u8>(), lock.bytes as usize)
                        .to_vec();
                check(
                    (self.api.unlock)(self.handle, slot.output),
                    tr!("soltar su salida", "release its output"),
                )?;
                self.waiting.pop_front();
                let mapped = std::mem::replace(&mut slot.mapped, null_mut());
                check(
                    (self.api.unmap)(self.handle, mapped),
                    tr!("soltar el fotograma", "release the frame"),
                )?;
                self.parameters.inspect(&data, false);
                packets.push(Packet {
                    data,
                    shown: lock.time,
                    key: lock.kind == PICTURE_IDR,
                });
            }
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        unsafe {
            if !self.waiting.is_empty() {
                // Cancelado a medias: hay que cerrar el flujo antes de soltar la memoria.
                let _ = self.finish(&mut Vec::new());
            }
            for slot in &self.slots {
                if !slot.mapped.is_null() {
                    (self.api.unmap)(self.handle, slot.mapped);
                }
                (self.api.unregister)(self.handle, slot.registered);
                if !slot.output.is_null() {
                    (self.api.destroy_bitstream)(self.handle, slot.output);
                }
            }
            (self.api.destroy)(self.handle);
        }
    }
}
