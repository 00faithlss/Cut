//! A recorded clip: its tracks, its shape and, for H.264 MP4 files, where every video
//! sample is, so the untouched part can be copied without encoding it again.
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

use windows::{
    Win32::Media::MediaFoundation::*,
    core::{GUID, HSTRING, Interface},
};

use super::model::Recorded;
use crate::lang::{Label, text};
use crate::{
    codec::{Codec, Parameters},
    keys::Presses,
    replay::Result,
};

pub const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
pub const MIX: Label = text("Mezcla", "Mix");
pub const MIC: Label = text("Micrófono", "Microphone");

/// Media Foundation, started once per process and left running until it ends.
pub fn start() -> windows::core::Result<()> {
    static STARTED: std::sync::OnceLock<windows::core::Result<()>> = std::sync::OnceLock::new();
    STARTED
        .get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) })
        .clone()
}

pub fn attributes() -> windows::core::Result<IMFAttributes> {
    let mut result = None;
    unsafe { MFCreateAttributes(&mut result, 4)? };
    result.ok_or_else(windows::core::Error::empty)
}

pub fn open_reader(
    path: &Path,
    options: Option<&IMFAttributes>,
) -> windows::core::Result<IMFSourceReader> {
    start()?;
    unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), options) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Game,
    Discord,
    Spotify,
    Mic,
}

/// Where the sound of a track comes from.
#[derive(Clone, Debug)]
pub enum Source {
    /// AAC packets read straight from the file, with exact times.
    Aac {
        rate: u32,
        config: [u8; 2],
        samples: Arc<Vec<Sample>>,
    },
    /// Any other container or codec, through Media Foundation.
    Stream(u32),
}

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub name: String,
    pub kind: Kind,
    pub is_mix: bool,
    pub channels: u16,
    pub source: Source,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    /// Presentation time and duration in seconds.
    pub time: f64,
    pub dur: f64,
    pub key: bool,
}

/// What is needed to copy the video samples as they are.
#[derive(Clone, Debug)]
pub struct Index {
    pub parameters: Parameters,
    pub samples: Vec<Sample>,
}

/// The index of a file whose video can be read sample by sample.
pub fn index(path: &Path) -> Result<Option<Index>> {
    Ok(parse(path)?.index())
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub dur: f64,
    pub recorded: Recorded,
    pub tracks: Vec<AudioTrack>,
    /// None when the file can't be copied sample by sample (another codec, B-frames…).
    pub index: Option<Index>,
    /// Teclas y mouse durante el clip. La Biblioteca no las lee al hacer la lista.
    pub presses: Presses,
}

struct Stream {
    index: u32,
    major: GUID,
}

fn streams(reader: &IMFSourceReader) -> Result<Vec<Stream>> {
    unsafe {
        let mut raw = std::ptr::null_mut();
        reader.GetServiceForStream(
            MF_SOURCE_READER_MEDIASOURCE.0 as u32,
            &GUID::zeroed(),
            &IMFMediaSource::IID,
            &mut raw,
        )?;
        let source = IMFMediaSource::from_raw(raw);
        let presentation = source.CreatePresentationDescriptor()?;
        let mut list = Vec::new();
        for index in 0..presentation.GetStreamDescriptorCount()? {
            let mut selected = Default::default();
            let mut stream = None;
            presentation.GetStreamDescriptorByIndex(index, &mut selected, &mut stream)?;
            let stream = stream.ok_or(tr!(
                "El MP4 tiene una pista que no se puede leer.",
                "The MP4 has a track that can't be read."
            ))?;
            list.push(Stream {
                index,
                major: stream.GetMediaTypeHandler()?.GetMajorType()?,
            });
        }
        Ok(list)
    }
}

pub fn pair(media: &IMFMediaType, key: &GUID) -> Option<(u32, u32)> {
    let value = unsafe { media.GetUINT64(key).ok()? };
    Some(((value >> 32) as u32, value as u32))
}

