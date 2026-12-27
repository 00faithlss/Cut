//! Los códecs de video de Cut: cómo se reconocen sus paquetes y cómo se describen en un MP4.
use std::{borrow::Cow, sync::OnceLock};

use windows::{
    Win32::{Media::MediaFoundation::*, System::Com::CoTaskMemFree},
    core::GUID,
};

use crate::{annex_b, replay::Result};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub const ALL: [Self; 3] = [Self::H264, Self::Hevc, Self::Av1];

    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }

    /// Bitrate que necesita para el detalle que da H.264, en centésimas.
    pub fn percent(self) -> u32 {
        match self {
            Self::H264 => 100,
            Self::Hevc => 60,
            Self::Av1 => 50,
        }
    }

    /// El que se usa si este no se puede abrir.
    pub fn fallback(self) -> Option<Self> {
        match self {
            Self::H264 => None,
            Self::Hevc => Some(Self::H264),
            Self::Av1 => Some(Self::Hevc),
        }
    }

    pub fn format(self) -> GUID {
        match self {
            Self::H264 => MFVideoFormat_H264,
            Self::Hevc => MFVideoFormat_HEVC,
            Self::Av1 => MFVideoFormat_AV1,
        }
    }

    pub fn profile(self) -> u32 {
        match self {
            Self::H264 => eAVEncH264VProfile_High.0 as u32,
            Self::Hevc => eAVEncH265VProfile_Main_420_8.0 as u32,
            Self::Av1 => eAVEncAV1VProfile_Main_420_8.0 as u32,
        }
    }

    pub fn brand(self) -> [u8; 4] {
        match self {
            Self::H264 => *b"avc1",
            Self::Hevc => *b"hvc1",
            Self::Av1 => *b"av01",
        }
    }
}

/// Qué puede hacer este equipo con un códec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub records: bool,
    pub plays: bool,
}

/// Se consulta una vez: los codificadores dependen de la GPU y del controlador.
pub fn support(codec: Codec) -> Support {
    static FOUND: OnceLock<[Support; 3]> = OnceLock::new();
    // En otro hilo: el de la ventana usa COM de otra forma.
    let found = FOUND.get_or_init(|| std::thread::spawn(look).join().unwrap_or_default());
    if codec == Codec::H264 {
        // El respaldo por CPU de Windows siempre está.
        return Support {
            records: true,
            plays: true,
        };
    }
    found[codec as usize]
}

fn look() -> [Support; 3] {
    let Ok(_com) = crate::com::Mta::enter() else {
        return Default::default();
    };
    if crate::editor::clip::start().is_err() {
        return Default::default();
    }
    Codec::ALL.map(|codec| Support {
        records: registered(codec, true),
        plays: registered(codec, false)
            || (codec == Codec::Hevc && crate::editor::hevc::available()),
    })
}

/// Windows tiene registrado un codificador por hardware o un decodificador.
fn registered(codec: Codec, encoder: bool) -> bool {
    let kind = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: codec.format(),
    };
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    let (category, flags, input, output) = if encoder {
        (
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE,
            None,
            Some(&raw const kind),
        )
    } else {
        (
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL,
            Some(&raw const kind),
            None,
        )
    };
    unsafe {
        let result = MFTEnumEx(category, flags, input, output, &mut list, &mut count);
        if list.is_null() {
            return false;
        }
        for entry in std::slice::from_raw_parts_mut(list, count as usize) {
            drop(entry.take());
        }
        CoTaskMemFree(Some(list.cast()));
        result.is_ok() && count > 0
    }
}

/// Lo que un reproductor necesita antes del primer fotograma. En AV1, `sps` guarda la
/// cabecera de secuencia.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parameters {
    pub codec: Codec,
    pub vps: Vec<u8>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

const VPS: u8 = 32;
const SPS: u8 = 33;
const PPS: u8 = 34;
const AUD: u8 = 35;
const SEQUENCE: u8 = 1;
const DELIMITER: u8 = 2;

pub fn hevc_kind(nal: &[u8]) -> u8 {
    nal.first().map_or(63, |first| first >> 1 & 63)
}

