use std::{
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    time::Duration,
};

use ::mp4::{
    AacConfig, AvcConfig, Bytes, ChannelConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig,
};

use crate::editor::clip::MIX;
use crate::{
    audio::History,
    codec::{Codec, Parameters},
    keys::{self, Presses},
    replay::{Result, storage::Frame},
};

pub const VIDEO_CLOCK: u32 = 90_000;
pub const AUDIO_CLOCK: u32 = 48_000;
pub const AAC_BLOCK: u32 = 1024;
// Múltiplo común de los relojes de video y audio. La librería convierte cada
// muestra a este reloj por división entera: 1000 acumula segundos de error.
pub(crate) const MOVIE_CLOCK: u32 = 720_000;
// AAC-LC silencioso a 48 kHz, sin cabecera ADTS.
const SILENCE_MONO: &[u8] = &[0x00, 0x00, 0x20, 0x07];
const SILENCE_STEREO: &[u8] = &[0x21, 0x10, 0x00, 0x00, 0x00, 0x1c];
/// Identifica las pulsaciones dentro del índice; los demás programas la pasan por alto.
const KEYS: [u8; 16] = *b"Cut:pulsaciones\0";

pub struct Video {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub parameters: Parameters,
}

pub enum Audio {
    Separate(std::collections::BTreeMap<String, History>),
    Mixed(Option<History>),
}

pub fn ticks(time: Duration, timescale: u32) -> u64 {
    ((time.as_nanos() * u128::from(timescale) + 500_000_000) / 1_000_000_000) as u64
}

/// Writes an MP4 piece by piece, with the colour information and track names of Cut.
pub struct Mux {
    writer: Mp4Writer<BufWriter<File>>,
    path: std::path::PathBuf,
    names: Vec<String>,
    /// Descripción de HEVC o AV1, que la librería no sabe escribir.
    record: Option<(Codec, Vec<u8>)>,
    keys: Presses,
}

impl Mux {
    pub fn create(
        path: &Path,
        file: File,
        video: &Video,
        audio: impl Iterator<Item = (String, u16)>,
    ) -> Result<Self> {
        let parameters = &video.parameters;
        let codec = parameters.codec;
        let record = match codec {
            Codec::H264 => None,
            _ => Some((codec, parameters.record()?)),
        };
        let brands = [*b"isom", *b"iso2", codec.brand(), *b"mp41"].map(::mp4::FourCC::from);
        let mut writer = Mp4Writer::write_start(
            BufWriter::with_capacity(256 * 1024, file),
            &Mp4Config {
                major_brand: brands[0],
                minor_version: 512,
                compatible_brands: brands.to_vec(),
                timescale: MOVIE_CLOCK,
            },
        )?;
        let mut config = TrackConfig::from(AvcConfig {
            width: video.width.try_into()?,
            height: video.height.try_into()?,
            // Con otro códec, esta descripción se sustituye al cerrar el archivo.
            seq_param_set: record
                .as_ref()
                .map_or_else(|| parameters.sps.clone(), |_| vec![0; 4]),
            pic_param_set: record
                .as_ref()
                .map_or_else(|| parameters.pps.clone(), |_| vec![0]),
        });
        config.timescale = VIDEO_CLOCK;
        writer.add_track(&config)?;
        let mut mux = Self {
            writer,
            path: path.to_path_buf(),
            names: Vec::new(),
            record,
            keys: Vec::new(),
        };
        for (name, channels) in audio {
            mux.add_audio(name, channels)?;
        }
        Ok(mux)
    }

    /// Agrega una pista AAC y devuelve su número; también vale con el archivo empezado.
    pub fn add_audio(&mut self, name: String, channels: u16) -> Result<usize> {
        let mut config = TrackConfig::from(AacConfig {
            bitrate: if channels == 1 { 96_000 } else { 128_000 },
            chan_conf: if channels == 1 {
                ChannelConfig::Mono
            } else {
                ChannelConfig::Stereo
            },
            ..Default::default()
        });
        config.timescale = AUDIO_CLOCK;
        self.writer.add_track(&config)?;
        self.names.push(name);
        Ok(self.names.len() - 1)
    }

    /// One picture, already length-prefixed. Times in `VIDEO_CLOCK` ticks.
    pub fn video(&mut self, start: u64, duration: u64, key: bool, bytes: Vec<u8>) -> Result<()> {
        self.reordered(start, start, duration, key, bytes)
    }