/// The visible size: decoders pad the picture to multiples of 16.
pub fn visible_size(media: &IMFMediaType) -> Option<(u32, u32)> {
    let mut area = MFVideoArea::default();
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            (&raw mut area).cast::<u8>(),
            std::mem::size_of::<MFVideoArea>(),
        )
    };
    let found = unsafe { media.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None) }.is_ok();
    if found && area.Area.cx > 0 && area.Area.cy > 0 {
        return Some((area.Area.cx as u32, area.Area.cy as u32));
    }
    pair(media, &MF_MT_FRAME_SIZE)
}

impl Clip {
    /// Inicio de la muestra visible. Sin un índice en orden de presentación
    /// se deja la selección de la imagen al decodificador.
    pub fn frame_time(&self, time: f64) -> f64 {
        let Some(index) = &self.index else {
            return time;
        };
        let end = index
            .samples
            .partition_point(|frame| frame.time <= time + 1e-4);
        index.samples[..end].last().map_or(time, |frame| frame.time)
    }

    pub fn open_audio(path: &Path) -> Result<Self> {
        let reader = open_reader(path, None)?;
        let found = match parse(path) {
            Ok(file) if file.audio_known && !file.audio.is_empty() => file.audio,
            _ => media_tracks(&reader, &streams(&reader)?)?,
        };
        if found.is_empty() {
            return Err(tr!("Este archivo no tiene audio.", "This file has no audio.").into());
        }
        let duration = unsafe {
            reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?
        };
        let dur = u64::try_from(&duration)? as f64 / 1e7;
        if dur <= 0. {
            return Err(tr!(
                "No se pudo leer la duración del audio.",
                "Couldn't read the audio length."
            )
            .into());
        }
        let title = path.file_stem().unwrap_or_default().to_string_lossy();
        let mut tracks = lanes(found);
        if let [track] = &mut tracks[..] {
            track.name = title.into_owned();
            track.is_mix = false;
        } else {
            for track in &mut tracks {
                track.name = format!("{} · {title}", track.name);
            }
        }
        // Comprueba que se puede decodificar cada pista.
        for track in &tracks {
            super::audio::Lane::open(path, track)?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            dur,
            tracks,
            index: None,
            presses: Presses::new(),
            recorded: Recorded {
                w: 0,
                h: 0,
                fps: 0,
                mbps: 0.,
                codec: Codec::H264,
            },
        })
    }

    /// Para listar clips de Cut basta la cabecera. El reproductor y el Editor
    /// abren el índice completo solo después de elegir un clip.
    pub fn for_library(path: &Path) -> Result<Self> {
        if let Some(clip) = cut_summary(path) {
            return Ok(clip);
        }
        let mut clip = Self::open(path)?;
        clip.index = None;
        for track in &mut clip.tracks {
            if let Source::Aac { samples, .. } = &mut track.source {
                *samples = Arc::default();
            }
        }
        Ok(clip)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let reader = open_reader(path, None)?;
        let streams = streams(&reader)?;
        let video = streams
            .iter()
            .find(|s| s.major == MFMediaType_Video)
            .ok_or(tr!(
                "Este archivo no tiene video.",
                "This file has no video."
            ))?;
        let media = unsafe { reader.GetNativeMediaType(video.index, 0)? };
        let (w, h) = visible_size(&media).ok_or(tr!(
            "No se pudo leer el tamaño del video.",
            "Couldn't read the video size."
        ))?;
        let rate = pair(&media, &MF_MT_FRAME_RATE)
            .filter(|(n, d)| *n > 0 && *d > 0)
            .map(|(n, d)| f64::from(n) / f64::from(d));
        let parsed = parse(path);
        let container = unsafe {
            reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|value| u64::try_from(&value).ok())
                .map_or(0., |v| v as f64 / 1e7)
        };
        let (dur, fps, bits) = match &parsed {
            Ok(file) if !file.samples.is_empty() => {
                let last = file.samples[file.samples.len() - 1];
                let dur = last.time + last.dur;
                let bytes: u64 = file.samples.iter().map(|s| u64::from(s.size)).sum();
                (
                    dur,
                    file.samples.len() as f64 / dur,
                    bytes as f64 * 8. / dur,
                )
            }
            _ => {
                let size = std::fs::metadata(path)?.len();
                let bits = size as f64 * 8. / container.max(0.1);
                (container, rate.unwrap_or(30.), bits)
            }
        };
        if !(dur.is_finite() && dur > 0.) {
            return Err(tr!(
                "No se pudo leer la duración del video.",
                "Couldn't read the video length."
            )
            .into());
        }
        let tracks = match &parsed {
            // Media Foundation lists the streams in another order, so the names only
            // match when the packets come from the same table they do.
            Ok(file) if file.audio_known => file.audio.clone(),
            _ => media_tracks(&reader, &streams)?,
        };
        Ok(Self {
            path: path.to_path_buf(),
            dur,
            recorded: Recorded {
                w,
                h,
                fps: nominal_fps(fps),
                mbps: (bits / 1e6).round().max(1.),
                codec: unsafe { media.GetGUID(&MF_MT_SUBTYPE) }.map_or(Codec::H264, |kind| {
                    if [MFVideoFormat_HEVC, MFVideoFormat_HEVC_ES].contains(&kind) {
                        Codec::Hevc
                    } else if kind == MFVideoFormat_AV1 {
                        Codec::Av1
                    } else {
                        Codec::H264
                    }
                }),
            },
            tracks: lanes(tracks),
            index: parsed.ok().and_then(Parsed::index),
            presses: crate::mp4::presses(path),
        })
    }

    #[cfg(test)]
    pub fn blank(dur: f64) -> Self {
        Self {
            path: PathBuf::new(),
            dur,
            recorded: Recorded {
                w: 1920,
                h: 1080,
                fps: 60,
                mbps: 20.,
                codec: Codec::H264,
            },
            tracks: Vec::new(),
            index: None,
            presses: Presses::new(),
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    pub fn stem(&self) -> String {
        self.path
            .file_stem()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Nombre de un recorte; el de otro recorte no repite el sufijo.
    pub fn trimmed_stem(&self) -> String {
        crate::library::trimmed_stem(&self.stem())
    }

    /// Bytes of one video sample, length-prefixed as they are in the file.
    pub fn read(file: &mut File, sample: &Sample, out: &mut Vec<u8>) -> std::io::Result<()> {
        out.resize(sample.size as usize, 0);
        file.seek(SeekFrom::Start(sample.offset))?;
        file.read_exact(out)
    }
}

pub fn media<'a>(root: &'a Clip, sources: &'a [Arc<Clip>], id: Option<usize>) -> Option<&'a Clip> {
    match id {
        Some(id) => sources.get(id).map(Arc::as_ref),
        None => Some(root),
    }
}

pub fn audio_source<'a>(
    root: &'a Clip,
    sources: &'a [Arc<Clip>],
    index: usize,
    track: &super::model::Track,
) -> Option<(&'a Clip, &'a AudioTrack)> {
    let origin = track.origin.as_ref();
    let clip = media(root, sources, origin.map(|origin| origin.media))?;
    Some((
        clip,
        clip.tracks
            .get(origin.map_or(index, |origin| origin.track))?,
    ))
}

/// The editable tracks. Cut writes the mix next to the separate tracks: the mix is what
/// they add up to, so it only counts when it is the only one.
#[derive(Clone)]
struct Found {
    name: String,
    channels: u16,
    source: Source,
}

fn media_tracks(reader: &IMFSourceReader, streams: &[Stream]) -> Result<Vec<Found>> {
    let mut found = Vec::new();
    for stream in streams.iter().filter(|s| s.major == MFMediaType_Audio) {
        let media = unsafe { reader.GetNativeMediaType(stream.index, 0)? };
        let channels = unsafe { media.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2);
        found.push(Found {
            name: String::new(),
            channels: channels as u16,
            source: Source::Stream(stream.index),
        });
    }
    Ok(found)
}

fn lanes(found: Vec<Found>) -> Vec<AudioTrack> {
    let separate = found.iter().any(|track| !MIX.is(&track.name));
    let single = found.len() == 1;
    let mut list: Vec<_> = found
        .into_iter()
        .filter(|track| single || !separate || !MIX.is(&track.name))
        .enumerate()
        .map(|(i, track)| {
            let name = track.name;
            let generic = name.is_empty() || MIX.is(&name) || name.ends_with("Handler");
            let name = match (single, generic) {
                (true, _) if generic => tr!("Audio (mezcla)", "Audio (mix)").to_string(),
                (false, true) => trf!("Pista {}", "Track {}", i + 1),
                _ => name,
            };
            let lower = name.to_lowercase();
            let kind = if MIC.is(&name) {
                Kind::Mic
            } else if lower.contains("discord") {
                Kind::Discord
            } else if lower.contains("spotify") {
                Kind::Spotify
            } else {
                Kind::Game
            };
            AudioTrack {
                name,
                kind,
                is_mix: single,
                channels: track.channels,
                source: track.source,
            }
        })
        .collect();
    // The microphone goes last, like in the mixer.
    list.sort_by_key(|track| track.kind == Kind::Mic);
    list
}

fn nominal_fps(fps: f64) -> u32 {
    // Por ejemplo, 119,97 imágenes por segundo corresponden a 120 FPS.
    [24., 25., 30., 50., 60., 90., 120., 144., 240.]
        .into_iter()
        .find(|known: &f64| (known - fps).abs() / known < 0.02)
        .unwrap_or_else(|| fps.round().max(1.)) as u32
}

/// Reconoce el formato que escribe Mux. Para otras variantes de MP4 se usa
/// la lectura general con Media Foundation.
fn cut_summary(path: &Path) -> Option<Clip> {
    let file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let movie = ::mp4::Mp4Reader::read_header(BufReader::new(file), size).ok()?;
    let [isom, iso2, format, mp41] = movie.compatible_brands() else {
        return None;
    };
    if movie.timescale() != crate::mp4::MOVIE_CLOCK
        || movie.is_fragmented()
        || isom.value != *b"isom"
        || iso2.value != *b"iso2"
        || mp41.value != *b"mp41"
    {
        return None;
    }
    let codec = Codec::ALL
        .into_iter()
        .find(|codec| codec.brand() == format.value)?;
    let video = movie.tracks().get(&1)?;
    let table = &video.trak.mdia.minf.stbl;
    if video.timescale() != crate::mp4::VIDEO_CLOCK
        || video.width() == 0
        || video.height() == 0
        || !matches!(video.track_type(), Ok(::mp4::TrackType::Video))
        || table.ctts.is_some()
        || table.stsz.sample_count == 0
        || table.stsz.sample_sizes.len() != table.stsz.sample_count as usize
    {
        return None;
    }
    let dur = video.trak.mdia.mdhd.duration as f64 / f64::from(video.timescale());
    if dur <= 0. {
        return None;
    }
    let bytes: u64 = table.stsz.sample_sizes.iter().map(|&n| u64::from(n)).sum();
    let mut audio = Vec::new();
    for id in 2..=movie.tracks().len() as u32 {
        let track = movie.tracks().get(&id)?;
        let (channels, rate, config) = aac_format(track)?;
        audio.push(Found {
            name: track.trak.mdia.hdlr.name.trim_end_matches('\0').to_string(),
            channels,
            source: Source::Aac {
                rate,
                config,
                samples: Arc::default(),
            },
        });
    }
    Some(Clip {
        path: path.to_path_buf(),
        dur,
        recorded: Recorded {
            w: video.width().into(),
            h: video.height().into(),
            fps: nominal_fps(f64::from(table.stsz.sample_count) / dur),
            mbps: (bytes as f64 * 8. / dur / 1e6).round().max(1.),
            codec,
        },
        tracks: lanes(audio),
        index: None,
        presses: Presses::new(),
    })
}

struct Parsed {
    samples: Vec<Sample>,
    audio: Vec<Found>,
    /// Every audio track is AAC that can be read from the file.
    audio_known: bool,
    copyable: Option<Parameters>,
}

impl Parsed {
    fn index(self) -> Option<Index> {
        Some(Index {
            parameters: self.copyable?,
            samples: self.samples,
        })
    }
}

fn parse(path: &Path) -> Result<Parsed> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let movie = ::mp4::Mp4Reader::read_header(BufReader::new(file), length)?;
    let mut ids: Vec<_> = movie.tracks().keys().copied().collect();
    ids.sort_unstable();
    let mut result = Parsed {
        samples: Vec::new(),
        audio: Vec::new(),
        audio_known: true,
        copyable: None,
    };
    for id in ids {
        let track = &movie.tracks()[&id];
        let handler = &track.trak.mdia.hdlr;
        match track.track_type() {
            Ok(::mp4::TrackType::Audio) => match aac(track) {
                Some((channels, source)) => result.audio.push(Found {
                    name: handler.name.trim_end_matches('\0').to_string(),
                    channels,
                    source,
                }),
                None => result.audio_known = false,
            },
            Ok(::mp4::TrackType::Video) if result.samples.is_empty() => {
                let table = &track.trak.mdia.minf.stbl;
                result.samples = samples(track)?;
                let edited = track.trak.edts.as_ref().and_then(|e| e.elst.as_ref());
                let plain_edits =
                    edited.is_none_or(|e| e.entries.len() == 1 && e.entries[0].media_time == 0);
                if table.ctts.is_none()
                    && plain_edits
                    && result.samples.first().is_some_and(|s| s.key)
                {
                    result.copyable = match &table.stsd.avc1 {
                        Some(avc) => (avc.avcc.length_size_minus_one & 3 == 3
                            && avc.avcc.sequence_parameter_sets.len() == 1
                            && avc.avcc.picture_parameter_sets.len() == 1)
                            .then(|| Parameters {
                                sps: avc.avcc.sequence_parameter_sets[0].bytes.clone(),
                                pps: avc.avcc.picture_parameter_sets[0].bytes.clone(),
                                ..Default::default()
                            }),
                        None => crate::mp4::parameters(path),
                    };
                }
            }
            _ => {}
        }
    }
    Ok(result)
}

