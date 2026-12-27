//! Slow work of the Editor, each in its own thread; the answers arrive as events.
use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant, SystemTime},
};

use windows::Win32::{
    Foundation::{COLORREF, HWND},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW},
};

use super::{
    audio,
    clip::Clip,
    draft::{self, Draft},
    export::{self, Exported, Request},
    helper,
    player::{Image, Shot},
    shell,
};
use crate::{clip_name, replay::Result};

pub enum Event {
    Recents(Vec<(Clip, Option<SystemTime>)>),
    Open(Clip),
    Imported {
        clip: Clip,
        epoch: u64,
        video: bool,
    },
    /// Los archivos que usaba una edición guardada, o `None` si falta alguno.
    Restored {
        epoch: u64,
        draft: Box<Draft>,
        sources: Option<Vec<Clip>>,
    },
    Peaks {
        epoch: u64,
        media: Option<usize>,
        track: usize,
        values: Vec<f32>,
    },
    Shown(Shot, std::result::Result<Image, String>),
    Thumb(Shot, Option<Image>),
    Directory(PathBuf),
    Progress(f64),
    Exported(std::result::Result<Exported, String>),
    FrameSaved,
    Color(u32),
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Clip,
    Video,
    Audio,
}

pub fn is_mp4(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
}

fn read(path: &Path) -> Result<Clip> {
    let _com = crate::com::Mta::enter()?;
    if !is_mp4(path) {
        return Err(tr!("Elige un clip MP4.", "Choose an MP4 clip.").into());
    }
    // Media Foundation interpreta como una URL el prefijo \\?\ de canonicalize.
    Clip::open(&std::path::absolute(path)?)
}

/// Windows' dialogs pump messages, which GPUI does not allow in its own thread.
fn dialog(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        work();
        if ready {
            CoUninitialize();
        }
    });
}

pub fn error(owner: isize, text: String) {
    dialog(move || shell::error(Some(HWND(owner as *mut _)), &text));
}

/// El selector de colores de Windows; el color va como 0xRRGGBB.
pub fn color(owner: isize, current: u32, tx: Sender<Event>) {
    let swap = |c: u32| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF;
    dialog(move || {
        let mut custom = [COLORREF(0xFFFFFF); 16];
        for (slot, (color, _)) in custom.iter_mut().zip(super::items::COLORS) {
            *slot = COLORREF(swap(color));
        }
        let mut choice = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: HWND(owner as *mut _),
            rgbResult: COLORREF(swap(current)),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_FULLOPEN | CC_RGBINIT,
            ..Default::default()
        };
        if unsafe { ChooseColorW(&mut choice) }.as_bool() {
            let _ = tx.send(Event::Color(swap(choice.rgbResult.0)));
        }
    });
}

pub fn choose(owner: isize, folder: PathBuf, pick: Pick, epoch: u64, tx: Sender<Event>) {
    dialog(move || {
        let path = match shell::choose(HWND(owner as *mut _), &folder, pick == Pick::Audio) {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                let _ = tx.send(Event::Error(error.to_string()));
                return;
            }
        };
        std::thread::spawn(move || {
            let load = || match pick {
                Pick::Audio => {
                    let _com = crate::com::Mta::enter()?;
                    Clip::open_audio(&std::path::absolute(&path)?)
                }
                _ => read(&path),
            };
            let event = match (load(), pick) {
                (Ok(clip), Pick::Clip) => Event::Open(clip),
                (Ok(clip), _) => Event::Imported {
                    clip,
                    epoch,
                    video: pick == Pick::Video,
                },
                (Err(error), Pick::Clip) => Event::Error(trf!(
                    "No se pudo abrir el clip. {error}",
                    "Couldn't open the clip. {error}"
                )),
                (Err(error), _) => Event::Error(trf!(
                    "No se pudo importar el archivo. {error}",
                    "Couldn't import the file. {error}"
                )),
            };
            let _ = tx.send(event);
        });
    });
}

pub fn open(path: PathBuf, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let _ = tx.send(match read(&path) {
            Ok(clip) => Event::Open(clip),
            Err(error) => Event::Error(trf!(
                "No se pudo abrir el clip. {error}",
                "Couldn't open the clip. {error}"
            )),
        });
    });
}

/// Busca la edición guardada de un clip y abre los archivos que tenía añadidos.
pub fn restore(clip: Arc<Clip>, epoch: u64, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let Some(draft) = draft::load(&clip) else {
            return;
        };
        let open = |(path, audio): &(PathBuf, bool)| {
            let _com = crate::com::Mta::enter()?;
            if *audio {
                Clip::open_audio(path)
            } else {
                Clip::open(path)
            }
        };
        let sources = draft.sources.iter().map(open).collect::<Result<_>>().ok();
        let _ = tx.send(Event::Restored {
            epoch,
            draft: Box::new(draft),
            sources,
        });
    });
}