    /// Un fotograma en el lugar `start` del orden de decodificar, que se ve en `shown`. Con
    /// fotogramas B puede verse antes: la diferencia negativa es válida en un `ctts` de
    /// versión 1 y evita una lista de edición, que Windows no tiene en cuenta.
    pub fn reordered(
        &mut self,
        start: u64,
        shown: u64,
        duration: u64,
        key: bool,
        bytes: Vec<u8>,
    ) -> Result<()> {
        if bytes.is_empty() {
            return Err(tr!("Paquete de video sin datos.", "Video packet with no data.").into());
        }
        self.writer.write_sample(
            1,
            &Mp4Sample {
                start_time: start,
                duration: duration.max(1).try_into()?,
                rendering_offset: (shown as i64 - start as i64).try_into()?,
                is_sync: key,
                bytes: Bytes::from(bytes),
            },
        )?;
        Ok(())
    }

    /// One AAC block of 1024 samples; `None` writes silence.
    pub fn audio(
        &mut self,
        track: usize,
        block: u64,
        channels: u16,
        data: Option<&[u8]>,
    ) -> Result<()> {
        let silence = if channels == 1 {
            SILENCE_MONO
        } else {
            SILENCE_STEREO
        };
        self.writer.write_sample(
            (track + 2).try_into()?,
            &Mp4Sample {
                start_time: block * u64::from(AAC_BLOCK),
                duration: AAC_BLOCK,
                rendering_offset: 0,
                is_sync: true,
                bytes: data.map_or_else(|| Bytes::from_static(silence), Bytes::copy_from_slice),
            },
        )?;
        Ok(())
    }

    /// Teclas y botones del clip, para poder mostrarlos encima.
    pub fn keys(&mut self, presses: Presses) {
        self.keys = presses;
    }

    pub fn finish(mut self) -> Result<()> {
        self.writer.write_end()?;
        self.writer.into_writer().flush()?;
        label_tracks(
            &self.path,
            self.names.iter().map(String::as_str),
            self.record.as_ref(),
            &self.keys,
        )?;
        Ok(())
    }
}

/// Las teclas y botones guardados con un clip; vacío si no tiene.
pub fn presses(path: &Path) -> Presses {
    let Ok(movie) = movie(path) else {
        return Vec::new();
    };
    let mut rest = &movie[..];
    while rest.len() >= 8 {
        let size = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(contents) = rest.get(8..size) else {
            break;
        };
        if &rest[4..8] == b"uuid"
            && let Some(data) = contents.strip_prefix(&KEYS)
        {
            return keys::decode(data);
        }
        rest = &rest[size..];
    }
    Vec::new()
}

/// Parámetros de la pista HEVC o AV1 de un archivo, si la primera de video es una de ellas.
pub fn parameters(path: &Path) -> Option<Parameters> {
    fn inside<'a>(mut data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
        while data.len() >= 8 {
            let size = u32::from_be_bytes(data[..4].try_into().ok()?) as usize;
            let contents = data.get(8..size)?;
            if &data[4..8] == kind {
                return Some(contents);
            }
            data = &data[size..];
        }
        None
    }
    let movie = movie(path).ok()?;
    let mut rest = &movie[..];
    while rest.len() >= 8 {
        let size = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let track = rest.get(8..size)?;
        let table = (&rest[4..8] == b"trak")
            .then(|| inside(track, b"mdia"))
            .flatten()
            .filter(|media| {
                inside(media, b"hdlr").is_some_and(|handler| handler.get(8..12) == Some(b"vide"))
            })
            .and_then(|media| inside(inside(inside(media, b"minf")?, b"stbl")?, b"stsd"));
        if let Some(table) = table {
            let entries = table.get(8..)?;
            for (entry, record, codec) in [
                (b"hvc1", b"hvcC", Codec::Hevc),
                (b"hev1", b"hvcC", Codec::Hevc),
                (b"av01", b"av1C", Codec::Av1),
            ] {
                if let Some(found) = inside(entries, entry) {
                    return Parameters::from_record(codec, inside(found.get(78..)?, record)?);
                }
            }
            return None;
        }
        rest = &rest[size..];
    }
    None
}

/// El índice del archivo, sin su cabecera.
fn movie(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut offset = 0;
    while offset < length {
        let mut header = [0; 8];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut header)?;
        let kind: [u8; 4] = header[4..].try_into().unwrap();
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let mut start = 8;
        if size == 1 {
            file.read_exact(&mut header)?;
            size = u64::from_be_bytes(header);
            start = 16;
        }
        if size < start || size > length - offset {
            return Err(invalid_atoms());
        }
        if &kind == b"moov" {
            if size > MAX_INDEX {
                return Err(invalid_atoms());
            }
            let mut movie = vec![0; (size - start) as usize];
            file.read_exact(&mut movie)?;
            return Ok(movie);
        }
        offset += size;
    }
    Err(invalid_atoms())
}

