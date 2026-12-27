//! Grabación manual: escribe a disco los mismos paquetes que llenan el replay, sin
//! codificar otra vez, hasta que se detiene.
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use win_native_media::audio::EncodedAudio;

use crate::editor::clip::MIX;
use crate::{
    audio::{self, ClipAudio},
    clip_folder, clip_name, clip_space, keys, mp4,
    replay::{Result, storage::Frame},
};

/// Con menos espacio libre que esto, la grabación se cierra sola para no perderse.
const MIN_FREE: u64 = 1_000_000_000;
/// Lo que tarda como mucho en llegar un bloque de audio ya capturado.
const AUDIO_LAG: Duration = Duration::from_secs(2);
const AUDIO_EVERY: Duration = Duration::from_millis(250);
const SPACE_EVERY: Duration = Duration::from_secs(5);

/// Cómo terminó una grabación.
pub struct Finished {
    pub path: PathBuf,
    pub seconds: u64,
    /// Por qué se cerró antes de detenerla, si fue así.
    pub note: Option<String>,
}

#[derive(Default)]
struct Shared {
    millis: AtomicU64,
    bytes: AtomicU64,
    discard: AtomicBool,
}

/// Una grabación en marcha. Termina cuando el replay deja de enviarle fotogramas.
pub struct Recording(Arc<Shared>);

impl Recording {
    pub fn seconds(&self) -> u64 {
        self.0.millis.load(Ordering::Relaxed) / 1000
    }
    pub fn bytes(&self) -> u64 {
        self.0.bytes.load(Ordering::Relaxed)
    }
    /// Al terminar no queda ningún archivo.
    pub fn discard(&self) {
        self.0.discard.store(true, Ordering::Relaxed);
    }
}

/// Lo que necesita el hilo que escribe el archivo.
pub struct Source {
    pub frames: mpsc::Receiver<Frame>,
    pub video: mp4::Video,
    pub audio: audio::Tracks,
    pub settings: audio::SharedSettings,
    pub keys: keys::Shared,
    pub window: Option<isize>,
}

pub fn start(
    source: Source,
    directory: &Path,
    done: impl FnOnce(std::result::Result<Option<Finished>, String>) + Send + 'static,
) -> Result<Recording> {
    std::fs::create_dir_all(directory)?;
    if clip_space::free_space(directory).is_some_and(|free| free < MIN_FREE) {
        return Err(tr!(
            "Queda menos de 1 GB libre en el disco de los clips.",
            "There's less than 1 GB free on the clips disk."
        )
        .into());
    }
    let folder = clip_folder::current(source.window);
    let name = format!("{}_manual", clip_name::new_name(Some(&folder)));
    let (temporary, file) = clip_name::create_temporary(directory, &name)?;
    let shared = Arc::new(Shared::default());
    let recording = Recording(shared.clone());
    let directory = directory.to_path_buf();
    thread::Builder::new()
        .name("cut-recording".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                save(source, &directory, folder, &temporary, file, &shared)
                    .map_err(|error| error.to_string())
            }))
            .unwrap_or_else(|_| {
                Err(tr!(
                    "La grabación se interrumpió.",
                    "The recording was interrupted."
                )
                .into())
            });
            if !matches!(result, Ok(Some(_))) {
                let _ = std::fs::remove_file(&temporary);
            }
            done(result);
        })?;
    Ok(recording)
}

fn save(
    source: Source,
    directory: &Path,
    mut folder: String,
    temporary: &Path,
    file: File,
    shared: &Shared,
) -> Result<Option<Finished>> {
    let window = source.window;
    let (length, note) = write(source, directory, temporary, file, shared)?;
    if shared.discard.load(Ordering::Relaxed) {
        return Ok(None);
    }
    // Se pudo empezar a grabar antes de abrir el juego.
    if clip_folder::DESKTOP.is(&folder) {
        folder = clip_folder::current(window);
    }
    let name = format!("{}_manual", clip_name::new_name(Some(&folder)));
    let folder =
        crate::native_ui::preferences::Preferences::load().capture_directory(directory, &folder);
    std::fs::create_dir_all(&folder)?;
    Ok(Some(Finished {
        path: clip_name::publish(temporary, &folder, &name)?,
        seconds: length.as_secs(),
        note,
    }))
}

