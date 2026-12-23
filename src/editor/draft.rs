//! La edición de cada clip, guardada sola para seguir otro día. El clip original no cambia:
//! aquí solo van los cortes y los ajustes.
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use super::{
    clip::Clip,
    model::{Edit, Framing, RATIOS, Settings},
    overlay::Overlay,
};
use crate::{mixer_cache::MixerCache, replay::Result};

/// Ediciones que se conservan; las más antiguas se borran.
const KEEP: usize = 100;

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Draft {
    pub edit: Edit,
    pub framing: Framing,
    pub settings: Settings,
    /// Archivos añadidos, en el orden que usa `media`; `true` si solo aportan audio.
    pub sources: Vec<(PathBuf, bool)>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Saved {
    path: PathBuf,
    /// Tamaño y fecha del clip: si cambió, los cortes ya no le corresponden.
    stamp: (u64, u64),
    draft: Draft,
}

fn directory() -> PathBuf {
    MixerCache::path().with_file_name("ediciones")
}

fn file(directory: &Path, clip: &Path) -> PathBuf {
    let key = clip.to_string_lossy().to_lowercase();
    // FNV-1a: estable entre versiones de Rust, a diferencia del hash de la biblioteca.
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    directory.join(format!("{hash:016x}.json"))
}

fn stamp(clip: &Path) -> Result<(u64, u64)> {
    let meta = fs::metadata(clip)?;
    let modified = meta.modified()?.duration_since(UNIX_EPOCH)?;
    Ok((meta.len(), modified.as_millis() as u64))
}

/// Guarda la edición de un clip, o la borra si ya no hay nada que recordar.
pub fn save(clip: &Path, draft: Option<Draft>) -> Result<()> {
    save_in(&directory(), clip, draft)
}

fn save_in(directory: &Path, clip: &Path, draft: Option<Draft>) -> Result<()> {
    let path = file(directory, clip);
    let Some(draft) = draft else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    };
    let saved = Saved {
        path: clip.to_owned(),
        stamp: stamp(clip)?,
        draft,
    };
    fs::create_dir_all(directory)?;
    let new = !path.exists();
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = fs::write(&temporary, serde_json::to_vec(&saved)?)
        .and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written?;
    if new {
        prune(directory);
    }
    Ok(())
}

pub fn load(clip: &Clip) -> Option<Draft> {
    let draft = load_in(&directory(), &clip.path)?;
    fits(&draft, clip).then_some(draft)
}

/// Cómo se eligió mostrar las teclas de un clip en el Editor.
pub fn keys(clip: &Path) -> Overlay {
    load_in(&directory(), clip).map_or_else(Overlay::default, |draft| draft.edit.keys)
}

fn load_in(directory: &Path, clip: &Path) -> Option<Draft> {
    let saved: Saved = serde_json::from_slice(&fs::read(file(directory, clip)).ok()?).ok()?;
    (saved.path == clip && saved.stamp == stamp(clip).ok()?).then_some(saved.draft)
}

/// Un archivo dañado no debe dejar al editor con índices que no existen.
fn fits(draft: &Draft, clip: &Clip) -> bool {
    let edit = &draft.edit;
    let known = |media: Option<usize>| media.is_none_or(|id| id < draft.sources.len());
    let sound = |segs: &[super::model::Seg]| {
        segs.iter().all(|seg| {
            seg.len() > 0.
                && seg.len().is_finite()
                && seg.at.is_finite()
                && seg.at >= -0.001
                && seg.speed > 0.
                && known(seg.media)
        })
    };
    let own = |track: &super::model::Track| track.origin.is_none();
    !edit.video.is_empty()
        && sound(&edit.video)
        && edit
            .tracks
            .iter()
            .all(|t| sound(&t.segs) && known(t.origin.as_ref().map(|origin| origin.media)))
        // Las pistas del clip van primero y las añadidas después.
        && edit.tracks.iter().take_while(|t| own(t)).count() == clip.tracks.len()
        && edit.tracks.iter().filter(|t| own(t)).count() == clip.tracks.len()
        && draft.framing.ratio < RATIOS.len()
}

fn prune(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    files.sort();
    for (_, path) in files.iter().rev().skip(KEEP) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_edicion_vuelve_solo_si_el_clip_es_el_mismo() -> Result<()> {
        let root = std::env::temp_dir().join(format!("cut-ediciones-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let clip = root.join("Clip.mp4");
        fs::write(&clip, b"uno")?;
        let mut edit = Edit::fresh(30., 2);
        edit.video[0].hold = Some(4.);
        edit.markers.push(3.);
        let draft = Draft {
            edit,
            framing: Framing::default(),
            settings: Settings::default(),
            sources: vec![(root.join("musica.mp3"), true)],
        };
        let store = root.join("ediciones");
        save_in(&store, &clip, Some(draft.clone()))?;
        assert_eq!(load_in(&store, &clip), Some(draft.clone()));
        assert_eq!(load_in(&store, &root.join("Otro.mp4")), None);
        fs::write(&clip, b"otro contenido")?;
        assert_eq!(load_in(&store, &clip), None);
        save_in(&store, &clip, Some(draft))?;
        save_in(&store, &clip, None)?;
        // Borrar dos veces no es un error.
        save_in(&store, &clip, None)?;
        assert_eq!(load_in(&store, &clip), None);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
