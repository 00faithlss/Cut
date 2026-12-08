use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use win_native_media::{VideoConfig, encoder::EncodedSample};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

use super::{
    audio::{self, Bank},
    clip::{Clip, Index, Sample},
    compose::{Compositor, View},
    model::{AudioOut, Edit, Framing, Seg, Settings},
    video::{self, Picture, Reader},
};
use crate::{
    audio::History, clip_name, codec::Parameters, gpu::Encoder, mix::Mix, mp4, replay::Result,
    scale::Scaler,
};

type Progress<'a> = &'a mut dyn FnMut(f64) -> bool;

fn active(progress: Progress<'_>, fraction: f64) -> Result<()> {
    if progress(fraction) {
        Ok(())
    } else {
        Err("Exportación cancelada.".into())
    }
}

struct Part<'a> {
    segment: Seg,
    samples: &'a [Sample],
    encode: usize,
}

fn copy_plan<'a>(edit: &Edit, index: &'a Index) -> Option<Vec<Part<'a>>> {
    if !edit.texts.is_empty()
        || !edit.zooms.is_empty()
        || edit.fade_in != 0.
        || edit.fade_out != 0.
        || edit.video.first()?.at > 0.00001
        || edit
            .video
            .iter()
            .any(|segment| segment.media.is_some() || segment.speed != 1.)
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
            .and_then(|index| copy_plan(edit, index))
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
        return Err("El recorte no contiene video.".into());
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
        let audio = Audio::new(clip, sources, request)?;
        let copy = !request.settings.reencode(&request.framing);
        let plan = clip
            .index
            .as_ref()
            .filter(|_| copy)
            .and_then(|index| copy_plan(edit, index).map(|plan| (index, plan)));
        let plan = plan.and_then(|(index, plan)| {
            encode_boundaries(clip, index, &plan, progress)
                .ok()
                .map(|boundaries| (index, plan, boundaries))
        });
        active(progress, 0.)?;
        let output = if let Some((index, plan, boundaries)) = plan {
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
                        let packet = boundary.next().ok_or("Falta un fotograma del corte.")?;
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
        audio.write(&mut mux, clip, sources, edit, progress)?;
        mux.finish()?;
        active(progress, 0.99)?;
        if request.settings.preset == super::model::Preset::Light
            && std::fs::metadata(&temporary)?.len() > u64::from(request.settings.max_mb) * 1_000_000
        {
            return Err(
                "El archivo supera el tamaño elegido. Acorta el recorte o elige un límite mayor."
                    .into(),
            );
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
    let source = part.map_or(segment.start, |segment| segment.source(time));
    let input =
        super::clip::media(clip, sources, segment.media).ok_or("Falta un video importado.")?;
    let device = video::device()?;
    let mut reader = Reader::open(&input.path, &device)?;
    reader.seek(source)?;
    let mut picture = reader.read()?.ok_or("No se pudo abrir el fotograma.")?;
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
    compositor.draw(
        reader.upload(&picture)?,
        reader.coded,
        reader.size,
        &view,
        size,
    )?;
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
        return Err("El recorte requiere demasiados tramos de enlace.".into());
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
                    let picture = reader.read()?.ok_or("Falta un fotograma del clip.")?;
                    if picture.time + 0.00001 >= sample.time {
                        break picture;
                    }
                    active(progress, 0.)?;
                };
                if (picture.time - sample.time).abs() > 0.00001 {
                    return Err("El fotograma no coincide con el índice del clip.".into());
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
                        return Err("El codificador dejó de responder.".into());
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
                return Err("El codificador usa parámetros diferentes a los del clip.".into());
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
    let mix = (super::clip::MIX.to_owned(), None);
    if audio == AudioOut::Mix {
        return vec![mix];
    }
    if included.len() > 1 {
        included.insert(0, mix);
    }
    included
}

struct Audio {
    tracks: Vec<(String, Option<usize>, Mix, History)>,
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
        for (name, track) in lanes {
            let mix = Mix::combined()?;
            let history = mix.new_history(&name);
            tracks.push((name, track, mix, history));
        }
        Ok(Self { tracks })
    }

    fn names(&self) -> impl Iterator<Item = (String, u16)> + '_ {
        self.tracks.iter().map(|(name, _, _, _)| (name.clone(), 2))
    }

    fn write(
        self,
        mux: &mut mp4::Mux,
        clip: &Clip,
        sources: &[Arc<Clip>],
        edit: &Edit,
        progress: Progress<'_>,
    ) -> Result<()> {
        if self.tracks.is_empty() {
            return Ok(());
        }
        let origin = edit.span().0;
        let mut bank = Bank::for_export(clip, sources, edit)?;
        let step = 1. / f64::from(audio::RATE);
        let samples = (edit.total() / step).ceil() as u64;
        let blocks = samples.div_ceil(u64::from(mp4::AAC_BLOCK));
        // Un segundo de audio (384 KB) va en el heap, no en la pila del hilo de exportación.
        let mut frames = vec![[0f32; 2]; audio::RATE as usize];
        for (i, (_, lane, mut mix, mut history)) in self.tracks.into_iter().enumerate() {
            for start in (0..samples).step_by(frames.len()) {
                active(progress, 0.82 + 0.16 * start as f64 / samples as f64)?;
                let pcm = &mut frames[..(samples - start).min(u64::from(audio::RATE)) as usize];
                let time = origin + start as f64 * step;
                if let Some(lane) = lane {
                    pcm.fill([0.; 2]);
                    bank.add(edit, lane, time, step, pcm)?;
                } else {
                    bank.mix(edit, None, time, step, pcm)?;
                }
                mix.add_samples(start, pcm);
                mix.render(
                    Duration::from_secs_f64((start as usize + pcm.len()) as f64 * step),
                    &mut history,
                )?;
            }
            mix.finish(
                Duration::from_secs_f64(blocks as f64 * f64::from(mp4::AAC_BLOCK) * step),
                &mut history,
            )?;
            let mut audio = mp4::AudioSamples::new(&history, Duration::ZERO);
            for block in 0..blocks {
                mux.audio(i, block, 2, audio.sample(block))?;
            }
        }
        Ok(())
    }
}