pub fn folder(owner: isize, current: PathBuf, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let event = match crate::export_folder::choose(
            owner,
            &current,
            crate::export_folder::Folder::Clips.title(),
        ) {
            Ok(Some(path)) => Event::Directory(path),
            Ok(None) => return,
            Err(error) => Event::Error(error.to_string()),
        };
        let _ = tx.send(event);
    });
}

pub fn reveal(path: PathBuf, tx: Sender<Event>) {
    dialog(move || {
        if let Err(error) = shell::reveal(&path) {
            let _ = tx.send(Event::Error(error.to_string()));
        }
    });
}

/// The newest clips of the folder.
pub fn scan(directory: PathBuf, count: usize, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let mut found: Vec<_> = crate::library::clip_files(&directory)
            .into_iter()
            .map(|file| (file.modified, file.path))
            .collect();
        found.sort_unstable_by(|a, b| b.cmp(a));
        let clips = found
            .into_iter()
            .filter_map(|(modified, path)| Some((read(&path).ok()?, Some(modified))))
            .take(count)
            .collect();
        let _ = tx.send(Event::Recents(clips));
    });
}

pub fn peaks(clip: Arc<Clip>, media: Option<usize>, epoch: u64, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let Ok(_com) = crate::com::Mta::enter() else {
            return;
        };
        for (track, lane) in clip.tracks.iter().enumerate() {
            let mut pending = Vec::new();
            let send = |values| {
                tx.send(Event::Peaks {
                    epoch,
                    media,
                    track,
                    values,
                })
                .is_ok()
            };
            let _ = audio::peaks(&clip.path, lane, clip.dur, |mut values| {
                pending.append(&mut values);
                pending.len() < 250 || send(std::mem::take(&mut pending))
            });
            if !send(pending) {
                return;
            }
        }
    });
}

pub fn export(
    clip: Arc<Clip>,
    sources: Vec<Arc<Clip>>,
    request: Request,
    directory: PathBuf,
    tx: Sender<Event>,
) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let began = Instant::now();
        crate::log_info!(
            "Exportando {} s de {}.mp4.",
            crate::logs::tenths(request.edit.total()),
            clip.stem()
        );
        let mut last = began - Duration::from_secs(1);
        let result = helper::render(&clip, &sources, &request, &directory, &mut |value| {
            if last.elapsed() >= Duration::from_millis(90) {
                let _ = tx.send(Event::Progress(value));
                last = Instant::now();
            }
            !stop.load(Ordering::Relaxed)
        });
        let took = crate::logs::tenths(began.elapsed().as_secs_f64());
        match &result {
            Ok(done) => crate::log_info!(
                "Exportado {}: {}x{} a {} FPS, {} en {took} s.",
                done.path.file_name().unwrap_or_default().to_string_lossy(),
                done.width,
                done.height,
                done.fps,
                crate::library::size(std::fs::metadata(&done.path).map_or(0, |m| m.len()))
            ),
            Err(_) if stop.load(Ordering::Relaxed) => {
                crate::log_info!("Se canceló la exportación tras {took} s.");
            }
            Err(error) => {
                crate::log_error!("Falló la exportación tras {took} s: {error}");
            }
        }
        let _ = tx.send(Event::Exported(result.map_err(|error| error.to_string())));
    });
    cancel
}

pub fn frame(
    clip: Arc<Clip>,
    sources: Vec<Arc<Clip>>,
    request: Request,
    directory: PathBuf,
    time: f64,
    tx: Sender<Event>,
) {
    std::thread::spawn(move || {
        let event = match save_frame(&directory, &clip, &sources, &request, time) {
            Ok(()) => Event::FrameSaved,
            Err(error) => {
                crate::log_warn!("No se pudo guardar el fotograma: {error}");
                Event::Error(error.to_string())
            }
        };
        let _ = tx.send(event);
    });
}

fn save_frame(
    directory: &Path,
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    time: f64,
) -> Result<()> {
    let (width, height, mut bytes) =
        export::frame(clip, sources, &request.edit, &request.framing, time)?;
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    std::fs::create_dir_all(directory)?;
    let name = clip_name::safe_game_name(&format!("{}_{}", clip.stem(), tr!("fotograma", "frame")));
    for i in 1.. {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!("_{i:02}")
        };
        let path = directory.join(format!("{name}{suffix}.png"));
        match File::options().create_new(true).write(true).open(&path) {
            Ok(file) => {
                let mut png = png::Encoder::new(BufWriter::new(file), width, height);
                png.set_color(png::ColorType::Rgba);
                let result = png.write_header().and_then(|mut png| {
                    png.write_image_data(&bytes)?;
                    png.finish()
                });
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&path);
                    return Err(error.into());
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}