/// AAC-LC at a plain rate; anything else goes through Media Foundation.
fn aac_format(track: &::mp4::Mp4Track) -> Option<(u16, u32, [u8; 2])> {
    let table = &track.trak.mdia.minf.stbl;
    let specific = &table
        .stsd
        .mp4a
        .as_ref()?
        .esds
        .as_ref()?
        .es_desc
        .dec_config
        .dec_specific;
    let rates = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000,
    ];
    let rate = *rates.get(usize::from(specific.freq_index))?;
    if specific.profile != 2 || !(1..=2).contains(&specific.chan_conf) {
        return None;
    }
    let config = [
        specific.profile << 3 | specific.freq_index >> 1,
        specific.freq_index << 7 | specific.chan_conf << 3,
    ];
    Some((u16::from(specific.chan_conf), rate, config))
}

fn aac(track: &::mp4::Mp4Track) -> Option<(u16, Source)> {
    let (channels, rate, config) = aac_format(track)?;
    let mut list = samples(track).ok()?;
    if list.is_empty() {
        return None;
    }
    // An edit list skips the encoder's delay at the beginning.
    if let Some(edits) = track.trak.edts.as_ref().and_then(|e| e.elst.as_ref()) {
        let [edit] = &edits.entries[..] else {
            return None;
        };
        let skip = edit.media_time as f64 / f64::from(track.timescale());
        for sample in &mut list {
            sample.time -= skip;
        }
    }
    Some((
        channels,
        Source::Aac {
            rate,
            config,
            samples: Arc::new(list),
        },
    ))
}

