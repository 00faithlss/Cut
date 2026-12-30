//! The clip's sound: random access to each track and the mix of the edit.
use std::{collections::VecDeque, fs::File, mem::ManuallyDrop, path::Path, sync::Arc};

use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, StructuredStorage::PROPVARIANT},
    },
    core::GUID,
};

use super::{
    clip::{self, AudioTrack, Clip, Sample, Source},
    model::{Edit, Seg},
};
use crate::replay::Result;

pub const RATE: u32 = 48_000;
/// Chunks of one second; a lane keeps the last few it used.
const KEEP: usize = 6;
/// AAC frames overlap: the ones before a jump are decoded and thrown away.
const PREROLL: usize = 2;

type Stereo = [f32; 2];

enum Decoder {
    Aac {
        file: File,
        transform: IMFTransform,
        samples: Arc<Vec<Sample>>,
        channels: usize,
        /// Next packet that continues without a jump.
        next: usize,
    },
    Stream {
        reader: IMFSourceReader,
        stream: u32,
        channels: usize,
        /// Windows salta mal dentro de un MP3: solo se lee seguido o desde el principio.
        mp3: bool,
        /// El último bloque leído y la muestra en la que empieza.
        block: Vec<i16>,
        at: i64,
        ended: bool,
    },
}

/// One track, readable at any point.
pub struct Lane {
    decoder: Decoder,
    rate: u32,
    chunks: VecDeque<(i64, Arc<Vec<Stereo>>)>,
}

