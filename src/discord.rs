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

/// Si un tramo cabe sin volver a comprimirlo, calculado con lo que pesa el clip entero.
fn light(bytes: u64, whole: f64, piece: f64) -> bool {
    // Con margen: una escena movida pesa más que el promedio.
    bytes as f64 * piece / whole.max(0.1) < MAX_BYTES as f64 * 0.9
}

/// Si el tramo es demasiado largo para que quepa en una copia que se vea bien.
pub fn too_long(clip: &Clip, seconds: f64) -> bool {
    seconds > MAX_SECONDS
        && !(clip.recorded.codec == Codec::H264
            && std::fs::metadata(&clip.path).is_ok_and(|meta| light(meta.len(), clip.dur, seconds)))
}

/// El archivo listo para pegar: el clip entero o solo el tramo de `trimmed`. Lo que ya cabe
/// se copia tal cual, salvo que esté en un códec que Discord no muestra o lleve las teclas
/// encima.
pub fn prepare(
    clip: &Arc<Clip>,
    trimmed: Option<Edit>,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<(PathBuf, u64)> {
    let bytes = std::fs::metadata(&clip.path)?.len();
    let whole = trimmed.is_none();
    let mut edit = trimmed.unwrap_or_else(|| Edit::fresh(clip.dur, clip.tracks.len()));
    edit.keys = draft::keys(&clip.path);
    // Discord no lee las pulsaciones guardadas aparte: hay que dejarlas en la imagen.
    let keys = edit.keys.show == Show::On && !crate::mp4::presses(&clip.path).is_empty();
    let direct = clip.recorded.codec == Codec::H264 && !keys;
    if whole && direct && bytes < MAX_BYTES {
        return Ok((clip.path.clone(), bytes));
    }
    let total = edit.total();
    let folder = folder();
    clean(&folder);
    let mut request = Request {
        edit,
        framing: Framing::default(),
        settings: Settings::default(),
        name: if whole {
            clip.stem()
        } else {
            clip.trimmed_stem()
        },
    };
    if !whole && direct && light(bytes, clip.dur, total) {
        // Sin recomprimir está listo casi al instante.
        if let Ok(done) = helper::render(clip, &[], &request, &folder, progress) {
            let bytes = std::fs::metadata(&done.path)?.len();
            if bytes < MAX_BYTES {
                return Ok((done.path, bytes));
            }
            let _ = std::fs::remove_file(done.path);
        }
    }
    if total > MAX_SECONDS {
        return Err(if whole {
            tr!(
                "Dura demasiado para 20 MB. Recórtalo primero con Recorte rápido.",
                "It's too long for 20 MB. Trim it first with Quick trim."
            )
        } else {
            tr!(
                "El tramo dura demasiado para 20 MB. Elige uno más corto.",
                "The selection is too long for 20 MB. Choose a shorter one."
            )
        }
        .into());
    }
    request.settings = Settings {
        preset: Preset::Light,
        max_mb: (MAX_BYTES / 1_000_000) as u32,
        ..Settings::default()
    };
    let done = helper::render(clip, &[], &request, &folder, progress)?;
    let bytes = std::fs::metadata(&done.path)?.len();
    Ok((done.path, bytes))
}

#[cfg(test)]
mod tests {
    use super::light;

    #[test]
    fn un_tramo_corto_se_copia_sin_recomprimir() {
        // Un minuto a unos 20 Mb/s.
        let (bytes, whole) = (150_000_000, 60.);
        assert!(light(bytes, whole, 5.));
        assert!(!light(bytes, whole, 8.));
        assert!(!light(bytes, whole, whole));
    }
}