/// Una grabación manual de varias horas necesita un índice grande.
const MAX_INDEX: u64 = 512 * 1024 * 1024;

/// Annex B (start codes) to length-prefixed units.
pub fn length_prefixed(packet: &[u8]) -> Result<Vec<u8>> {
    let mut avcc = Vec::with_capacity(packet.len());
    for nalu in crate::annex_b::units(packet).filter(|nalu| !nalu.is_empty()) {
        avcc.extend_from_slice(&u32::try_from(nalu.len())?.to_be_bytes());
        avcc.extend_from_slice(nalu);
    }
    Ok(avcc)
}

/// Como `length_prefixed`, pero sin copiar el paquete cuando todos sus códigos de
/// inicio son de 4 bytes (lo habitual en el codificador): cada código se reemplaza
/// por la longitud de su unidad en el mismo lugar.
pub fn into_length_prefixed(mut packet: Vec<u8>) -> Result<Vec<u8>> {
    let base = packet.as_ptr() as usize;
    let layout: Vec<(usize, usize)> = crate::annex_b::units(&packet)
        .filter(|nalu| !nalu.is_empty())
        .map(|nalu| (nalu.as_ptr() as usize - base, nalu.len()))
        .collect();
    let mut end = 0;
    for &(start, len) in &layout {
        if start != end + 4 || packet[end..start] != [0, 0, 0, 1] {
            return length_prefixed(&packet);
        }
        end = start + len;
    }
    if layout.is_empty() || end != packet.len() {
        return length_prefixed(&packet);
    }
    for (start, len) in layout {
        packet[start - 4..start].copy_from_slice(&u32::try_from(len)?.to_be_bytes());
    }
    Ok(packet)
}

pub fn write(
    path: &Path,
    file: File,
    video: &Video,
    frames: &[Frame],
    audio: &Audio,
    keys: &[(f64, u32)],
) -> Result<()> {
    let origin = frames
        .first()
        .filter(|frame| frame.is_keyframe)
        .ok_or(tr!("Falta un fotograma clave.", "A keyframe is missing."))?
        .timestamp;
    let end = frames
        .last()
        .ok_or(tr!("Falta video.", "Video is missing."))?
        .timestamp
        + Duration::from_nanos(1_000_000_000 / u64::from(video.fps));
    let silence;
    let tracks: Vec<_> = match audio {
        Audio::Mixed(mix) => {
            silence = History {
                name: MIX.get().into(),
                channels: 2,
                packets: Default::default(),
                wave: Default::default(),
            };
            vec![mix.as_ref().unwrap_or(&silence)]
        }
        Audio::Separate(history) => {
            let mut tracks: Vec<_> = history
                .values()
                .filter(|track| {
                    track
                        .packets
                        .iter()
                        .any(|packet| (origin..end).contains(&packet.timestamp))
                })
                .collect();
            tracks.sort_by(|a, b| {
                (!MIX.is(&a.name))
                    .cmp(&!MIX.is(&b.name))
                    .then_with(|| a.name.cmp(&b.name))
            });
            tracks
        }
    };

    let mut mux = Mux::create(
        path,
        file,
        video,
        tracks.iter().map(|t| (t.name.clone(), t.channels)),
    )?;
    let mut audio = tracks
        .iter()
        .map(|track| AudioSamples::new(track, origin))
        .collect::<Vec<_>>();
    let blocks = ticks(end - origin, AUDIO_CLOCK).div_ceil(u64::from(AAC_BLOCK));
    let mut block = 0;
    for (index, frame) in frames.iter().enumerate() {
        let relative = frame.timestamp.saturating_sub(origin);
        let start = ticks(relative, VIDEO_CLOCK);
        while block < blocks && block * u64::from(AAC_BLOCK) <= ticks(relative, AUDIO_CLOCK) {
            write_audio_block(&mut mux, &mut audio, block)?;
            block += 1;
        }
        let next = frames.get(index + 1).map_or(end, |frame| frame.timestamp);
        let duration = ticks(next.saturating_sub(origin), VIDEO_CLOCK)
            .saturating_sub(start)
            .max(1);
        let packet = frame.sample(&video.parameters)?;
        mux.video(start, duration, frame.is_keyframe, packet)?;
    }
    while block < blocks {
        write_audio_block(&mut mux, &mut audio, block)?;
        block += 1;
    }
    mux.keys(keys.to_vec());
    mux.finish()
}

