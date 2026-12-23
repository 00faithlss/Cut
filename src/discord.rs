//! Copia liviana de un clip para pegarla en Discord: menos de 20 MB en H.264.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::{
    codec::Codec,
    editor::{
        clip::Clip,
        draft,
        export::Request,
        helper,
        model::{Edit, Framing, Preset, Settings},
        overlay::Show,
    },
    replay::Result,
};

/// Lo que admite Discord sin Nitro.
pub const MAX_BYTES: u64 = 20_000_000;
/// Por encima de esto la imagen quedaría irreconocible en 20 MB.
pub const MAX_SECONDS: f64 = 320.;

fn folder() -> PathBuf {
    std::env::temp_dir().join("Cut").join("Discord")
}

/// Las copias ya pegadas se borran al día siguiente.
fn clean(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| {
                at.elapsed()
                    .is_ok_and(|age| age > Duration::from_secs(86_400))
            });
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// El archivo listo para pegar. Un clip que ya cabe se copia tal cual, salvo que esté en
/// un códec que Discord no muestra o lleve las teclas encima.
pub fn prepare(clip: &Arc<Clip>, progress: &mut dyn FnMut(f64) -> bool) -> Result<(PathBuf, u64)> {
    let bytes = std::fs::metadata(&clip.path)?.len();
    let mut edit = Edit::fresh(clip.dur, clip.tracks.len());
    edit.keys = draft::keys(&clip.path);
    // Discord no lee las pulsaciones guardadas aparte: hay que dejarlas en la imagen.
    let keys = edit.keys.show == Show::On && !crate::mp4::presses(&clip.path).is_empty();
    if bytes < MAX_BYTES && clip.recorded.codec == Codec::H264 && !keys {
        return Ok((clip.path.clone(), bytes));
    }
    if clip.dur > MAX_SECONDS {
        return Err("Dura demasiado para 20 MB. Recórtalo primero con Recorte rápido.".into());
    }
    let folder = folder();
    clean(&folder);
    let request = Request {
        edit,
        framing: Framing::default(),
        settings: Settings {
            preset: Preset::Light,
            max_mb: (MAX_BYTES / 1_000_000) as u32,
            ..Settings::default()
        },
        name: clip.stem(),
    };
    let done = helper::render(clip, &[], &request, &folder, progress)?;
    let bytes = std::fs::metadata(&done.path)?.len();
    Ok((done.path, bytes))
}