impl Parameters {
    pub fn new(codec: Codec) -> Self {
        Self {
            codec,
            ..Default::default()
        }
    }

    pub fn ready(&self) -> bool {
        !self.sps.is_empty()
    }

    /// Guarda los parámetros que traiga el paquete y dice si es un fotograma clave.
    /// `clean` es lo que informa el codificador.
    pub fn inspect(&mut self, packet: &[u8], clean: bool) -> bool {
        let mut key = false;
        match self.codec {
            Codec::H264 => {
                for nal in annex_b::units(packet).filter(|nal| !nal.is_empty()) {
                    match nal[0] & 31 {
                        5 => key = true,
                        7 => self.sps = nal.to_vec(),
                        8 => self.pps = nal.to_vec(),
                        _ => {}
                    }
                }
            }
            Codec::Hevc => {
                for nal in annex_b::units(packet).filter(|nal| nal.len() > 2) {
                    match hevc_kind(nal) {
                        16..=21 => key = true,
                        VPS => self.vps = nal.to_vec(),
                        SPS => self.sps = nal.to_vec(),
                        PPS => self.pps = nal.to_vec(),
                        _ => {}
                    }
                }
            }
            Codec::Av1 => {
                for (kind, unit) in obus(packet) {
                    if kind == SEQUENCE {
                        self.sps = unit.to_vec();
                        key = clean;
                    }
                }
            }
        }
        key
    }

    /// El paquete tal como va dentro de un MP4.
    pub fn sample(&self, packet: &[u8]) -> Result<Vec<u8>> {
        match self.codec {
            Codec::H264 => crate::mp4::length_prefixed(packet),
            Codec::Hevc => {
                // Con `hvc1` los parámetros van solo en la descripción de la pista.
                let mut sample = Vec::with_capacity(packet.len());
                for nal in annex_b::units(packet)
                    .filter(|nal| nal.len() > 2 && !(VPS..=AUD).contains(&hevc_kind(nal)))
                {
                    sample.extend_from_slice(&u32::try_from(nal.len())?.to_be_bytes());
                    sample.extend_from_slice(nal);
                }
                Ok(sample)
            }
            Codec::Av1 => Ok(obus(packet)
                .filter(|(kind, _)| *kind != DELIMITER)
                .flat_map(|(_, unit)| unit.iter().copied())
                .collect()),
        }
    }

    /// Como `sample`, sin copiar el paquete cuando se puede.
    pub fn own_sample(&self, packet: Vec<u8>) -> Result<Vec<u8>> {
        match self.codec {
            Codec::H264 => crate::mp4::into_length_prefixed(packet),
            _ => self.sample(&packet),
        }
    }

    /// Contenido de `hvcC` o `av1C`.
    pub fn record(&self) -> Result<Vec<u8>> {
        match self.codec {
            Codec::H264 => Err(tr!(
                "H.264 ya tiene su descripción.",
                "H.264 already has its description."
            )
            .into()),
            Codec::Hevc => self.hevc_record(),
            Codec::Av1 => self.av1_record(),
        }
    }

    fn hevc_record(&self) -> Result<Vec<u8>> {
        let sps = unescaped(&self.sps);
        // Tras la cabecera de 2 bytes y el byte de capas va el perfil: 12 bytes.
        let profile = sps.get(3..15).ok_or(tr!(
            "El SPS de HEVC está incompleto.",
            "The HEVC SPS is incomplete."
        ))?;
        let mut record = vec![1];
        record.extend_from_slice(profile);
        let layers = sps[2] >> 1 & 7;
        let nested = sps[2] & 1;
        record.extend_from_slice(&[
            0xF0,
            0,
            0xFC,
            0xFC | 1,
            0xF8,
            0xF8,
            0,
            0,
            (layers + 1) << 3 | nested << 2 | 3,
            3,
        ]);
        for (kind, nal) in [(VPS, &self.vps), (SPS, &self.sps), (PPS, &self.pps)] {
            if nal.is_empty() {
                return Err(
                    tr!("Faltan parámetros de HEVC.", "HEVC parameters are missing.").into(),
                );
            }
            record.extend_from_slice(&[0x80 | kind, 0, 1]);
            record.extend_from_slice(&u16::try_from(nal.len())?.to_be_bytes());
            record.extend_from_slice(nal);
        }
        Ok(record)
    }