pub struct AudioSamples<'a> {
    packets: Vec<(u64, &'a [u8])>,
    position: usize,
    channels: u16,
}

impl<'a> AudioSamples<'a> {
    pub fn new(track: &'a History, origin: Duration) -> Self {
        let mut packets: Vec<_> = track
            .packets
            .iter()
            .filter(|packet| packet.timestamp >= origin)
            .map(|packet| {
                let position = ticks(packet.timestamp - origin, AUDIO_CLOCK);
                let block = (position + u64::from(AAC_BLOCK) / 2) / u64::from(AAC_BLOCK);
                (block, packet.data.as_slice())
            })
            .collect();
        packets.sort_by_key(|packet| packet.0);
        Self {
            packets,
            position: 0,
            channels: track.channels,
        }
    }

    pub fn sample(&mut self, index: u64) -> Option<&'a [u8]> {
        while self
            .packets
            .get(self.position)
            .is_some_and(|packet| packet.0 < index)
        {
            self.position += 1;
        }
        match self.packets.get(self.position) {
            Some(&(block, data)) if block == index => {
                self.position += 1;
                Some(data)
            }
            _ => None,
        }
    }
}

fn write_audio_block(mux: &mut Mux, tracks: &mut [AudioSamples<'_>], block: u64) -> Result<()> {
    for (index, track) in tracks.iter_mut().enumerate() {
        let data = track.sample(block);
        mux.audio(index, block, track.channels, data)?;
    }
    Ok(())
}

/// Pone nombre a las pistas de audio y describe el video con su códec real.
fn label_tracks<'a>(
    path: &Path,
    mut names: impl Iterator<Item = &'a str>,
    record: Option<&(Codec, Vec<u8>)>,
    keys: &[(f64, u32)],
) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    let mut offset = 0;
    while offset < length {
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let kind: [u8; 4] = header[4..].try_into().unwrap();
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let mut header_size = 8;
        if size == 1 {
            file.read_exact(&mut header)?;
            size = u64::from_be_bytes(header);
            header_size = 16;
        }
        if size < header_size || size > length - offset {
            return Err(invalid_atoms());
        }
        if &kind == b"moov" {
            // Media Foundation finaliza con moov después de mdat. Al reescribir
            // ese índice, los offsets de los datos ya guardados siguen vigentes.
            if offset + size != length || size > MAX_INDEX {
                return Err(invalid_atoms());
            }
            let mut movie = vec![0; (size - header_size) as usize];
            file.read_exact(&mut movie)?;
            let mut movie = rewrite_tracks(&movie, &mut names, &mut 0, None, record)?;
            if !keys.is_empty() {
                let mut data = KEYS.to_vec();
                data.extend(keys::encode(keys));
                movie.extend(atom(b"uuid", &data)?);
            }
            if names.next().is_some() {
                return Err(invalid_atoms());
            }
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(&atom(b"moov", &movie)?)?;
            let end = file.stream_position()?;
            file.set_len(end)?;
            return Ok(());
        }
        offset += size;
        file.seek(SeekFrom::Start(offset))?;
    }
    Err(invalid_atoms())
}

fn audio_handler(mut data: &[u8]) -> io::Result<bool> {
    while !data.is_empty() {
        if data.len() < 8 {
            return Err(invalid_atoms());
        }
        let size = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        if !(8..=data.len()).contains(&size) {
            return Err(invalid_atoms());
        }
        let kind = &data[4..8];
        let contents = &data[8..size];
        if kind == b"mdia" {
            return audio_handler(contents);
        }
        if kind == b"hdlr" {
            return Ok(contents.get(8..12) == Some(b"soun"));
        }
        data = &data[size..];
    }
    Ok(false)
}

