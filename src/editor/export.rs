use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use win_native_media::{VideoConfig, encoder::EncodedSample};
use windows::Win32::Graphics::{
    Direct3D11::{ID3D11Device, ID3D11Texture2D},
    Dxgi::Common::DXGI_FORMAT_NV12,
};

use super::{
    audio::{self, Bank},
    clip::{Clip, Index, Sample},
    compose::{Compositor, View, WHOLE},
    model::{AudioOut, Edit, Framing, Preset, Seg, Settings},
    overlay::{self, Show},
    video::{self, Picture, Reader},
};
use crate::lang::{Label, text};
use crate::{
    audio::History,
    clip_name,
    codec::Parameters,
    gpu::Encoder,
    mix::Mix,
    mp4,
    nvenc::{self, Packet},
    replay::Result,
    scale::Scaler,
};

const TOO_BIG: Label = text(
    "El archivo supera el tamaño elegido. Acorta el recorte o elige un límite mayor.",
    "The file is over the size you chose. Shorten the clip or choose a higher limit.",
);

type Progress<'a> = &'a mut dyn FnMut(f64) -> bool;

fn active(progress: Progress<'_>, fraction: f64) -> Result<()> {
    if progress(fraction) {
        Ok(())
    } else {
        Err(tr!("Exportación cancelada.", "Export canceled.").into())
    }
}

struct Part<'a> {
    segment: Seg,
    samples: &'a [Sample],
    encode: usize,
}

fn copy_plan<'a>(clip: &Clip, edit: &Edit, index: &'a Index) -> Option<Vec<Part<'a>>> {
    if !edit.texts.is_empty()
        || !edit.zooms.is_empty()
        || !edit.tone.neutral()
        || edit.keys.at(clip, 0.).is_some()
        || edit.fade_in != 0.
        || edit.fade_out != 0.
        || edit.video.first()?.at > 0.00001
        || edit
            .video
            .iter()
            .any(|segment| segment.media.is_some() || segment.speed != 1. || segment.hold.is_some())
    {
        return None;
    }
    let nearby = |a: f64, b: f64| (a - b).abs() < 0.00001;
    let mut segments: Vec<Seg> = Vec::new();
    for segment in &edit.video {
        if let Some(previous) = segments.last_mut() {
            if !nearby(previous.until(), segment.at) {
                return None;
            }
            if nearby(previous.end, segment.start) {
                previous.end = segment.end;
                continue;
            }
        }
        segments.push(*segment);
    }
    let mut plan = Vec::new();
    for segment in segments {
        let samples = &index.samples;
        let start = samples
            .partition_point(|s| s.time <= segment.start + 0.00001)
            .checked_sub(1)?;
        let end = samples.partition_point(|s| s.time < segment.end - 0.00001);
        let range = samples.get(start..end)?;
        let last = range.last()?;
        if last.time + last.dur < segment.end - 0.00001 {
            return None;
        }
        let encode = range
            .iter()
            .position(|sample| sample.key)
            .unwrap_or(range.len());
        plan.push(Part {
            segment,
            samples: range,
            encode,
        });
    }
    plan.iter()
        .any(|part| part.encode < part.samples.len())
        .then_some(plan)
}