fn encode(
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    target: (&Path, File),
    audio: &Audio,
    progress: Progress<'_>,
) -> Result<(mp4::Mux, (u32, u32, u32))> {
    let edit = &request.edit;
    let (path, file) = target;
    let effective = request
        .settings
        .effective(clip.recorded.as_h264(), edit.total());
    let (w, h) = request
        .framing
        .dims(effective.h, (clip.recorded.w, clip.recorded.h));
    // El tamaño máximo ya cuenta una pista de audio; las demás se descuentan del video.
    let bitrate = if request.settings.preset == super::model::Preset::Light {
        (effective.br - 0.13 * audio.tracks.len().saturating_sub(1) as f64).max(0.3)
    } else {
        effective.br
    };
    let device = video::device()?;
    let config = VideoConfig {
        width: w,
        height: h,
        fps: effective.fps,
        bitrate: (bitrate * 1e6) as u32,
        keyframe_interval: effective.fps,
    };
    let (mut encoder, configured) = Encoder::open_any(&device, config)?;
    let fps = configured.fps;
    let mut medium = edit.video[0].media;
    let first = super::clip::media(clip, sources, medium).ok_or("Falta un video importado.")?;
    let mut reader = Reader::open(&first.path, &device)?;
    let mut compositor = Compositor::new(&device)?;
    let mut scaler = Scaler::new(&device, (w, h), w, h, fps, DXGI_FORMAT_NV12)?;
    let mut current = reader.read()?;
    let mut next = None;
    let mut last_segment = None;
    let mut packets = Vec::new();
    let mut output = None;
    let mut file = Some(file);
    let count = (edit.total() * f64::from(fps)).ceil().max(1.) as u64;
    let mut processed = 0;
    let mut flush = |packets: &mut Vec<EncodedSample>, parameters: &Parameters| -> Result<()> {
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
        let mux = output
            .as_mut()
            .ok_or("No se pudo abrir el archivo exportado.")?;
        for packet in packets.drain(..) {
            let start = ticks(processed as f64 / f64::from(fps));
            let end = ticks(((processed + 1) as f64 / f64::from(fps)).min(edit.total()));
            mux.video(
                start,
                end.saturating_sub(start),
                packet.is_keyframe,
                parameters.own_sample(packet.data)?,
            )?;
            processed += 1;
        }
        Ok(())
    };
    for number in 0..count {
        let relative = number as f64 / f64::from(fps);
        let time = edit.span().0 + relative;
        let frame = {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                active(progress, 0.82 * number as f64 / count as f64)?;
                encoder.poll(&mut packets)?;
                flush(&mut packets, &encoder.parameters)?;
                if encoder.accepts_input()
                    && let Some(frame) = encoder.input_frame()?
                {
                    break frame;
                }
                if Instant::now() >= deadline {
                    return Err("El codificador dejó de responder.".into());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let segment = edit.video_at(time);
        if let Some(i) = segment {
            let piece = edit.video[i];
            let source = piece.source(time);
            if last_segment != segment {
                if medium != piece.media {
                    medium = piece.media;
                    let input = super::clip::media(clip, sources, medium)
                        .ok_or("Falta un video importado.")?;
                    reader = Reader::open(&input.path, &device)?;
                }
                reader.seek(source)?;
                current = reader.read()?;
                next = reader.read()?;
                last_segment = segment;
            }
            while next
                .as_ref()
                .is_some_and(|picture: &Picture| picture.time <= source + 0.00001)
            {
                current = next.take();
                next = reader.read()?;
            }
        }
        let mut view = View::on_canvas(&request.framing, reader.size, (w, h));
        view.black = if segment.is_some() {
            edit.black_at(time)
        } else {
            1.
        };
        view.window = edit.window_at(time);
        let picture = current
            .as_ref()
            .ok_or("No se pudo leer un fotograma del recorte.")?;
        let rgb = compositor.draw(
            reader.upload(picture)?,
            reader.coded,
            reader.size,
            &view,
            (w, h),
        )?;
        compositor.write(&edit.texts_at(time), view.black)?;
        scaler.stretch_texture(&rgb, w, h, &frame.texture, frame.index)?;
        encoder.submit(&frame, Duration::from_secs_f64(relative))?;
    }
    encoder.drain(&mut packets)?;
    flush(&mut packets, &encoder.parameters)?;
    if processed != count {
        return Err(format!("El codificador entregó {processed} de {count} fotogramas.").into());
    }
    Ok((
        output.ok_or("El codificador no produjo video.")?,
        (w, h, fps),
    ))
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