fn write(
    source: Source,
    directory: &Path,
    temporary: &Path,
    file: File,
    shared: &Shared,
) -> Result<(Duration, Option<String>)> {
    let Source {
        frames,
        video,
        audio,
        settings,
        keys,
        ..
    } = source;
    let frame_time = Duration::from_nanos(1_000_000_000 / u64::from(video.fps));
    let mut previous = frames
        .recv()
        .map_err(|_| tr!("La grabación quedó vacía.", "The recording is empty."))?;
    if !previous.is_keyframe {
        return Err(tr!("Falta un fotograma clave.", "A keyframe is missing.").into());
    }
    let origin = previous.timestamp;
    let mut mux = mp4::Mux::create(temporary, file, &video, std::iter::empty())?;
    let mut sound = Sound::new(&mut mux, origin)?;
    let mut pressed = keys.lock().unwrap().since(origin);
    let mut bytes = 0;
    let (mut next_audio, mut next_space) = (AUDIO_EVERY, SPACE_EVERY);
    let mut note = None;
    let start =
        |frame: &Frame| mp4::ticks(frame.timestamp.saturating_sub(origin), mp4::VIDEO_CLOCK);
    while let Ok(frame) = frames.recv() {
        let at = start(&previous);
        mux.video(
            at,
            start(&frame).saturating_sub(at),
            previous.is_keyframe,
            previous.sample(&video.parameters)?,
        )?;
        bytes += previous.len() as u64;
        previous = frame;
        let elapsed = previous.timestamp.saturating_sub(origin);
        shared
            .millis
            .store(elapsed.as_millis() as u64, Ordering::Relaxed);
        if elapsed >= next_audio {
            next_audio = elapsed + AUDIO_EVERY;
            pressed.pull(&keys.lock().unwrap());
            bytes += sound.pump(
                &mut mux,
                &audio,
                &settings,
                elapsed.saturating_sub(AUDIO_LAG),
            )?;
            shared.bytes.store(bytes, Ordering::Relaxed);
        }
        if elapsed >= next_space {
            next_space = elapsed + SPACE_EVERY;
            if clip_space::free_space(directory).is_some_and(|free| free < MIN_FREE) {
                note = Some(
                    tr!(
                        "Se cerró sola porque el disco casi no tiene espacio.",
                        "It stopped on its own because the disk is almost full."
                    )
                    .into(),
                );
                break;
            }
        }
    }
    drop(frames);
    if shared.discard.load(Ordering::Relaxed) {
        return Ok((Duration::ZERO, None));
    }
    let at = start(&previous);
    let length = previous.timestamp.saturating_sub(origin) + frame_time;
    mux.video(
        at,
        mp4::ticks(length, mp4::VIDEO_CLOCK).saturating_sub(at),
        previous.is_keyframe,
        previous.sample(&video.parameters)?,
    )?;
    // El audio del último instante todavía pasa por la mezcla.
    thread::sleep(Duration::from_millis(400));
    sound.end = Some(sound.blocks(length));
    sound.pump(&mut mux, &audio, &settings, length)?;
    pressed.pull(&keys.lock().unwrap());
    mux.keys(pressed.presses(length));
    mux.finish()?;
    Ok((length, note))
}

struct Track {
    id: String,
    channels: u16,
    index: usize,
    /// Primer bloque de 1024 muestras que falta escribir.
    next: u64,
    last: Option<Duration>,
}

/// Pistas de audio del archivo. La mezcla va primero; una aplicación que suena más
/// tarde agrega su pista y el tiempo anterior queda en silencio.
struct Sound {
    origin: Duration,
    tracks: Vec<Track>,
    /// Bloques totales, cuando ya se conoce el final.
    end: Option<u64>,
}

impl Sound {
    fn new(mux: &mut mp4::Mux, origin: Duration) -> Result<Self> {
        let mut sound = Self {
            origin,
            tracks: Vec::new(),
            end: None,
        };
        sound.add(mux, "mix", MIX.get(), 2)?;
        Ok(sound)
    }