impl Lane {
    pub fn open(path: &Path, track: &AudioTrack) -> Result<Self> {
        clip::start()?;
        let (decoder, rate) = match &track.source {
            Source::Aac {
                rate,
                config,
                samples,
            } => (
                Decoder::Aac {
                    file: File::open(path)?,
                    transform: aac_decoder(*rate, track.channels, *config)?,
                    samples: samples.clone(),
                    channels: usize::from(track.channels),
                    next: 0,
                },
                *rate,
            ),
            Source::Stream(stream) => {
                let (reader, rate, channels, mp3) = open_stream(path, *stream)?;
                (
                    Decoder::Stream {
                        reader,
                        stream: *stream,
                        channels,
                        mp3,
                        block: Vec::new(),
                        at: 0,
                        ended: false,
                    },
                    rate,
                )
            }
        };
        Ok(Self {
            decoder,
            rate,
            chunks: VecDeque::new(),
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// One second of sound at the track's own rate.
    pub fn chunk(&mut self, n: i64) -> Result<Arc<Vec<Stereo>>> {
        if let Some(found) = self.chunks.iter().position(|(i, _)| *i == n) {
            let chunk = self.chunks.remove(found).unwrap();
            self.chunks.push_back(chunk.clone());
            return Ok(chunk.1);
        }
        let rate = i64::from(self.rate);
        let mut pcm = vec![[0.; 2]; self.rate as usize];
        if n >= 0 {
            self.decoder.fill(self.rate, n * rate, &mut pcm)?;
        }
        let chunk = Arc::new(pcm);
        self.chunks.push_back((n, chunk.clone()));
        if self.chunks.len() > KEEP {
            self.chunks.pop_front();
        }
        Ok(chunk)
    }

    /// The sample at `time` seconds, interpolated when the rate is not 48 kHz.
    fn at(&mut self, time: f64, memo: &mut Option<(i64, Arc<Vec<Stereo>>)>) -> Result<Stereo> {
        let rate = f64::from(self.rate);
        let position = time * rate;
        let base = (position + 1e-6).floor();
        let part = (position - base).clamp(0., 1.) as f32;
        let mut get = |index: i64| -> Result<Stereo> {
            let n = index.div_euclid(i64::from(self.rate));
            if memo.as_ref().is_none_or(|(i, _)| *i != n) {
                *memo = Some((n, self.chunk(n)?));
            }
            let (_, chunk) = memo.as_ref().unwrap();
            Ok(chunk[index.rem_euclid(i64::from(self.rate)) as usize])
        };
        let a = get(base as i64)?;
        if part < 1e-3 {
            return Ok(a);
        }
        let b = get(base as i64 + 1)?;
        Ok([a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part])
    }
}

impl Decoder {
    /// Samples `[from, from + out.len())` counted at `rate`.
    fn fill(&mut self, rate: u32, from: i64, out: &mut [Stereo]) -> Result<()> {
        let to = from + out.len() as i64;
        let place = |time: f64| (time * f64::from(rate)).round() as i64;
        match self {
            Decoder::Aac {
                file,
                transform,
                samples,
                channels,
                next,
            } => {
                let first = samples.partition_point(|s| place(s.time + s.dur) <= from);
                if first >= samples.len() {
                    return Ok(());
                }
                // The previous chunk already left the decoder at this packet.
                let start = if first == *next && first > 0 {
                    first
                } else {
                    unsafe { transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)? };
                    first.saturating_sub(PREROLL)
                };
                let mut bytes = Vec::new();
                let mut i = start;
                while i < samples.len() && place(samples[i].time) < to {
                    Clip::read(file, &samples[i], &mut bytes)?;
                    let pcm = decode(transform, &bytes, samples[i].time)?;
                    put(&pcm, *channels, place(samples[i].time), from, out);
                    i += 1;
                }
                *next = i;
                // A packet that crosses into the next second is decoded again with it.
                if i > 0 && place(samples[i - 1].time + samples[i - 1].dur) > to {
                    *next = usize::MAX;
                }
            }
            Decoder::Stream {
                reader,
                stream,
                channels,
                mp3,
                block,
                at,
                ended,
            } => {
                let after = |block: &[i16], at: i64| at + (block.len() / *channels) as i64;
                // Cada salto deja un corte, así que se sigue leyendo mientras se pueda.
                let far = !*mp3 && from > after(block, *at) + i64::from(rate);
                let mut jumped = from < *at || far;
                if jumped {
                    let begin = if *mp3 {
                        0.
                    } else {
                        (from as f64 / f64::from(rate) - 0.1).max(0.)
                    };
                    let position = PROPVARIANT::from((begin * 1e7) as i64);
                    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position)? };
                    block.clear();
                    *at = 0;
                    *ended = false;
                }
                loop {
                    put(block, *channels, *at, from, out);
                    let expected = after(block, *at);
                    if *ended || expected >= to {
                        break;
                    }
                    let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
                    unsafe {
                        reader.ReadSample(
                            *stream,
                            0,
                            None,
                            Some(&mut flags),
                            Some(&mut time),
                            Some(&mut sample),
                        )?;
                    }
                    *ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                    block.clear();
                    *at = expected;
                    if let Some(sample) = sample {
                        *block = samples_of(&sample)?;
                        // La marca de tiempo solo manda tras un salto o si falta sonido. En
                        // un MP3 es aproximada: los bloques van uno detrás del otro.
                        let marked = place(time as f64 / 1e7);
                        let gap = (marked - expected).abs() > i64::from(rate) / 20;
                        if !*mp3 && (jumped || gap) {
                            *at = marked;
                        }
                        jumped = false;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Copy decoded samples that begin at `at` into the window that begins at `from`.
fn put(pcm: &[i16], channels: usize, at: i64, from: i64, out: &mut [Stereo]) {
    for (i, frame) in pcm.chunks_exact(channels).enumerate() {
        let Ok(index) = usize::try_from(at + i as i64 - from) else {
            continue;
        };
        let Some(slot) = out.get_mut(index) else {
            break;
        };
        let left = f32::from(frame[0]) / 32768.;
        let right = frame.get(1).map_or(left, |v| f32::from(*v) / 32768.);
        *slot = [left, right];
    }
}

fn aac_decoder(rate: u32, channels: u16, config: [u8; 2]) -> Result<IMFTransform> {
    unsafe {
        let transform: IMFTransform = CoCreateInstance(&CMSAACDecMFT, None, CLSCTX_INPROC_SERVER)?;
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(channels))?;
        input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        // HEAACWAVEINFO without its WAVEFORMATEX, then the AudioSpecificConfig.
        let mut data = [0u8; 14];
        data[2] = 0x29;
        data[12..].copy_from_slice(&config);
        input.SetBlob(&MF_MT_USER_DATA, &data)?;
        transform.SetInputType(0, &input, 0)?;
        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        output.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        output.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(channels))?;
        output.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        output.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, u32::from(channels) * 2)?;
        output.SetUINT32(
            &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            u32::from(channels) * 2 * rate,
        )?;
        transform.SetOutputType(0, &output, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        Ok(transform)
    }
}

fn decode(transform: &IMFTransform, packet: &[u8], time: f64) -> Result<Vec<i16>> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(packet.len() as u32)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(packet.as_ptr(), data, packet.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(packet.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime((time * 1e7) as i64)?;
        transform.ProcessInput(0, &sample, 0)?;
        let info = transform.GetOutputStreamInfo(0)?;
        let mut pcm = Vec::new();
        loop {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(8192))?)?;
            let mut output = MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(Some(sample)),
                ..Default::default()
            };
            let result = transform.ProcessOutput(0, std::slice::from_mut(&mut output), &mut 0);
            let sample = ManuallyDrop::take(&mut output.pSample);
            ManuallyDrop::drop(&mut output.pEvents);
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        pcm.extend(samples_of(&sample)?);
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(pcm),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn samples_of(sample: &IMFSample) -> Result<Vec<i16>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let pcm = std::slice::from_raw_parts(data, length as usize)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        buffer.Unlock()?;
        Ok(pcm)
    }
}

fn open_stream(path: &Path, stream: u32) -> Result<(IMFSourceReader, u32, usize, bool)> {
    unsafe {
        let reader = clip::open_reader(path, None)?;
        reader.SetStreamSelection(clip::ALL, false)?;
        reader.SetStreamSelection(stream, true)?;
        let native = reader.GetNativeMediaType(stream, 0)?;
        let mp3 = native.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_MP3;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(stream, None, &wanted)?;
        let actual = reader.GetCurrentMediaType(stream)?;
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
        if rate == 0 || channels == 0 {
            return Err(tr!(
                "Esta pista de audio no se puede leer.",
                "This audio track can't be read."
            )
            .into());
        }
        Ok((reader, rate, channels, mp3))
    }
}

/// Separación entre los trozos de sonido con que se estira un tramo.
const HOP: f64 = 0.02;
/// Cuánto se puede mover un trozo para que su onda encaje con la anterior.
const SEEK: f64 = 0.01;
/// Muestras por segundo al comparar ondas: alcanza para las voces.
const COMPARE: f64 = 6000.;

/// Cambia la velocidad sin cambiar el tono: superpone trozos cortos del original,
/// cada uno colocado donde su onda continúa la del anterior (WSOLA).
#[derive(Clone, Copy)]
struct Stretch {
    seg: Seg,
    k: i64,
    /// Punto del clip en el centro de los trozos `k` y `k + 1`.
    current: f64,
    next: f64,
}

impl Stretch {
    fn nominal(seg: &Seg, k: i64) -> f64 {
        seg.start + k as f64 * HOP * seg.speed
    }

    /// Dónde poner el trozo `k`, que sigue al que está en `previous`.
    fn align(
        seg: &Seg,
        k: i64,
        previous: f64,
        get: &mut impl FnMut(f64) -> Result<Stereo>,
    ) -> Result<f64> {
        let nominal = Self::nominal(seg, k);
        let length = (HOP * COMPARE) as usize;
        let shifts = (2. * SEEK * COMPARE) as usize;
        let mut read = |from: f64, n: usize| -> Result<Vec<f32>> {
            (0..n)
                .map(|i| get(from + i as f64 / COMPARE).map(|s| s[0] + s[1]))
                .collect()
        };
        // Los trozos se cruzan en la mitad anterior a su centro.
        let target = read(previous, length)?;
        let near = read(nominal - HOP - SEEK, length + shifts)?;
        let score = |shift: usize| {
            let part = &near[shift..shift + length];
            let dot: f32 = part.iter().zip(&target).map(|(a, b)| a * b).sum();
            let energy: f32 = part.iter().map(|a| a * a).sum();
            dot / (energy + 1e-6).sqrt()
        };
        let middle = shifts / 2;
        let mut best = (middle, score(middle));
        for shift in 0..=shifts {
            let value = score(shift);
            if value > best.1 + 1e-6 {
                best = (shift, value);
            }
        }
        Ok(nominal + (best.0 as f64 - middle as f64) / COMPARE)
    }

    fn sample(
        slot: &mut Option<Self>,
        seg: &Seg,
        now: f64,
        get: &mut impl FnMut(f64) -> Result<Stereo>,
    ) -> Result<Stereo> {
        let at = now - seg.at;
        let k = (at / HOP + 1e-9).floor() as i64;
        let grain = match slot.filter(|grain| grain.seg == *seg) {
            Some(grain) if grain.k == k => grain,
            known => {
                let current = match known {
                    Some(grain) if grain.k + 1 == k => grain.next,
                    _ => Self::nominal(seg, k),
                };
                Self {
                    seg: *seg,
                    k,
                    current,
                    next: Self::align(seg, k + 1, current, get)?,
                }
            }
        };
        *slot = Some(grain);
        let into = at - k as f64 * HOP;
        let fade = (0.5 - 0.5 * (std::f64::consts::PI * into / HOP).cos()) as f32;
        let a = get(grain.current + into)?;
        let b = get(grain.next + into - HOP)?;
        Ok([a[0] + (b[0] - a[0]) * fade, a[1] + (b[1] - a[1]) * fade])
    }
}

/// Every track of a clip, ready to be mixed. A track that can't be decoded is silent.
pub struct Bank {
    lanes: Vec<Option<Lane>>,
    stretch: Vec<Option<Stretch>>,
}

impl Bank {
    pub fn open(clip: &Clip, sources: &[Arc<Clip>], edit: &Edit) -> Self {
        Self {
            lanes: edit
                .tracks
                .iter()
                .enumerate()
                .map(|(i, track)| {
                    let (clip, track) = clip::audio_source(clip, sources, i, track)?;
                    Lane::open(&clip.path, track).ok()
                })
                .collect(),
            stretch: vec![None; edit.tracks.len()],
        }
    }

    pub fn for_export(clip: &Clip, sources: &[Arc<Clip>], edit: &Edit) -> Result<Self> {
        let lanes = edit
            .tracks
            .iter()
            .enumerate()
            .map(|(i, track)| {
                if !track.on || track.segs.is_empty() {
                    return Ok(None);
                }
                let (clip, source) = clip::audio_source(clip, sources, i, track).ok_or(tr!(
                    "Falta un archivo de audio importado.",
                    "An imported audio file is missing."
                ))?;
                Lane::open(&clip.path, source).map(Some).map_err(|error| {
                    trf!(
                        "No se pudo leer la pista «{}»: {error}",
                        "Couldn't read the track “{}”: {error}",
                        source.name
                    )
                    .into()
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            stretch: vec![None; lanes.len()],
            lanes,
        })
    }

    /// Add one track of the edit to `out`, which begins at timeline time `t` and advances
    /// `step` seconds per sample.
    pub fn add(
        &mut self,
        edit: &Edit,
        track: usize,
        t: f64,
        step: f64,
        out: &mut [Stereo],
    ) -> Result<()> {
        let (Some(Some(lane)), Some(edited)) = (self.lanes.get_mut(track), edit.tracks.get(track))
        else {
            return Ok(());
        };
        if self.stretch.len() <= track {
            self.stretch.resize(track + 1, None);
        }
        let stretch = &mut self.stretch[track];
        let end = t + step * out.len() as f64;
        let mut memo = None;
        for seg in &edited.segs {
            if seg.until() <= t || seg.at >= end {
                continue;
            }
            let first = (((seg.at - t) / step) - 1e-6).ceil().max(0.) as usize;
            for (i, slot) in out.iter_mut().enumerate().skip(first) {
                let now = t + step * i as f64;
                if now >= seg.until() - 1e-9 {
                    break;
                }
                let gain = edited.gain(seg, now) as f32;
                if gain <= 0. {
                    continue;
                }
                let mut get = |time| lane.at(time, &mut memo);
                let value = if edit.pitch && seg.speed != 1. {
                    Stretch::sample(stretch, seg, now, &mut get)?
                } else {
                    get(seg.source(now))?
                };
                slot[0] += value[0] * gain;
                slot[1] += value[1] * gain;
            }
        }
        Ok(())
    }

    /// What the preview plays: the included tracks, or only one when it is soloed.
    pub fn mix(
        &mut self,
        edit: &Edit,
        solo: Option<usize>,
        t: f64,
        step: f64,
        out: &mut [Stereo],
    ) -> Result<()> {
        out.fill([0.; 2]);
        for track in 0..edit.tracks.len() {
            let heard = solo.map_or(edit.tracks[track].on, |only| only == track);
            if heard {
                self.add(edit, track, t, step, out)?;
            }
        }
        Ok(())
    }
}

/// Loudest sample of each 1/50 s, for the waveforms.
pub const PEAKS_PER_SECOND: usize = 50;

pub fn peaks(
    path: &Path,
    track: &AudioTrack,
    dur: f64,
    mut ready: impl FnMut(Vec<f32>) -> bool,
) -> Result<()> {
    let mut lane = Lane::open(path, track)?;
    let per_peak = (lane.rate() as usize / PEAKS_PER_SECOND).max(1);
    for second in 0..dur.ceil() as i64 {
        let chunk = lane.chunk(second)?;
        let found = chunk
            .chunks(per_peak)
            .take(PEAKS_PER_SECOND)
            .map(|block| {
                block
                    .iter()
                    .fold(0f32, |peak, s| peak.max(s[0].abs()).max(s[1].abs()))
            })
            .collect();
        if !ready(found) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Estira un tono de 440 Hz y devuelve su frecuencia y su volumen más bajo.
    fn stretched(speed: f64) -> (f64, f32) {
        let seg = Seg {
            speed,
            ..Seg::whole(10.)
        };
        let mut slot = None;
        let mut get = |t: f64| -> Result<Stereo> {
            let v = (std::f64::consts::TAU * 440. * t).sin() as f32;
            Ok([v, v])
        };
        let out: Vec<f32> = (0..RATE as usize)
            .map(|i| {
                let now = 1. + i as f64 / f64::from(RATE);
                Stretch::sample(&mut slot, &seg, now, &mut get).unwrap()[0]
            })
            .collect();
        let crossings = out.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        let quiet = out
            .chunks(960)
            .map(|c| c.iter().fold(0f32, |peak, v| peak.max(v.abs())))
            .fold(f32::MAX, f32::min);
        (crossings as f64, quiet)
    }

    #[test]
    fn al_cambiar_la_velocidad_el_tono_se_mantiene_sin_baches() {
        for speed in [0.25, 0.5, 1.5, 2.] {
            let (hertz, quiet) = stretched(speed);
            assert!((hertz - 440.).abs() < 9., "{speed}×: {hertz} Hz");
            assert!(quiet > 0.85, "{speed}×: volumen mínimo {quiet}");
        }
    }

    #[test]
    fn coloca_cada_muestra_en_su_sitio_aunque_empiece_antes_o_termine_despues() {
        let mut out = [[0f32; 2]; 4];
        put(&[1, 2, 3, 4, 5, 6], 1, 8, 10, &mut out);
        let left = |v: &[Stereo]| v.iter().map(|s| (s[0] * 32768.) as i32).collect::<Vec<_>>();
        assert_eq!(left(&out), [3, 4, 5, 6]);
        let mut out = [[0f32; 2]; 3];
        put(&[10, -10, 20, -20], 2, 12, 10, &mut out);
        assert_eq!(left(&out), [0, 0, 10]);
        assert_eq!(out[2][1], -10. / 32768.);
    }

    /// Escribe un tono con el codificador de MP3 de Windows.
    fn tone(path: &Path, seconds: usize) -> Result<()> {
        const RATE: u32 = 44_100;
        clip::start()?;
        unsafe {
            let kind = |subtype: &GUID, bytes: u32| -> Result<IMFMediaType> {
                let kind = MFCreateMediaType()?;
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(kind)
            };
            let writer = MFCreateSinkWriterFromURL(
                &windows::core::HSTRING::from(path.as_os_str()),
                None,
                None,
            )?;
            let stream = writer.AddStream(&kind(&MFAudioFormat_MP3, 24_000)?)?;
            let input = kind(&MFAudioFormat_PCM, RATE * 4)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            writer.BeginWriting()?;
            for second in 0..seconds {
                let pcm: Vec<u8> = (0..RATE as usize)
                    .flat_map(|i| {
                        let t = (second * RATE as usize + i) as f64 / f64::from(RATE);
                        let v = ((std::f64::consts::TAU * 440. * t).sin() * 16_000.) as i16;
                        let [a, b] = v.to_le_bytes();
                        [a, b, a, b]
                    })
                    .collect();
                let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None)?;
                std::ptr::copy_nonoverlapping(pcm.as_ptr(), data, pcm.len());
                buffer.Unlock()?;
                buffer.SetCurrentLength(pcm.len() as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(second as i64 * 10_000_000)?;
                sample.SetSampleDuration(10_000_000)?;
                writer.WriteSample(stream, &sample)?;
            }
            writer.Finalize()?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requiere el codificador de MP3 de Windows"]
    fn un_mp3_suena_seguido_y_se_repite_igual_al_volver() -> Result<()> {
        let _com = crate::com::Mta::enter()?;
        let path = std::env::temp_dir().join(format!("cut-tono-{}.mp3", std::process::id()));
        tone(&path, 8)?;
        let track = AudioTrack {
            name: String::new(),
            source: Source::Stream(0),
            channels: 2,
            kind: clip::Kind::Game,
            is_mix: true,
        };
        let mut lane = Lane::open(&path, &track)?;
        let seconds = (0..7).map(|n| lane.chunk(n)).collect::<Result<Vec<_>>>()?;
        let all: Vec<f32> = seconds
            .iter()
            .flat_map(|c| c.iter().map(|s| s[0]))
            .collect();
        // Un corte o un salto rompe la onda: el tono nunca cambia más de 0,04 por muestra.
        let jump = all[22_050..]
            .windows(2)
            .fold(0f32, |most, w| most.max((w[1] - w[0]).abs()));
        assert!(jump < 0.04, "salto de {jump}");
        // Al volver atrás o empezar por la mitad se oye lo mismo.
        lane.chunks.clear();
        assert!(lane.chunk(2)? == seconds[2]);
        assert!(Lane::open(&path, &track)?.chunk(5)? == seconds[5]);
        drop(lane);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
