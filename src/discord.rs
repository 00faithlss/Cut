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
        export::Request,
        helper,
        model::{Edit, Framing, Preset, Settings},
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
/// un códec que Discord no muestra.
pub fn prepare(clip: &Arc<Clip>, progress: &mut dyn FnMut(f64) -> bool) -> Result<(PathBuf, u64)> {
    let bytes = std::fs::metadata(&clip.path)?.len();
    if bytes < MAX_BYTES && clip.recorded.codec == Codec::H264 {
        return Ok((clip.path.clone(), bytes));
    }
    if clip.dur > MAX_SECONDS {
        return Err("Dura demasiado para 20 MB. Recórtalo primero con Recorte rápido.".into());
    }
    let folder = folder();
    clean(&folder);
    // El codificador puede pasarse un poco del bitrate pedido: se baja y se repite.
    let mut last = None;
    for max_mb in [20, 17, 14] {
        let request = Request {
            edit: Edit::fresh(clip.dur, clip.tracks.len()),
            framing: Framing::default(),
            settings: Settings {
                preset: Preset::Light,
                max_mb,
                ..Settings::default()
            },
            name: clip.stem(),
        };
        match helper::render(clip, &[], &request, &folder, progress) {
            Ok(done) => {
                let bytes = std::fs::metadata(&done.path)?.len();
                return Ok((done.path, bytes));
            }
            Err(error) if error.to_string().contains("supera el tamaño") => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| "No se pudo comprimir el clip.".into()))
}