    fn av1_record(&self) -> Result<Vec<u8>> {
        let payload = obu_payload(&self.sps).ok_or(tr!(
            "La cabecera de AV1 está incompleta.",
            "The AV1 header is incomplete."
        ))?;
        let (profile, level, tier) = av1_level(payload);
        let mut record = vec![
            0x81,
            profile << 5 | level,
            // Siempre 8 bits 4:2:0: es lo que entrega la captura.
            tier << 7 | 0b0000_1100,
            0,
        ];
        record.extend_from_slice(&self.sps);
        Ok(record)
    }

    /// Lo contrario de `record`.
    pub fn from_record(codec: Codec, data: &[u8]) -> Option<Self> {
        let mut found = Self::new(codec);
        match codec {
            Codec::H264 => return None,
            Codec::Av1 => found.sps = data.get(4..)?.to_vec(),
            Codec::Hevc => {
                // Cut solo entiende longitudes de 4 bytes.
                if data.get(21)? & 3 != 3 {
                    return None;
                }
                let mut rest = data.get(23..)?;
                for _ in 0..data[22] {
                    let kind = rest.first()? & 63;
                    let count = u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?);
                    rest = &rest[3..];
                    for n in 0..count {
                        let size = usize::from(u16::from_be_bytes(rest.get(..2)?.try_into().ok()?));
                        let nal = rest.get(2..2 + size)?.to_vec();
                        rest = &rest[2 + size..];
                        let slot = match kind {
                            VPS => &mut found.vps,
                            SPS => &mut found.sps,
                            PPS => &mut found.pps,
                            _ => continue,
                        };
                        // Con varios juegos de parámetros no se puede copiar sin más.
                        if n > 0 {
                            return None;
                        }
                        *slot = nal;
                    }
                }
                if found.vps.is_empty() || found.pps.is_empty() {
                    return None;
                }
            }
        }
        found.ready().then_some(found)
    }
}

/// El contenido sin los bytes que evitan falsos códigos de inicio.
pub fn unescaped(nal: &[u8]) -> Cow<'_, [u8]> {
    if memchr::memmem::find(nal, &[0, 0, 3]).is_none() {
        return Cow::Borrowed(nal);
    }
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &byte in nal {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    Cow::Owned(out)
}

/// Lee bits de mayor a menor. Después del final entrega ceros y lo recuerda.
pub struct Bits<'a> {
    data: &'a [u8],
    pub at: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    pub fn bit(&mut self) -> u32 {
        let byte = self.data.get(self.at / 8).copied().unwrap_or(0);
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        u32::from(bit)
    }
    pub fn flag(&mut self) -> bool {
        self.bit() == 1
    }
    pub fn read(&mut self, count: u32) -> u32 {
        (0..count).fold(0, |value, _| value << 1 | self.bit())
    }
    pub fn skip(&mut self, count: usize) {
        self.at += count;
    }
    /// Exp-Golomb sin signo.
    pub fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while !self.flag() {
            zeros += 1;
            if zeros > 31 || self.past_end() {
                return 0;
            }
        }
        (1 << zeros) - 1 + self.read(zeros)
    }
    pub fn se(&mut self) -> i32 {
        let value = self.ue();
        let half = value.div_ceil(2) as i32;
        if value & 1 == 1 { half } else { -half }
    }
    pub fn past_end(&self) -> bool {
        self.at > self.data.len() * 8
    }
}

/// Tamaño LEB128 y cuántos bytes ocupa.
fn leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= usize::from(byte & 127) << (7 * i);
        if byte & 128 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// Las unidades AV1 de un paquete: su tipo y sus bytes completos. Una unidad sin tamaño
/// llega hasta el final.
fn obus(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let header = *data.first()?;
        let start = 1 + usize::from(header >> 2 & 1);
        let end = if header & 2 != 0 {
            let (size, bytes) = leb128(data.get(start..)?)?;
            start.checked_add(bytes)?.checked_add(size)?
        } else {
            data.len()
        };
        let unit = data.get(..end)?;
        data = &data[end..];
        Some((header >> 3 & 15, unit))
    })
}