    fn add(&mut self, mux: &mut mp4::Mux, id: &str, name: &str, channels: u16) -> Result<()> {
        self.tracks.push(Track {
            id: id.into(),
            channels,
            index: mux.add_audio(name.into(), channels)?,
            next: 0,
            last: None,
        });
        Ok(())
    }

    fn blocks(&self, length: Duration) -> u64 {
        mp4::ticks(length, mp4::AUDIO_CLOCK).div_ceil(u64::from(mp4::AAC_BLOCK))
    }

    /// Escribe el audio nuevo y completa con silencio lo que ya no va a llegar, hasta
    /// `settled`. Devuelve los bytes escritos.
    fn pump(
        &mut self,
        mux: &mut mp4::Mux,
        audio: &audio::Tracks,
        settings: &audio::SharedSettings,
        settled: Duration,
    ) -> Result<u64> {
        let settings = settings.lock().unwrap().clone();
        let separate = settings.clip_audio == ClipAudio::Separate;
        let mut batches: Vec<(String, String, u16, Vec<Arc<EncodedAudio>>)> = Vec::new();
        {
            let history = audio.lock().unwrap();
            for (id, track) in history.iter() {
                if id != "mix" && !(separate && settings.gain(id).include) {
                    continue;
                }
                let last = self
                    .tracks
                    .iter()
                    .find(|t| t.id == *id && t.channels == track.channels)
                    .and_then(|t| t.last);
                let packets: Vec<_> = track.pending(self.origin, last).cloned().collect();
                if !packets.is_empty() {
                    batches.push((id.clone(), track.name.clone(), track.channels, packets));
                }
            }
        }
        batches.sort_by(|a, b| a.1.cmp(&b.1));
        let mut bytes = 0;
        for (id, name, channels, packets) in batches {
            let found = |t: &Track| t.id == id && t.channels == channels;
            if !self.tracks.iter().any(found) {
                self.add(mux, &id, &name, channels)?;
            }
            let Some(track) = self.tracks.iter_mut().find(|t| found(t)) else {
                continue;
            };
            for packet in packets {
                track.last = Some(packet.timestamp);
                let position = mp4::ticks(packet.timestamp - self.origin, mp4::AUDIO_CLOCK);
                let size = u64::from(mp4::AAC_BLOCK);
                let block = (position + size / 2) / size;
                if block < track.next || self.end.is_some_and(|end| block >= end) {
                    continue;
                }
                fill(mux, track, block)?;
                mux.audio(track.index, block, channels, Some(&packet.data))?;
                track.next = block + 1;
                bytes += packet.data.len() as u64;
            }
        }
        // Un reproductor necesita el audio cerca de su video: el silencio no se deja
        // para el final.
        let until = self.end.unwrap_or_else(|| self.blocks(settled));
        for track in &mut self.tracks {
            fill(mux, track, until)?;
        }
        Ok(bytes)
    }
}