fn rewrite_tracks<'a>(
    mut data: &[u8],
    names: &mut impl Iterator<Item = &'a str>,
    audio_index: &mut usize,
    selected: Option<bool>,
    record: Option<&(Codec, Vec<u8>)>,
) -> io::Result<Vec<u8>> {
    let mut result = Vec::with_capacity(data.len());
    while !data.is_empty() {
        if data.len() < 8 {
            return Err(invalid_atoms());
        }
        let size = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        if !(8..=data.len()).contains(&size) {
            return Err(invalid_atoms());
        }
        let kind: &[u8; 4] = data[4..8].try_into().unwrap();
        let contents = &data[8..size];
        match kind {
            b"trak" => {
                let selected = if audio_handler(contents)? {
                    let enabled = *audio_index == 0;
                    *audio_index += 1;
                    Some(enabled)
                } else {
                    None
                };
                result.extend(atom(
                    kind,
                    &rewrite_tracks(contents, names, audio_index, selected, record)?,
                )?);
            }
            b"mdia" => result.extend(atom(
                kind,
                &rewrite_tracks(contents, names, audio_index, selected, record)?,
            )?),
            b"minf" | b"stbl" => result.extend(atom(
                kind,
                &rewrite_tracks(contents, names, audio_index, selected, record)?,
            )?),
            b"stsd" => {
                if contents.len() < 8 {
                    return Err(invalid_atoms());
                }
                let mut entries = contents[..8].to_vec();
                entries.extend(rewrite_tracks(
                    &contents[8..],
                    names,
                    audio_index,
                    selected,
                    record,
                )?);
                result.extend(atom(kind, &entries)?);
            }
            b"avc1" => {
                if contents.len() < 78 {
                    return Err(invalid_atoms());
                }
                let mut entry = contents[..78].to_vec();
                entry.extend(rewrite_tracks(
                    &contents[78..],
                    names,
                    audio_index,
                    selected,
                    record,
                )?);
                // ISO nclx: primarias, transferencia y matriz BT.709; rango limitado.
                entry.extend(atom(b"colr", b"nclx\0\x01\0\x01\0\x01\0")?);
                let kind = record.map_or(*kind, |(codec, _)| codec.brand());
                result.extend(atom(&kind, &entry)?);
            }
            b"avcC" if let Some((codec, record)) = record => {
                let kind = if *codec == Codec::Av1 {
                    b"av1C"
                } else {
                    b"hvcC"
                };
                result.extend(atom(kind, record)?);
            }
            b"ctts" if !contents.is_empty() => {
                // La librería escribe la versión 0, que no admite diferencias negativas.
                let mut offsets = contents.to_vec();
                offsets[0] = 1;
                result.extend(atom(kind, &offsets)?);
            }
            b"colr" => {}
            b"tkhd" if selected.is_some() => {
                let mut header = contents.to_vec();
                let group_offset = match header.first() {
                    Some(0) => 34,
                    Some(1) => 42,
                    _ => return Err(invalid_atoms()),
                };
                if header.len() < group_offset + 2 {
                    return Err(invalid_atoms());
                }
                // Mezcla y pistas individuales son alternativas, nunca una suma al reproducir.
                header[3] = (header[3] & !1) | u8::from(selected == Some(true));
                header[group_offset..group_offset + 2].copy_from_slice(&1u16.to_be_bytes());
                result.extend(atom(kind, &header)?);
            }
            b"hdlr" if contents.get(8..12) == Some(b"soun") && contents.len() >= 24 => {
                let mut label = contents[..24].to_vec();
                label.extend_from_slice(names.next().ok_or_else(invalid_atoms)?.as_bytes());
                label.push(0);
                result.extend(atom(kind, &label)?);
            }
            _ => result.extend_from_slice(&data[..size]),
        }
        data = &data[size..];
    }
    Ok(result)
}

fn atom(kind: &[u8; 4], data: &[u8]) -> io::Result<Vec<u8>> {
    let size = u32::try_from(data.len() + 8).map_err(|_| invalid_atoms())?;
    let mut bytes = Vec::with_capacity(size as usize);
    bytes.extend_from_slice(&size.to_be_bytes());
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(data);
    Ok(bytes)
}

fn invalid_atoms() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        tr!(
            "El índice MP4 de Media Foundation tiene una estructura inesperada.",
            "The Media Foundation MP4 index has an unexpected structure."
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convierte_en_el_lugar_igual_que_copiando() {
        let packets: [&[u8]; 4] = [
            &[
                0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5, 6,
            ],
            // Código de 3 bytes: se copia.
            &[0, 0, 1, 0x65, 1, 2, 0, 0, 0, 1, 0x41, 3],
            // Datos antes del primer código: se copia.
            &[9, 0, 0, 0, 1, 0x65, 7],
            &[0, 0, 0, 1, 0x65],
        ];
        for packet in packets {
            let copied = length_prefixed(packet).unwrap();
            let original = packet.to_vec();
            let pointer = original.as_ptr();
            let converted = into_length_prefixed(original).unwrap();
            assert_eq!(converted, copied, "{packet:?}");
            if packet.starts_with(&[0, 0, 0, 1]) {
                assert_eq!(converted.as_ptr(), pointer, "{packet:?}");
            }
        }
    }
}