fn obu_payload(unit: &[u8]) -> Option<&[u8]> {
    let header = *unit.first()?;
    let start = 1 + usize::from(header >> 2 & 1);
    let bytes = if header & 2 != 0 {
        leb128(unit.get(start..)?)?.1
    } else {
        0
    };
    unit.get(start + bytes..)
}

/// Perfil, nivel y categoría del primer punto de operación.
fn av1_level(sequence: &[u8]) -> (u8, u8, u8) {
    let mut bits = Bits::new(sequence);
    let profile = bits.read(3) as u8;
    bits.skip(1);
    if bits.flag() {
        return (profile, bits.read(5) as u8, 0);
    }
    // Información de tiempo y del modelo del decodificador.
    if bits.flag() {
        bits.skip(64);
        if bits.flag() {
            bits.ue();
        }
        if bits.flag() {
            bits.skip(47);
        }
    }
    bits.skip(1 + 5 + 12);
    let level = bits.read(5) as u8;
    let tier = if level > 7 { bits.bit() as u8 } else { 0 };
    (profile, level, tier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_descripcion_hevc_se_lee_como_se_escribio() {
        let mut parameters = Parameters::new(Codec::Hevc);
        let packet = [
            &[0, 0, 0, 1, 0x40, 1, 12][..],
            &[
                0, 0, 0, 1, 0x42, 1, 1, 1, 0x60, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x7B, 9,
            ],
            &[0, 0, 0, 1, 0x44, 1, 5],
            &[0, 0, 0, 1, 0x26, 1, 7, 8],
        ]
        .concat();
        assert!(parameters.inspect(&packet, false));
        // Los parámetros no se repiten dentro de la muestra.
        assert_eq!(
            parameters.sample(&packet).unwrap(),
            [0, 0, 0, 4, 0x26, 1, 7, 8]
        );
        let record = parameters.record().unwrap();
        assert_eq!((record[0], record[1], record[12]), (1, 1, 0x7B));
        assert_eq!(
            Parameters::from_record(Codec::Hevc, &record),
            Some(parameters.clone())
        );
        assert!(!parameters.inspect(&[0, 0, 0, 1, 0x02, 1, 7], true));
        assert_eq!(Parameters::from_record(Codec::Hevc, &record[..30]), None);
    }

    #[test]
    fn los_paquetes_av1_pierden_el_delimitador_y_conservan_la_secuencia() {
        let mut parameters = Parameters::new(Codec::Av1);
        // Delimitador, secuencia (perfil 0, nivel 9 → con categoría) y fotograma.
        let sequence = [0x0A, 4, 0b0000_0000, 0, 0b0000_0010, 0b0110_0000];
        let packet = [&[0x12, 0][..], &sequence, &[0x32, 2, 1, 2]].concat();
        assert!(parameters.inspect(&packet, true));
        assert_eq!(parameters.sps, sequence);
        assert_eq!(
            parameters.sample(&packet).unwrap(),
            [&sequence[..], &[0x32, 2, 1, 2]].concat()
        );
        let record = parameters.record().unwrap();
        assert_eq!(record[0], 0x81);
        assert_eq!(
            Parameters::from_record(Codec::Av1, &record),
            Some(parameters)
        );
        // Un paquete cortado no se lee más allá de su final.
        assert_eq!(obus(&[0x32, 9, 1]).count(), 0);
    }

    #[test]
    fn exp_golomb_y_bytes_de_escape() {
        let mut bits = Bits::new(&[0b1010_0110, 0b0100_0010, 0b1000_0000]);
        assert_eq!((bits.ue(), bits.ue(), bits.ue(), bits.ue()), (0, 1, 2, 3));
        assert_eq!(bits.se(), -2);
        assert_eq!(&*unescaped(&[1, 0, 0, 3, 1, 0, 0, 3]), [1, 0, 0, 1, 0, 0]);
        assert!(matches!(unescaped(&[1, 2, 3]), Cow::Borrowed(_)));
    }
}