pub fn copies(clip: &Clip, edit: &Edit, framing: &Framing, settings: &Settings) -> bool {
    !settings.reencode(framing)
        && clip
            .index
            .as_ref()
            .and_then(|index| copy_plan(clip, edit, index))
            .is_some_and(|plan| plan.iter().all(|part| part.encode == 0))
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct Request {
    pub edit: Edit,
    pub framing: Framing,
    pub settings: Settings,
    pub name: String,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct Exported {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

pub fn render(
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    directory: &Path,
    progress: Progress<'_>,
) -> Result<Exported> {
    let _com = crate::com::Mta::enter()?;
    let edit = &request.edit;
    if edit.video.is_empty() || edit.total() <= 0. || !edit.total().is_finite() {
        return Err(tr!(
            "El recorte no contiene video.",
            "The clip contains no video."
        )
        .into());
    }
    active(progress, 0.)?;
    std::fs::create_dir_all(directory)?;
    let raw_name = request.name.trim();
    let raw_name = if raw_name.is_empty() {
        clip.stem()
    } else {
        raw_name.strip_suffix(".mp4").unwrap_or(raw_name).to_owned()
    };
    let name = clip_name::safe_game_name(&raw_name);
    let (temporary, file) = clip_name::create_temporary(directory, &name)?;
    let result = (|| {
        let mut audio = Audio::new(clip, sources, request)?;
        let copy = !request.settings.reencode(&request.framing);
        let plan = clip
            .index
            .as_ref()
            .filter(|_| copy)
            .and_then(|index| copy_plan(clip, edit, index).map(|plan| (index, plan)));
        let plan = plan.and_then(|(index, plan)| {
            encode_boundaries(clip, index, &plan, progress)
                .ok()
                .map(|boundaries| (index, plan, boundaries))
        });
        active(progress, 0.)?;
        let output = if request.settings.preset == Preset::Light {
            audio.encode(clip, sources, edit, &mut |value| progress(0.05 * value))?;
            let take = fit(clip, sources, request, &audio, progress)?;
            let ((width, height), fps) = (take.size, take.fps);
            let video = mp4::Video {
                width,
                height,
                fps,
                parameters: take.parameters,
            };
            let mut mux = mp4::Mux::create(&temporary, file, &video, audio.names())?;
            for (order, packet) in take.packets.into_iter().enumerate() {
                let (start, duration) = slot(order as u64, fps, edit.total());
                let (shown, _) = slot(packet.shown, fps, edit.total());
                let bytes = video.parameters.own_sample(packet.data)?;
                mux.reordered(start, shown, duration, packet.key, bytes)?;
            }
            (mux, (width, height, fps))
        } else if let Some((index, plan, boundaries)) = plan {
            let video = mp4::Video {
                width: clip.recorded.w,
                height: clip.recorded.h,
                fps: clip.recorded.fps,
                parameters: index.parameters.clone(),
            };
            let mut mux = mp4::Mux::create(&temporary, file, &video, audio.names())?;
            let mut source = File::open(&clip.path)?;
            let mut bytes = Vec::new();
            for (part, mut boundary) in plan
                .into_iter()
                .zip(boundaries.into_iter().map(Vec::into_iter))
            {
                let segment = part.segment;
                let offset = segment.at - edit.span().0;
                for (i, sample) in part.samples.iter().enumerate() {
                    let relative = offset + sample.time.max(segment.start) - segment.start;
                    let until =
                        offset + (sample.time + sample.dur).min(segment.end) - segment.start;
                    active(progress, 0.82 * relative / edit.total())?;
                    let (key, packet) = if i < part.encode {
                        let packet = boundary.next().ok_or(tr!(
                            "Falta un fotograma del corte.",
                            "A frame of the cut is missing."
                        ))?;
                        (
                            packet.is_keyframe,
                            video.parameters.own_sample(packet.data)?,
                        )
                    } else {
                        Clip::read(&mut source, sample, &mut bytes)?;
                        (sample.key, bytes.clone())
                    };
                    let start = ticks(relative);
                    mux.video(start, ticks(until).saturating_sub(start), key, packet)?;
                }
            }
            (mux, (video.width, video.height, video.fps))
        } else {
            encode(clip, sources, request, (&temporary, file), &audio, progress)?
        };
        let (mut mux, (width, height, fps)) = output;
        audio.encode(clip, sources, edit, &mut |value| {
            progress(0.82 + 0.16 * value)
        })?;
        audio.write(&mut mux, edit)?;
        if edit.keys.show == Show::Apart {
            mux.keys(overlay::retimed(edit, |id| {
                super::clip::media(clip, sources, id)
            }));
        }
        mux.finish()?;
        active(progress, 0.99)?;
        if request.settings.preset == Preset::Light
            && std::fs::metadata(&temporary)?.len() > u64::from(request.settings.max_mb) * 1_000_000
        {
            return Err(TOO_BIG.get().into());
        }
        let path = clip_name::publish(&temporary, directory, &name)?;
        Ok(Exported {
            path,
            width,
            height,
            fps,
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

fn ticks(seconds: f64) -> u64 {
    (seconds.max(0.) * f64::from(mp4::VIDEO_CLOCK)).round() as u64
}

pub fn frame(
    clip: &Clip,
    sources: &[Arc<Clip>],
    edit: &Edit,
    framing: &Framing,
    time: f64,
) -> Result<(u32, u32, Vec<u8>)> {
    let _com = crate::com::Mta::enter()?;
    let time = time.min(edit.span().1 - 0.000001);
    let part = edit.video_at(time).map(|i| edit.video[i]);
    let segment = part.unwrap_or(edit.video[0]);
    let source = part.map_or(segment.start, |segment| segment.shown(time));
    let input = super::clip::media(clip, sources, segment.media).ok_or(tr!(
        "Falta un video importado.",
        "An imported video is missing."
    ))?;
    let device = video::device()?;
    let mut reader = Reader::open(&input.path, &device)?;
    reader.seek(source)?;
    let mut picture = reader.read()?.ok_or(tr!(
        "No se pudo abrir el fotograma.",
        "Couldn't open the frame."
    ))?;
    while let Some(next) = reader.read()? {
        if next.time > source + 0.000001 {
            break;
        }
        picture = next;
    }
    let mut compositor = Compositor::new(&device)?;
    let size = framing.dims(clip.recorded.short(), (clip.recorded.w, clip.recorded.h));
    let mut view = View::on_canvas(framing, reader.size, size);
    view.black = if part.is_some() {
        edit.black_at(time)
    } else {
        1.
    };
    view.window = edit.window_at(time);
    view.tone = edit.tone;
    compositor.draw(
        reader.upload(&picture)?,
        reader.coded,
        reader.size,
        &view,
        size,
    )?;
    if let Some(keys) = part.and_then(|_| edit.keys.at(input, source)) {
        compositor.keys(keys, view.black)?;
    }
    compositor.write(&edit.texts_at(time), view.black)?;
    compositor.pixels()
}

/// Los tramos codificados y copiados comparten una sola descripción del video.
/// Si el codificador no coincide con el original, se codifica todo el recorte.
fn encode_boundaries(
    clip: &Clip,
    original: &Index,
    plan: &[Part<'_>],
    progress: Progress<'_>,
) -> Result<Vec<Vec<EncodedSample>>> {
    let frames = plan.iter().map(|part| part.encode).sum::<usize>();
    if frames == 0 {
        return Ok(vec![Vec::new(); plan.len()]);
    }
    let recorded = clip.recorded;
    if frames > recorded.fps as usize * 8 {
        return Err(tr!(
            "El recorte requiere demasiados tramos de enlace.",
            "The clip needs too many joining sections."
        )
        .into());
    }
    let device = video::device()?;
    let mut reader = Reader::open(&clip.path, &device)?;
    let config = VideoConfig {
        width: recorded.w,
        height: recorded.h,
        fps: recorded.fps,
        bitrate: (recorded.mbps * 1e6) as u32,
        keyframe_interval: recorded.fps,
    };
    let mut output = Vec::new();
    for part in plan {
        let mut packets = Vec::new();
        if part.encode != 0 {
            let prefix = &part.samples[..part.encode];
            let mut encoder = Encoder::new(&device, config, original.parameters.codec)?;
            reader.seek(prefix[0].time)?;
            for sample in prefix {
                let picture = loop {
                    let picture = reader.read()?.ok_or(tr!(
                        "Falta un fotograma del clip.",
                        "A frame of the clip is missing."
                    ))?;
                    if picture.time + 0.00001 >= sample.time {
                        break picture;
                    }
                    active(progress, 0.)?;
                };
                if (picture.time - sample.time).abs() > 0.00001 {
                    return Err(tr!(
                        "El fotograma no coincide con el índice del clip.",
                        "The frame doesn't match the clip's index."
                    )
                    .into());
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                let frame = loop {
                    active(progress, 0.)?;
                    encoder.poll(&mut packets)?;
                    if encoder.accepts_input()
                        && let Some(frame) = encoder.input_frame()?
                    {
                        break frame;
                    }
                    if Instant::now() >= deadline {
                        return Err(tr!(
                            "El codificador dejó de responder.",
                            "The encoder stopped responding."
                        )
                        .into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                };
                reader.copy_to(
                    &picture,
                    &frame.texture,
                    frame.index,
                    (recorded.w, recorded.h),
                )?;
                encoder.submit(
                    &frame,
                    Duration::from_secs_f64(sample.time - prefix[0].time),
                )?;
            }
            encoder.drain(&mut packets)?;
            if packets.len() != prefix.len()
                || !packets.first().is_some_and(|packet| packet.is_keyframe)
                || encoder.parameters != original.parameters
            {
                return Err(tr!(
                    "El codificador usa parámetros diferentes a los del clip.",
                    "The encoder uses different parameters from the clip."
                )
                .into());
            }
        }
        output.push(packets);
    }
    Ok(output)
}

/// Audio tracks of the file: each with the track of the edit it comes from, or `None`
/// for the mix. The mix goes first because players only play one track.
fn lanes(
    mut included: Vec<(String, Option<usize>)>,
    audio: AudioOut,
) -> Vec<(String, Option<usize>)> {
    if included.is_empty() {
        return included;
    }
    let mix = (super::clip::MIX.get().to_owned(), None);
    if audio == AudioOut::Mix {
        return vec![mix];
    }
    if included.len() > 1 {
        included.insert(0, mix);
    }
    included
}

struct Track {
    name: String,
    /// La pista del montaje de la que sale, o la mezcla.
    lane: Option<usize>,
    /// Se suelta al terminar de codificarla.
    mix: Option<Mix>,
    history: History,
}

struct Audio {
    tracks: Vec<Track>,
}

impl Audio {
    fn new(clip: &Clip, sources: &[Arc<Clip>], request: &Request) -> Result<Self> {
        let included: Vec<_> = request
            .edit
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.on && !t.segs.is_empty())
            .filter_map(|(i, track)| {
                let (_, source) = super::clip::audio_source(clip, sources, i, track)?;
                let name = track
                    .origin
                    .as_ref()
                    .map_or(&source.name, |origin| &origin.name);
                Some((name.clone(), Some(i)))
            })
            .collect();
        let lanes = lanes(included, request.settings.audio);
        let mut tracks = Vec::new();
        for (name, lane) in lanes {
            let mix = Mix::combined()?;
            tracks.push(Track {
                history: mix.new_history(&name),
                name,
                lane,
                mix: Some(mix),
            });
        }
        Ok(Self { tracks })
    }

    fn names(&self) -> impl Iterator<Item = (String, u16)> + '_ {
        self.tracks.iter().map(|track| (track.name.clone(), 2))
    }

    /// Lo que ocupará en el archivo, ya codificado.
    fn bytes(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|track| &track.history.packets)
            .map(|packet| packet.data.len() as u64 + AUDIO_ENTRY)
            .sum()
    }

    fn samples(edit: &Edit) -> u64 {
        (edit.total() * f64::from(audio::RATE)).ceil() as u64
    }

    /// Codifica las pistas que falten.
    fn encode(
        &mut self,
        clip: &Clip,
        sources: &[Arc<Clip>],
        edit: &Edit,
        progress: Progress<'_>,
    ) -> Result<()> {
        if self.tracks.iter().all(|track| track.mix.is_none()) {
            return Ok(());
        }
        let origin = edit.span().0;
        let mut bank = Bank::for_export(clip, sources, edit)?;
        let step = 1. / f64::from(audio::RATE);
        let samples = Self::samples(edit);
        let blocks = samples.div_ceil(u64::from(mp4::AAC_BLOCK));
        // Un segundo de audio (384 KB) va en el heap, no en la pila del hilo de exportación.
        let mut frames = vec![[0f32; 2]; audio::RATE as usize];
        let count = self.tracks.len() as f64;
        for (i, track) in self.tracks.iter_mut().enumerate() {
            let Some(mut mix) = track.mix.take() else {
                continue;
            };
            for start in (0..samples).step_by(frames.len()) {
                active(progress, (i as f64 + start as f64 / samples as f64) / count)?;
                let pcm = &mut frames[..(samples - start).min(u64::from(audio::RATE)) as usize];
                let time = origin + start as f64 * step;
                if let Some(lane) = track.lane {
                    pcm.fill([0.; 2]);
                    bank.add(edit, lane, time, step, pcm)?;
                } else {
                    bank.mix(edit, None, time, step, pcm)?;
                }
                mix.add_samples(start, pcm);
                mix.render(
                    Duration::from_secs_f64((start as usize + pcm.len()) as f64 * step),
                    &mut track.history,
                )?;
            }
            mix.finish(
                Duration::from_secs_f64(blocks as f64 * f64::from(mp4::AAC_BLOCK) * step),
                &mut track.history,
            )?;
        }
        Ok(())
    }

    fn write(self, mux: &mut mp4::Mux, edit: &Edit) -> Result<()> {
        let blocks = Self::samples(edit).div_ceil(u64::from(mp4::AAC_BLOCK));
        for (i, track) in self.tracks.into_iter().enumerate() {
            let mut audio = mp4::AudioSamples::new(&track.history, Duration::ZERO);
            for block in 0..blocks {
                mux.audio(i, block, 2, audio.sample(block))?;
            }
        }
        Ok(())
    }
}

/// Los fotogramas del montaje, uno tras otro.
struct Pictures<'a> {
    clip: &'a Clip,
    sources: &'a [Arc<Clip>],
    request: &'a Request,
    device: ID3D11Device,
    size: (u32, u32),
    fps: u32,
    medium: Option<usize>,
    reader: Reader,
    compositor: Compositor,
    scaler: Scaler,
    current: Option<Picture>,
    next: Option<Picture>,
    segment: Option<usize>,
}

impl<'a> Pictures<'a> {
    fn new(
        device: &ID3D11Device,
        clip: &'a Clip,
        sources: &'a [Arc<Clip>],
        request: &'a Request,
        size: (u32, u32),
        fps: u32,
    ) -> Result<Self> {
        let medium = request.edit.video[0].media;
        let first = super::clip::media(clip, sources, medium).ok_or(tr!(
            "Falta un video importado.",
            "An imported video is missing."
        ))?;
        let mut reader = Reader::open(&first.path, device)?;
        let current = reader.read()?;
        Ok(Self {
            clip,
            sources,
            request,
            device: device.clone(),
            size,
            fps,
            medium,
            reader,
            compositor: Compositor::new(device)?,
            scaler: Scaler::new(device, size, size.0, size.1, fps, DXGI_FORMAT_NV12)?,
            current,
            next: None,
            segment: None,
        })
    }

    fn count(&self) -> u64 {
        (self.request.edit.total() * f64::from(self.fps))
            .ceil()
            .max(1.) as u64
    }

    fn draw(&mut self, number: u64, target: &ID3D11Texture2D, index: u32) -> Result<()> {
        let edit = &self.request.edit;
        let time = edit.span().0 + number as f64 / f64::from(self.fps);
        let segment = edit.video_at(time);
        if let Some(i) = segment {
            let piece = edit.video[i];
            let source = piece.shown(time);
            if self.segment != segment {
                if self.medium != piece.media {
                    self.medium = piece.media;
                    let input = super::clip::media(self.clip, self.sources, piece.media).ok_or(
                        tr!("Falta un video importado.", "An imported video is missing."),
                    )?;
                    self.reader = Reader::open(&input.path, &self.device)?;
                }
                self.reader.seek(source)?;
                self.current = self.reader.read()?;
                self.next = self.reader.read()?;
                self.segment = segment;
            }
            while self
                .next
                .as_ref()
                .is_some_and(|picture| picture.time <= source + 0.00001)
            {
                self.current = self.next.take();
                self.next = self.reader.read()?;
            }
        }
        let framing = &self.request.framing;
        let mut view = View::on_canvas(framing, self.reader.size, self.size);
        view.black = if segment.is_some() {
            edit.black_at(time)
        } else {
            1.
        };
        view.window = edit.window_at(time);
        view.tone = edit.tone;
        let texts = edit.texts_at(time);
        let keys = segment.and_then(|i| {
            let piece = edit.video[i];
            let input = super::clip::media(self.clip, self.sources, piece.media)?;
            edit.keys.at(input, piece.shown(time))
        });
        let picture = self.current.as_ref().ok_or(tr!(
            "No se pudo leer un fotograma del recorte.",
            "Couldn't read a frame of the clip."
        ))?;
        // Sin nada que dibujar encima, pasar por RGB solo perdería color.
        if !framing.changed()
            && self.reader.size == self.size
            && view.black == 0.
            && view.window == WHOLE
            && view.tone.neutral()
            && texts.is_empty()
            && keys.is_none()
        {
            return self.reader.copy_to(picture, target, index, self.size);
        }
        let (w, h) = self.size;
        let rgb = self.compositor.draw(
            self.reader.upload(picture)?,
            self.reader.coded,
            self.reader.size,
            &view,
            self.size,
        )?;
        if let Some(keys) = keys {
            self.compositor.keys(keys, view.black)?;
        }
        self.compositor.write(&texts, view.black)?;
        self.scaler.stretch_texture(&rgb, w, h, target, index)?;
        Ok(())
    }
}

/// Entrega todos los fotogramas a un codificador de Windows; `flush` recibe los paquetes a
/// medida que salen.
fn feed(
    encoder: &mut Encoder,
    pictures: &mut Pictures<'_>,
    progress: Progress<'_>,
    mut flush: impl FnMut(&mut Vec<EncodedSample>, &Parameters) -> Result<()>,
) -> Result<()> {
    let count = pictures.count();
    let mut packets = Vec::new();
    for number in 0..count {
        let deadline = Instant::now() + Duration::from_secs(5);
        let frame = loop {
            active(progress, number as f64 / count as f64)?;
            encoder.poll(&mut packets)?;
            flush(&mut packets, &encoder.parameters)?;
            if encoder.accepts_input()
                && let Some(frame) = encoder.input_frame()?
            {
                break frame;
            }
            if Instant::now() >= deadline {
                return Err(tr!(
                    "El codificador dejó de responder.",
                    "The encoder stopped responding."
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        pictures.draw(number, &frame.texture, frame.index)?;
        encoder.submit(
            &frame,
            Duration::from_secs_f64(number as f64 / f64::from(pictures.fps)),
        )?;
    }
    encoder.drain(&mut packets)?;
    flush(&mut packets, &encoder.parameters)
}

fn all(processed: u64, count: u64) -> Result<()> {
    if processed == count {
        Ok(())
    } else {
        Err(trf!(
            "El codificador entregó {processed} de {count} fotogramas.",
            "The encoder delivered {processed} of {count} frames."
        )
        .into())
    }
}

/// Cuándo se ve un fotograma y cuánto dura, en marcas del archivo.
fn slot(number: u64, fps: u32, total: f64) -> (u64, u64) {
    let start = ticks(number as f64 / f64::from(fps));
    let end = ticks(((number + 1) as f64 / f64::from(fps)).min(total));
    (start, end.saturating_sub(start))
}

fn encode(
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    target: (&Path, File),
    audio: &Audio,
    progress: Progress<'_>,
) -> Result<(mp4::Mux, (u32, u32, u32))> {
    let total = request.edit.total();
    let (path, file) = target;
    let effective = request.settings.effective(clip.recorded.as_h264(), total);
    let (w, h) = request
        .framing
        .dims(effective.h, (clip.recorded.w, clip.recorded.h));
    let device = video::device()?;
    let config = VideoConfig {
        width: w,
        height: h,
        fps: effective.fps,
        bitrate: (effective.br * 1e6) as u32,
        keyframe_interval: effective.fps,
    };
    let (mut encoder, configured) = Encoder::open_any(&device, config)?;
    let fps = configured.fps;
    let mut pictures = Pictures::new(&device, clip, sources, request, (w, h), fps)?;
    let mut output = None;
    let mut file = Some(file);
    let mut processed = 0;
    feed(
        &mut encoder,
        &mut pictures,
        &mut |value| progress(0.82 * value),
        |packets, parameters| {
            if packets.is_empty() {
                return Ok(());
            }
            if let Some(file) = file.take() {
                let video = mp4::Video {
                    width: w,
                    height: h,
                    fps,
                    parameters: parameters.clone(),
                };
                output = Some(mp4::Mux::create(path, file, &video, audio.names())?);
            }
            let mux = output.as_mut().ok_or(tr!(
                "No se pudo abrir el archivo exportado.",
                "Couldn't open the exported file."
            ))?;
            for packet in packets.drain(..) {
                let (start, duration) = slot(processed, fps, total);
                let bytes = parameters.own_sample(packet.data)?;
                mux.video(start, duration, packet.is_keyframe, bytes)?;
                processed += 1;
            }
            Ok(())
        },
    )?;
    all(processed, pictures.count())?;
    Ok((
        output.ok_or(tr!(
            "El codificador no produjo video.",
            "The encoder produced no video."
        ))?,
        (w, h, fps),
    ))
}

/// El video entero codificado una vez.
struct Take {
    parameters: Parameters,
    packets: Vec<Packet>,
    size: (u32, u32),
    fps: u32,
}

impl Take {
    fn bytes(&self) -> u64 {
        self.packets.iter().map(|p| p.data.len() as u64).sum()
    }
}

/// Cuántas veces se codifica, como mucho, para acertar el tamaño.
const TAKES: u32 = 4;
/// Desde aquí no compensa repetir: la diferencia no se nota.
const FULL: f64 = 0.9;
/// A lo que se apunta: con margen para no pasarse y tener que repetir.
const AIM: f64 = 0.965;
/// Bytes que ocupa cada fotograma y cada bloque de audio en el índice del archivo.
const VIDEO_ENTRY: u64 = 28;
const AUDIO_ENTRY: u64 = 12;

/// Lo que puede ocupar el video de "Liviano", en bytes.
struct Room {
    limit: f64,
    /// Un tramo corto no necesita llenarlo: con el bitrate del original ya basta.
    goal: f64,
}

impl Room {
    fn accepts(&self, bytes: f64) -> bool {
        bytes <= self.limit && bytes >= self.goal * FULL
    }
}

/// "Liviano": la mejor imagen que entra en el tamaño elegido. El codificador reparte los bits
/// según lo que pide cada escena, y por eso el tamaño solo se sabe al terminar: si se pasa o
/// sobra bastante, se corrige y se repite.
fn fit(
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    audio: &Audio,
    progress: Progress<'_>,
) -> Result<Take> {
    let total = request.edit.total();
    let effective = request.settings.effective(clip.recorded.as_h264(), total);
    let frames = (total * f64::from(effective.fps)).ceil() as u64;
    let limit = (u64::from(request.settings.max_mb) * 1_000_000)
        .saturating_sub(audio.bytes() + frames * VIDEO_ENTRY + 8_192) as f64;
    let room = Room {
        limit,
        goal: limit.min(clip.recorded.as_h264().mbps * 1e6 / 8. * total),
    };
    let device = video::device()?;
    let pictures = |(h, fps): Rung| {
        let size = request.framing.dims(h, (clip.recorded.w, clip.recorded.h));
        Pictures::new(&device, clip, sources, request, size, fps)
    };
    let rungs = ladder((effective.h, effective.fps));
    let take = match fit_direct(&device, &room, &rungs, &pictures, progress) {
        Ok(take) => take,
        Err(error) => {
            // Un cancelado también llega aquí: lo distingue la siguiente consulta.
            active(progress, 0.)?;
            crate::log_warn!("Se exporta con el codificador de Windows: {error}");
            let rate = room.goal * 8. / 1e6 / total;
            let skip = [2.5, 1.2, 0.8]
                .iter()
                .filter(|least| rate < **least)
                .count();
            let lowest = *rungs.last().ok_or(TOO_BIG.get())?;
            let wanted = [(1080, 60), (720, 60), (720, 30), (480, 30)][skip];
            let rung = *rungs
                .iter()
                .find(|rung| **rung <= wanted)
                .unwrap_or(&lowest);
            fit_windows(&device, &room, &|| pictures(rung), progress)?
        }
    };
    take.ok_or_else(|| TOO_BIG.get().into())
}

/// Lado corto de la imagen y fotogramas por segundo.
type Rung = (u32, u32);

/// La resolución elegida y las que se prueban si no alcanza, de mayor a menor.
fn ladder(start: Rung) -> Vec<Rung> {
    let mut rungs = vec![start];
    for (h, fps) in [(1080, 60), (720, 60), (720, 30), (480, 30)] {
        let rung = (h.min(start.0), fps.min(start.1));
        if rungs.last().is_none_or(|last| rung < *last) {
            rungs.push(rung);
        }
    }
    rungs
}

/// Dónde va la barra al empezar cada intento; casi siempre basta con uno o dos.
const STAGES: [f64; TAKES as usize + 1] = [0.2, 0.7, 0.9, 0.95, 0.97];

fn staged(number: u32, value: f64) -> f64 {
    let (from, to) = (STAGES[number as usize], STAGES[number as usize + 1]);
    from + (to - from) * value
}

/// La mayor y la menor compresión que se prueban. Por debajo de la menor ya no se distingue
/// del original.
const QUALITIES: (f64, f64) = (18., 51.);
const FIRST_QUALITY: f64 = 33.;
/// Cuánto hay que subir la compresión para que el archivo ocupe la mitad.
const HALVING: f64 = 5.6;

/// La compresión con la que el video ocuparía `target`, según las ya probadas.
fn next_quality(tried: &[(f64, f64)], target: f64) -> f64 {
    let distance = |try_: &(f64, f64)| (try_.1.max(1.) / target).log2();
    let mut near: Vec<_> = tried.iter().collect();
    near.sort_by(|a, b| distance(a).abs().total_cmp(&distance(b).abs()));
    let quality = match near[..] {
        [] => FIRST_QUALITY,
        [one] => one.0 + distance(one) * HALVING,
        [one, two, ..] => {
            // La pendiente de este clip; con dos pruebas casi iguales no diría nada.
            let change = distance(one) - distance(two);
            let slope = if change.abs() > 0.02 {
                ((two.0 - one.0) / change).clamp(HALVING * 0.6, HALVING * 1.6)
            } else {
                HALVING
            };
            one.0 + distance(one) * slope
        }
    };
    quality.clamp(QUALITIES.0, QUALITIES.1)
}

/// Bloques de fotogramas repartidos por todo el video, para calcular su tamaño sin
/// codificarlo entero. `None` si es corto y no se ahorra nada.
fn sampled(count: u64, fps: u32) -> Option<Vec<u64>> {
    let (block, every) = (u64::from(fps) * 3 / 2, u64::from(fps) * 6);
    (count > every * 2).then(|| {
        (0..count)
            .filter(|number| {
                // Desde la mitad de cada tramo: el principio suele ser una transición.
                let at = number % every;
                (every / 2..every / 2 + block).contains(&at)
            })
            .collect()
    })
}

/// Lo que ocuparía el video entero según una muestra.
fn projected(take: &Take, count: u64) -> f64 {
    // Cada bloque empieza con un fotograma clave y el video entero lleva uno cada 5 s.
    let mean = |key: bool| {
        let sizes = take.packets.iter().filter(|packet| packet.key == key);
        let (many, bytes) = sizes.fold((0, 0), |sum, p| (sum.0 + 1, sum.1 + p.data.len()));
        bytes as f64 / f64::from(many.max(1))
    };
    let keys = count.div_ceil(u64::from(take.fps) * nvenc::KEY_SECONDS) as f64;
    // En los clips medidos, la muestra se queda corta entre un 1 y un 8 %.
    1.05 * (mean(true) * keys + mean(false) * (count as f64 - keys))
}

/// Con más compresión que esta, una imagen más chica y limpia se ve mejor que una grande
/// llena de bloques. Medido contra clips reales entre 1 y 3 Mb/s.
const STRAINED: f64 = 43.;
/// Cuánta compresión ahorra, más o menos, bajar un escalón.
const RUNG_RELIEF: f64 = 5.;

/// Con NVENC: calidad constante, buscando la que llena el tamaño.
fn fit_direct<'a>(
    device: &ID3D11Device,
    room: &Room,
    rungs: &[Rung],
    pictures: &dyn Fn(Rung) -> Result<Pictures<'a>>,
    progress: Progress<'_>,
) -> Result<Option<Take>> {
    let mut guess = FIRST_QUALITY;
    let mut rung = rungs[0];
    for (order, candidate) in rungs.iter().enumerate() {
        rung = *candidate;
        let sample = pictures(rung)?;
        let Some(numbers) = sampled(sample.count(), sample.fps) else {
            break;
        };
        let count = sample.count();
        let part = |value: f64| (order as f64 + value) / rungs.len() as f64;
        let take = take_direct(device, sample, guess, &numbers, &mut |value| {
            progress(0.05 + 0.15 * part(value))
        })?;
        let bytes = projected(&take, count);
        guess = next_quality(&[(guess, bytes)], room.goal * AIM);
        if guess <= STRAINED {
            break;
        }
        if order + 1 < rungs.len() {
            guess -= RUNG_RELIEF;
        }
    }
    let all_numbers: Vec<_> = (0..pictures(rung)?.count()).collect();
    let mut tried = Vec::new();
    let mut best: Option<Take> = None;
    for number in 0..TAKES {
        let take = take_direct(device, pictures(rung)?, guess, &all_numbers, &mut |value| {
            progress(staged(number, value))
        })?;
        let bytes = take.bytes() as f64;
        tried.push((guess, bytes));
        let done = room.accepts(bytes) || (bytes <= room.limit && guess <= QUALITIES.0);
        if bytes <= room.limit && best.as_ref().is_none_or(|best| best.bytes() < take.bytes()) {
            best = Some(take);
        }
        let next = next_quality(&tried, room.goal * (AIM - 0.01 * f64::from(number)));
        if done || (next - guess).abs() < 0.05 {
            break;
        }
        guess = next;
    }
    Ok(best)
}

/// Con el codificador de Windows: se corrige el bitrate que se le pide.
fn fit_windows<'a>(
    device: &ID3D11Device,
    room: &Room,
    pictures: &dyn Fn() -> Result<Pictures<'a>>,
    progress: Progress<'_>,
) -> Result<Option<Take>> {
    let mut asked = room.goal * AIM;
    let mut best: Option<Take> = None;
    for number in 0..TAKES {
        let mut pictures = pictures()?;
        let seconds = pictures.request.edit.total();
        let config = VideoConfig {
            width: pictures.size.0,
            height: pictures.size.1,
            fps: pictures.fps,
            bitrate: (asked * 8. / seconds).clamp(100_000., 400_000_000.) as u32,
            keyframe_interval: pictures.fps * 5,
        };
        let take = take_windows(device, config, &mut pictures, &mut |value| {
            progress(staged(number, value))
        })?;
        let bytes = take.bytes() as f64;
        // Una imagen casi quieta no gasta más aunque se le ofrezca.
        let stuck = best
            .as_ref()
            .is_some_and(|best| bytes <= room.limit && bytes < best.bytes() as f64 * 1.02);
        if bytes <= room.limit && best.as_ref().is_none_or(|best| best.bytes() < take.bytes()) {
            best = Some(take);
        }
        if room.accepts(bytes) || stuck {
            break;
        }
        asked *= (room.goal * AIM / bytes.max(1.)).clamp(0.4, 1.8);
    }
    Ok(best)
}

fn take_direct(
    device: &ID3D11Device,
    mut pictures: Pictures<'_>,
    quality: f64,
    numbers: &[u64],
    progress: Progress<'_>,
) -> Result<Take> {
    let fps = pictures.fps;
    let mut encoder = nvenc::Encoder::open(
        device,
        nvenc::Config {
            width: pictures.size.0,
            height: pictures.size.1,
            fps,
            quality,
        },
    )?;
    let count = numbers.len();
    let mut packets = Vec::new();
    let mut expected = 0;
    for (order, &number) in numbers.iter().enumerate() {
        active(progress, order as f64 / count as f64)?;
        pictures.draw(number, encoder.target(), 0)?;
        // Tras un salto, lo anterior no sirve de referencia.
        encoder.submit(number != expected, &mut packets)?;
        expected = number + 1;
    }
    encoder.finish(&mut packets)?;
    all(packets.len() as u64, count as u64)?;
    Ok(Take {
        parameters: encoder.parameters.clone(),
        packets,
        size: pictures.size,
        fps,
    })
}

fn take_windows(
    device: &ID3D11Device,
    config: VideoConfig,
    pictures: &mut Pictures<'_>,
    progress: Progress<'_>,
) -> Result<Take> {
    let (mut encoder, fps) = match Encoder::careful(device, config) {
        Ok(encoder) => (encoder, config.fps),
        Err(_) => {
            let (encoder, configured) = Encoder::open_any(device, config)?;
            (encoder, configured.fps)
        }
    };
    pictures.fps = fps;
    let mut packets = Vec::new();
    feed(&mut encoder, pictures, progress, |samples, _| {
        packets.extend(samples.drain(..).map(|sample| Packet {
            data: sample.data,
            shown: (sample.timestamp.as_secs_f64() * f64::from(fps)).round() as u64,
            key: sample.is_keyframe,
        }));
        Ok(())
    })?;
    all(packets.len() as u64, pictures.count())?;
    Ok(Take {
        parameters: encoder.parameters.clone(),
        packets,
        size: pictures.size,
        fps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requiere GPU y un MP4 real de más de 12 s indicado en CUT_VERIFY_MP4"]
    fn exporta_un_tramo_en_camara_lenta() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("CUT_VERIFY_MP4").unwrap());
        let _com = crate::com::Mta::enter()?;
        let clip = Clip::open(&path)?;
        let names = clip.tracks.iter().map(|t| t.name.clone()).collect();
        let mut doc = super::super::model::Doc::new(clip.dur, f64::from(clip.recorded.fps), names);
        doc.split_all(4.);
        doc.split_all(8.);
        doc.set_speed(1, 0.5);
        let request = Request {
            edit: doc.edit,
            framing: Framing::default(),
            settings: Settings::default(),
            name: "camara_lenta".into(),
        };
        let folder = std::env::temp_dir().join("cut-camara-lenta");
        let done = render(&clip, &[], &request, &folder, &mut |_| true)?;
        let result = Clip::open(&done.path)?;
        assert!((result.dur - clip.dur - 4.).abs() < 0.1, "{}", result.dur);
        for track in &result.tracks {
            let super::super::clip::Source::Aac { samples, .. } = &track.source else {
                panic!("Falta el audio");
            };
            let last = samples.last().unwrap();
            assert!((last.time + last.dur - result.dur).abs() < 0.1);
        }
        // El segundo 8 del resultado muestra el segundo 6 del original.
        let fresh = Edit::fresh(result.dur, result.tracks.len());
        let (_, _, slow) = frame(&result, &[], &fresh, &Framing::default(), 8.)?;
        let fresh = Edit::fresh(clip.dur, clip.tracks.len());
        let (_, _, original) = frame(&clip, &[], &fresh, &Framing::default(), 6.)?;
        let difference: u64 = slow
            .iter()
            .zip(&original)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(difference / slow.len() as u64 <= 3, "{difference}");
        println!("{}", done.path.display());
        Ok(())
    }

    #[test]
    fn la_compresion_se_acerca_al_tamano() {
        assert_eq!(next_quality(&[], 1e6), FIRST_QUALITY);
        // Ocupó el doble: hay que comprimir más, y con la mitad, menos.
        assert_eq!(next_quality(&[(30., 2e6)], 1e6), 30. + HALVING);
        assert_eq!(next_quality(&[(30., 5e5)], 1e6), 30. - HALVING);
        // Un clip cuyo tamaño cae a la mitad cada 5 pasos.
        let size = |quality: f64| 1e6 * 2f64.powf((34. - quality) / 5.);
        let found = next_quality(&[(30., size(30.)), (36., size(36.))], 1e6);
        assert!((found - 34.).abs() < 0.001, "{found}");
        // Una imagen casi quieta no pide menos compresión que la mínima.
        assert_eq!(next_quality(&[(20., 10.)], 1e6), QUALITIES.0);
    }

    #[test]
    fn la_muestra_recorre_todo_el_clip() {
        assert!(sampled(60 * 12, 60).is_none());
        let numbers = sampled(60 * 60, 60).unwrap();
        assert_eq!(numbers.len(), 90 * 10);
        assert!(numbers.is_sorted() && numbers[0] == 180);
        assert!(*numbers.last().unwrap() >= 60 * 57);
    }

    #[test]
    fn la_resolucion_baja_por_escalones() {
        assert_eq!(
            ladder((1440, 60)),
            [(1440, 60), (1080, 60), (720, 60), (720, 30), (480, 30)]
        );
        assert_eq!(ladder((720, 30)), [(720, 30), (480, 30)]);
        assert_eq!(ladder((480, 30)), [(480, 30)]);
    }

    #[test]
    fn la_mezcla_va_antes_que_las_fuentes() {
        let sources = |names: &[&str]| -> Vec<_> {
            names
                .iter()
                .enumerate()
                .map(|(i, name)| (name.to_string(), Some(i)))
                .collect()
        };
        let named = |names: &[&str], audio| lanes(sources(names), audio);
        assert_eq!(
            named(&["Discord", "Micrófono"], AudioOut::PerSource),
            [
                ("Mezcla".to_string(), None),
                ("Discord".into(), Some(0)),
                ("Micrófono".into(), Some(1)),
            ]
        );
        assert_eq!(
            named(&["Discord", "Micrófono"], AudioOut::Mix),
            [("Mezcla".to_string(), None)]
        );
        // Con una sola fuente la mezcla sería la misma pista repetida.
        assert_eq!(
            named(&["Discord"], AudioOut::PerSource),
            [("Discord".to_string(), Some(0))]
        );
        assert!(named(&[], AudioOut::PerSource).is_empty());
    }
}