fn fill(mux: &mut mp4::Mux, track: &mut Track, until: u64) -> Result<()> {
    while track.next < until {
        mux.audio(track.index, track.next, track.channels, None)?;
        track.next += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Parameters;
    use crate::replay::storage::Writer;
    use std::collections::HashSet;
    use win_native_media::encoder::EncodedSample;

    const SPS: [u8; 27] = [
        0x67, 0x64, 0x00, 0x28, 0xac, 0xd9, 0x40, 0x78, 0x02, 0x27, 0xe5, 0xc0, 0x44, 0x00, 0x00,
        0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xf0, 0x3c, 0x60, 0xc6, 0x58,
    ];

    fn video() -> mp4::Video {
        mp4::Video {
            width: 1920,
            height: 1080,
            fps: 30,
            parameters: Parameters {
                sps: SPS.to_vec(),
                pps: vec![0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0],
                ..Default::default()
            },
        }
    }

    fn packet(at: Duration) -> Arc<EncodedAudio> {
        Arc::new(EncodedAudio {
            data: vec![0x21, 0x10, 0x00, 0x00, 0x00, 0x1c],
            timestamp: at,
        })
    }

    /// Graba `seconds` con fotogramas de `size` bytes y devuelve el archivo.
    fn record(name: &str, seconds: u64, size: usize, tracks: audio::Tracks) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{name}-{}.mp4", std::process::id()));
        let (tx, frames) = mpsc::channel();
        let source = Source {
            frames,
            video: video(),
            audio: tracks,
            settings: Arc::new(std::sync::Mutex::new(Arc::new(audio::Settings {
                clip_audio: ClipAudio::Separate,
                ..Default::default()
            }))),
            keys: Default::default(),
            window: None,
        };
        let feeder = thread::spawn(move || {
            let mut data = vec![0x41; size.max(8)];
            data[..5].copy_from_slice(&[0, 0, 0, 1, 0x65]);
            let sample = Writer::default()
                .append(EncodedSample {
                    data,
                    timestamp: Duration::ZERO,
                    is_keyframe: true,
                })
                .unwrap();
            for index in 0..seconds * 30 {
                // Todos comparten los mismos bytes: tres horas caben en memoria.
                let mut frame = sample.clone();
                frame.timestamp =
                    Duration::from_secs(100) + Duration::from_nanos(index * 1_000_000_000 / 30);
                frame.is_keyframe = index % 30 == 0;
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        let file = File::create(&path).unwrap();
        let (length, note) = write(
            source,
            &std::env::temp_dir(),
            &path,
            file,
            &Shared::default(),
        )
        .unwrap();
        feeder.join().unwrap();
        assert!(note.is_none());
        assert!(length.abs_diff(Duration::from_secs(seconds)) < Duration::from_millis(5));
        path
    }

    fn open(path: &Path) -> ::mp4::Mp4Reader<std::io::BufReader<File>> {
        let size = std::fs::metadata(path).unwrap().len();
        ::mp4::Mp4Reader::read_header(std::io::BufReader::new(File::open(path).unwrap()), size)
            .unwrap()
    }

    #[test]
    fn las_pistas_que_llegan_tarde_empiezan_con_silencio_y_duran_lo_mismo() {
        let tracks: audio::Tracks = Default::default();
        let history = |name: &str, from: u64, to: u64| audio::History {
            name: name.into(),
            channels: 2,
            packets: (from..to)
                .map(|i| packet(Duration::from_secs(100) + Duration::from_nanos(i * 21_333_333)))
                .collect(),
            wave: Default::default(),
        };
        {
            let mut all = tracks.lock().unwrap();
            all.insert("mix".into(), history("Mezcla", 0, 280));
            all.insert("app:juego".into(), history("Juego", 100, 150));
        }
        let path = record("cut-grabacion-pistas", 6, 64, tracks);
        let reader = open(&path);
        let mut seen = HashSet::new();
        for track in reader.tracks().values() {
            let length = track.duration().as_secs_f64();
            assert!((5.95..6.05).contains(&length), "{length}");
            seen.insert(track.trak.mdia.hdlr.name.clone());
        }
        assert_eq!(reader.tracks().len(), 3);
        assert!(seen.iter().any(|name| name.contains("Juego")), "{seen:?}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "Escribe más de 4 GB en la carpeta temporal"]
    fn una_grabacion_de_tres_horas_y_mas_de_4_gb_se_puede_leer() {
        let path = record("cut-grabacion-larga", 3 * 3600, 14_000, Default::default());
        assert!(std::fs::metadata(&path).unwrap().len() > u64::from(u32::MAX));
        let mut reader = open(&path);
        assert!((reader.duration().as_secs_f64() - 10_800.).abs() < 0.1);
        let count = reader.sample_count(1).unwrap();
        let last = reader.read_sample(1, count).unwrap().unwrap();
        assert_eq!(last.bytes.len(), 14_000);
        let _com = crate::com::Mta::enter().unwrap();
        let clip = crate::editor::clip::Clip::open(&path).map(|clip| clip.dur);
        std::fs::remove_file(&path).unwrap();
        assert!((clip.unwrap() - 10_800.).abs() < 0.1);
    }
}