fn samples(track: &::mp4::Mp4Track) -> Result<Vec<Sample>> {
    let table = &track.trak.mdia.minf.stbl;
    let timescale = track.timescale();
    let broken = || {
        tr!(
            "El índice del MP4 está dañado.",
            "The MP4 index is damaged."
        )
    };
    let count = table.stsz.sample_count as usize;
    let size = |i: usize| -> Result<u32> {
        if table.stsz.sample_size > 0 {
            return Ok(table.stsz.sample_size);
        }
        Ok(*table.stsz.sample_sizes.get(i).ok_or_else(broken)?)
    };
    let chunks: Vec<u64> = match (&table.stco, &table.co64) {
        (Some(list), _) => list.entries.iter().map(|o| u64::from(*o)).collect(),
        (_, Some(list)) => list.entries.clone(),
        _ => return Err(broken().into()),
    };
    let mut out = Vec::with_capacity(count);
    let mut group = 0;
    'chunks: for (i, &start) in chunks.iter().enumerate() {
        let number = i as u32 + 1;
        while table
            .stsc
            .entries
            .get(group + 1)
            .is_some_and(|next| next.first_chunk <= number)
        {
            group += 1;
        }
        let per_chunk = table
            .stsc
            .entries
            .get(group)
            .ok_or_else(broken)?
            .samples_per_chunk;
        let mut offset = start;
        for _ in 0..per_chunk {
            if out.len() == count {
                break 'chunks;
            }
            let size = size(out.len())?;
            out.push(Sample {
                offset,
                size,
                time: 0.,
                dur: 0.,
                key: table.stss.is_none(),
            });
            offset += u64::from(size);
        }
    }
    if out.len() != count || timescale == 0 {
        return Err(broken().into());
    }
    let mut ticks = 0u64;
    let mut at = 0;
    for entry in &table.stts.entries {
        for _ in 0..entry.sample_count {
            let Some(sample) = out.get_mut(at) else { break };
            sample.time = ticks as f64 / f64::from(timescale);
            sample.dur = f64::from(entry.sample_delta) / f64::from(timescale);
            ticks += u64::from(entry.sample_delta);
            at += 1;
        }
    }
    if let Some(keys) = &table.stss {
        for key in &keys.entries {
            if let Some(sample) = out.get_mut((*key as usize).wrapping_sub(1)) {
                sample.key = true;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(names: &[&str]) -> Vec<AudioTrack> {
        let found = names
            .iter()
            .map(|name| Found {
                name: name.to_string(),
                channels: 2,
                source: Source::Stream(0),
            })
            .collect();
        lanes(found)
    }

    fn named(names: &[&str]) -> Vec<String> {
        tracks(names).into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn las_pistas_separadas_sustituyen_a_la_mezcla_y_el_microfono_va_al_final() {
        assert_eq!(
            named(&[MIX.get(), "Discord", MIC.get(), "Spotify", "deadlock"]),
            ["Discord", "Spotify", "deadlock", MIC.get()]
        );
        assert_eq!(named(&[MIX.get()]), ["Audio (mezcla)"]);
        assert_eq!(named(&["SoundHandler"]), ["Audio (mezcla)"]);
        assert_eq!(named(&["", ""]), ["Pista 1", "Pista 2"]);
        assert!(named(&[]).is_empty());
        assert!(tracks(&["Discord"])[0].is_mix);
        assert!(!tracks(&[MIX.get(), "Discord"])[0].is_mix);
        assert_eq!(named(&[MIX.get(), MIX.get()]), ["Pista 1", "Pista 2"]);
    }
}
