//! Editing model of Cut Editor: what is on the timeline and how it changes.
//! Every fragment has a place on the timeline (`at`) and a piece of the source clip
//! (`start..end`). The space between two fragments of a track is a gap of that track
//! only: closing it slides the rest of THAT track left; the other tracks don't move.

use super::overlay::{Overlay, Show};
use crate::codec::Codec;
use crate::lang::{Label, same, text};

pub const MIN_FRAGMENT: f64 = 0.5;
const SPLIT_MARGIN: f64 = 0.2;
/// Lo más que puede durar una imagen congelada.
pub(super) const MAX_HOLD: f64 = 60.;
pub(super) const EPS: f64 = 0.01;
const HISTORY: usize = 50;
pub const ZOOMS: [f64; 6] = [1., 2., 4., 8., 16., 32.];
/// Velocidades de un fragmento: cuánto del clip pasa por cada segundo del video.
pub const SPEEDS: [(f64, Label); 7] = [
    (0.25, text("0,25×", "0.25×")),
    (0.5, text("0,5×", "0.5×")),
    (0.75, text("0,75×", "0.75×")),
    (1., same("1×")),
    (1.5, text("1,5×", "1.5×")),
    (2., same("2×")),
    (4., same("4×")),
];
pub const FADES: [(f64, Label); 4] = [
    (0., text("Sin efecto", "No effect")),
    (0.5, text("0,5 s", "0.5 s")),
    (1., same("1 s")),
    (2., same("2 s")),
];

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Seg {
    pub at: f64,
    pub start: f64,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<usize>,
    #[serde(default = "normal_speed")]
    pub speed: f64,
    /// Fragmento de audio silenciado, sin tocar el resto de la pista.
    #[serde(default)]
    pub mute: bool,
    /// Instante del clip que se queda quieto en pantalla. El fragmento conserva su propio
    /// `start..end`, así que se corta y se recorta como los demás.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<f64>,
}

/// Luz, contraste y color de todo el video, de -100 a 100.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Tone {
    pub light: i32,
    pub contrast: i32,
    pub color: i32,
}

impl Tone {
    pub fn neutral(&self) -> bool {
        *self == Self::default()
    }
}

pub const TONES: [(Tone, Label); 4] = [
    (tone(0, 0, 0), same("Original")),
    (tone(5, 15, 35), text("Vivo", "Vivid")),
    (tone(-5, 25, -25), text("Cine", "Cinema")),
    (tone(0, 15, -100), text("B/N", "B&W")),
];

const fn tone(light: i32, contrast: i32, color: i32) -> Tone {
    Tone {
        light,
        contrast,
        color,
    }
}

fn normal_speed() -> f64 {
    1.
}

fn yes() -> bool {
    true
}

/// "0,5×".
pub fn speed_label(speed: f64) -> String {
    format!("{}×", decimal((speed * 100.).round() / 100.))
}

impl Seg {
    pub fn whole(dur: f64) -> Self {
        Self {
            at: 0.,
            start: 0.,
            end: dur,
            media: None,
            speed: 1.,
            mute: false,
            hold: None,
        }
    }
    /// How long it lasts on the timeline.
    pub fn len(&self) -> f64 {
        (self.end - self.start) / self.speed
    }
    /// Where it ends on the timeline.
    pub fn until(&self) -> f64 {
        self.at + self.len()
    }
    /// Source time shown at timeline time `t`.
    pub fn source(&self, t: f64) -> f64 {
        self.start + (t - self.at) * self.speed
    }
    /// Instante del clip que se ve en `t`: el mismo siempre si la imagen está congelada.
    pub fn shown(&self, t: f64) -> f64 {
        self.hold.unwrap_or_else(|| self.source(t))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub a: f64,
    pub b: f64,
    /// Índice del primer fragmento después del hueco.
    pub next: usize,
}

impl Gap {
    pub fn len(&self) -> f64 {
        self.b - self.a
    }
}

pub fn gaps(segs: &[Seg]) -> Vec<Gap> {
    segs.iter()
        .enumerate()
        .filter_map(|(next, seg)| {
            let a = next.checked_sub(1).map_or(0., |i| segs[i].until());
            (seg.at - a > EPS).then_some(Gap { a, b: seg.at, next })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct AudioOrigin {
    pub media: usize,
    pub track: usize,
    pub at: f64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Track {
    pub segs: Vec<Seg>,
    pub vol: u16,
    pub on: bool,
    pub fade_in: f64,
    pub fade_out: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<AudioOrigin>,
}

impl Track {
    fn fresh(dur: f64) -> Self {
        Self {
            segs: vec![Seg::whole(dur)],
            vol: 100,
            on: true,
            fade_in: 0.,
            fade_out: 0.,
            origin: None,
        }
    }

    #[cfg(test)]
    pub fn seg_at(&self, t: f64) -> Option<&Seg> {
        self.segs.iter().find(|s| t >= s.at && t < s.until())
    }

    /// Volume of a fragment at timeline time `t`, fades included.
    pub fn gain(&self, seg: &Seg, t: f64) -> f64 {
        if seg.mute {
            return 0.;
        }
        let mut gain = f64::from(self.vol) / 100.;
        if self.fade_in > 0. && t < seg.at + self.fade_in {
            gain *= (t - seg.at) / self.fade_in;
        }
        if self.fade_out > 0. && t > seg.until() - self.fade_out {
            gain *= (seg.until() - t) / self.fade_out;
        }
        gain.max(0.)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Edit {
    pub video: Vec<Seg>,
    pub tracks: Vec<Track>,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Al cambiar la velocidad, las voces conservan su tono.
    #[serde(default = "yes")]
    pub pitch: bool,
    #[serde(default)]
    pub texts: Vec<super::items::Text>,
    #[serde(default)]
    pub zooms: Vec<super::items::Zoom>,
    #[serde(default)]
    pub markers: Vec<f64>,
    #[serde(default)]
    pub tone: Tone,
    /// Las teclas y el mouse, si se grabaron con el clip.
    #[serde(default)]
    pub keys: Overlay,
}

impl Edit {
    pub fn fresh(dur: f64, tracks: usize) -> Self {
        Self {
            video: vec![Seg::whole(dur)],
            tracks: vec![Track::fresh(dur); tracks],
            fade_in: 0.,
            fade_out: 0.,
            pitch: true,
            texts: Vec::new(),
            zooms: Vec::new(),
            markers: Vec::new(),
            tone: Tone::default(),
            keys: Overlay::default(),
        }
    }

    /// Corta el video en `t` y también el audio grabado con ese fragmento.
    pub(super) fn cut_video(&mut self, i: usize, t: f64) {
        let media = self.video[i].media;
        cut_at(&mut self.video, t);
        for track in &mut self.tracks {
            if track.origin.as_ref().map(|o| o.media) == media {
                cut_at(&mut track.segs, t);
            }
        }
    }

    /// Las pistas que suenan en un fragmento y se grabaron junto con su video.
    pub fn sound_of(&self, i: usize) -> Vec<usize> {
        let video = self.video[i];
        self.tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.origin.as_ref().map(|o| o.media) == video.media)
            .filter(|(_, track)| Self::heard(track, &video).next().is_some())
            .map(|(n, _)| n)
            .collect()
    }

    fn heard<'a>(track: &'a Track, video: &Seg) -> impl Iterator<Item = &'a Seg> {
        let (a, b) = (video.at, video.until());
        let inside = move |seg: &&Seg| seg.at < b - EPS && seg.until() > a + EPS;
        track.segs.iter().filter(inside)
    }

    /// La pista está silenciada en ese fragmento.
    pub fn muted(&self, i: usize, track: usize) -> bool {
        Self::heard(&self.tracks[track], &self.video[i]).all(|seg| seg.mute)
    }

    /// Cambia la velocidad de un fragmento de video. Su audio se estira igual y todo lo
    /// que viene después se corre; la música importada se queda en su sitio.
    pub(super) fn set_speed(&mut self, i: usize, speed: f64) {
        let old = self.video[i];
        let (a, b) = (old.at, old.until());
        self.video[i].speed = speed;
        let k = old.speed / speed;
        let delta = self.video[i].until() - b;
        for seg in &mut self.video[i + 1..] {
            seg.at += delta;
        }
        let media: Vec<_> = self.video.iter().map(|seg| seg.media).collect();
        for track in &mut self.tracks {
            let from = track.origin.as_ref().map(|o| o.media);
            if !media.contains(&from) {
                continue;
            }
            let own = from == old.media;
            if own {
                cut_at(&mut track.segs, a);
                cut_at(&mut track.segs, b);
            }
            for seg in &mut track.segs {
                if seg.at >= b - EPS {
                    seg.at += delta;
                } else if own && seg.at >= a - EPS {
                    seg.at = a + (seg.at - a) * k;
                    let next = seg.speed / k;
                    // Sin restos de redondeo: volver a 1× es exactamente 1×.
                    seg.speed = SPEEDS
                        .iter()
                        .map(|s| s.0)
                        .find(|s| (s - next).abs() < 1e-6)
                        .unwrap_or(next);
                }
            }
        }
        self.retime(|t| {
            if t < a {
                t
            } else if t < b {
                a + (t - a) * k
            } else {
                t + delta
            }
        });
    }

    fn set_muted(&mut self, i: usize, track: usize, mute: bool) {
        let (a, b) = (self.video[i].at, self.video[i].until());
        let segs = &mut self.tracks[track].segs;
        cut_at(segs, a);
        cut_at(segs, b);
        for seg in segs {
            if seg.at >= a - EPS && seg.until() <= b + EPS {
                seg.mute = mute;
            }
        }
    }

    pub fn segs(&self, lane: Lane) -> &[Seg] {
        match lane {
            Lane::Video => &self.video,
            Lane::Audio(i) => &self.tracks[i].segs,
        }
    }

    fn segs_mut(&mut self, lane: Lane) -> &mut Vec<Seg> {
        match lane {
            Lane::Video => &mut self.video,
            Lane::Audio(i) => &mut self.tracks[i].segs,
        }
    }

    /// La exportación conserva los huecos desde el inicio de la línea de tiempo.
    pub fn span(&self) -> (f64, f64) {
        (0., self.video.last().map_or(0., Seg::until))
    }

    pub fn total(&self) -> f64 {
        let (a, b) = self.span();
        b - a
    }

    /// How black the picture is at `t` because of the video fades (0 to 1).
    pub fn black_at(&self, t: f64) -> f64 {
        let a = self.video[0].at;
        let b = self.span().1;
        let mut black: f64 = 0.;
        if self.fade_in > 0. && t < a + self.fade_in {
            black = 1. - (t - a) / self.fade_in;
        }
        if self.fade_out > 0. && t > b - self.fade_out {
            black = black.max((t - (b - self.fade_out)) / self.fade_out);
        }
        black.clamp(0., 1.)
    }

    pub fn video_at(&self, t: f64) -> Option<usize> {
        self.video.iter().position(|g| t >= g.at && t < g.until())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    Video,
    Audio(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sel {
    /// Nada: el panel muestra el proyecto.
    None,
    Fragment(Lane, usize),
    Gap(Lane, usize),
    Text(usize),
    Zoom(usize),
}

impl Sel {
    pub fn lane(self) -> Lane {
        match self {
            Sel::Fragment(lane, _) | Sel::Gap(lane, _) => lane,
            Sel::None | Sel::Text(_) | Sel::Zoom(_) => Lane::Video,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize)]
pub enum Side {
    In,
    Out,
}

/// The open clip: its edit, the undo history, the selection and the playhead.
#[derive(Clone)]
pub struct Doc {
    pub dur: f64,
    pub fps: f64,
    pub names: Vec<String>,
    durations: std::collections::HashMap<usize, f64>,
    pub edit: Edit,
    clean: Edit,
    hist: Vec<Edit>,
    fut: Vec<Edit>,
    pub sel: Sel,
    pub t: f64,
    pub snap: bool,
    pub zoom: f64,
}

impl Doc {
    pub fn new(dur: f64, fps: f64, names: Vec<String>) -> Self {
        let edit = Edit::fresh(dur, names.len());
        Self {
            dur,
            fps,
            names,
            durations: Default::default(),
            clean: edit.clone(),
            edit,
            hist: Vec::new(),
            fut: Vec::new(),
            sel: Sel::Fragment(Lane::Video, 0),
            t: 0.,
            snap: true,
            zoom: 1.,
        }
    }

    pub fn lanes(&self) -> impl Iterator<Item = Lane> + use<> {
        std::iter::once(Lane::Video).chain((0..self.edit.tracks.len()).map(Lane::Audio))
    }

    pub fn lane_name(&self, lane: Lane) -> &str {
        match lane {
            Lane::Video => "Video",
            Lane::Audio(i) => self.edit.tracks[i]
                .origin
                .as_ref()
                .map_or_else(|| self.names[i].as_str(), |origin| origin.name.as_str()),
        }
    }

    /// Dónde termina lo último que hay en la línea de tiempo.
    pub fn duration(&self) -> f64 {
        self.edit
            .tracks
            .iter()
            .filter_map(|track| track.segs.last())
            .fold(self.edit.span().1, |end, seg| end.max(seg.until()))
    }

    /// Lo que abarca la línea de tiempo, con un poco de sitio libre al final.
    pub fn extent(&self) -> f64 {
        self.duration() * 1.04 + 0.6
    }

    pub(super) fn source_duration(&self, media: Option<usize>) -> f64 {
        media
            .and_then(|id| self.durations.get(&id).copied())
            .unwrap_or(self.dur)
    }

    pub fn import(&mut self, media: usize, dur: f64, video: bool, tracks: Vec<(usize, String)>) {
        self.durations.insert(media, dur);
        let at = if video { self.edit.span().1 } else { self.t };
        let segment = Seg {
            at,
            media: Some(media),
            ..Seg::whole(dur)
        };
        self.change(|edit| {
            if video {
                edit.video.push(segment);
            }
            edit.tracks
                .extend(tracks.into_iter().map(|(track, name)| Track {
                    segs: vec![Seg {
                        media: None,
                        ..segment
                    }],
                    origin: Some(AudioOrigin {
                        media,
                        track,
                        at,
                        name,
                    }),
                    ..Track::fresh(dur)
                }));
        });
        self.sel = if video {
            Sel::Fragment(Lane::Video, self.edit.video.len() - 1)
        } else {
            Sel::Fragment(Lane::Audio(self.edit.tracks.len() - 1), 0)
        };
        self.t = at;
    }

    /// Vuelve a una edición guardada; los archivos añadidos van con su duración.
    pub fn restore(&mut self, edit: Edit, durations: impl Iterator<Item = f64>) {
        self.durations = durations.enumerate().collect();
        self.edit = edit;
        self.hist.clear();
        self.fut.clear();
        self.sel = Sel::None;
        self.t = 0.;
    }

    fn fresh(&self) -> Edit {
        Edit::fresh(self.dur, self.names.len())
    }

    /// Sin ningún cambio sobre el clip.
    pub fn untouched(&self) -> bool {
        self.edit == self.fresh()
    }

    /// Quita todos los cambios; se puede deshacer.
    pub fn start_over(&mut self) {
        let fresh = self.fresh();
        self.change(|edit| *edit = fresh);
        self.sel = Sel::None;
        self.t = 0.;
    }

    pub fn frame(&self) -> f64 {
        1. / self.fps
    }

    // ---------- changes not exported yet ----------

    pub fn dirty(&self) -> bool {
        // Los marcadores no salen en el video. Nombrarlo todo obliga a decidir aquí qué
        // pasa con cada campo nuevo.
        let Edit {
            video,
            tracks,
            fade_in,
            fade_out,
            pitch,
            texts,
            zooms,
            markers: _,
            tone,
            keys,
        } = &self.edit;
        let clean = &self.clean;
        *video != clean.video
            || *tracks != clean.tracks
            || (*fade_in, *fade_out) != (clean.fade_in, clean.fade_out)
            || *pitch != clean.pitch
            || *texts != clean.texts
            || *zooms != clean.zooms
            || *tone != clean.tone
            || *keys != clean.keys
    }

    pub fn mark_exported(&mut self, edit: &Edit) {
        self.clean = edit.clone();
    }

    /// Up to four lines for "Cambios sin exportar".
    pub fn changes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let holes = gaps(&self.edit.video).len();
        let fragments = self.edit.video.len();
        let a = self.edit.video[0].at;
        let b = self.edit.span().1;
        for (n, one, many) in [
            (
                self.edit.texts.len(),
                tr!("texto", "text"),
                tr!("textos", "texts"),
            ),
            (self.edit.zooms.len(), "zoom", "zooms"),
        ] {
            if n > 0 {
                out.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        }
        let changed = self.edit.video.iter().filter(|seg| seg.speed != 1.).count();
        match changed {
            0 => {}
            1 => out.push(
                tr!(
                    "Velocidad cambiada en 1 fragmento",
                    "Speed changed in 1 segment"
                )
                .into(),
            ),
            n => out.push(trf!(
                "Velocidad cambiada en {n} fragmentos",
                "Speed changed in {n} segments"
            )),
        }
        if !self.edit.tone.neutral() {
            out.push(tr!("Color ajustado", "Color adjusted").into());
        }
        if self.edit.keys != Overlay::default() {
            out.push(if self.edit.keys.show == Show::On {
                tr!("Teclado y mouse ajustados", "Keyboard and mouse adjusted").into()
            } else {
                tr!("Teclado y mouse ocultos", "Keyboard and mouse hidden").into()
            });
        }
        if fragments > 1 {
            out.push(trf!(
                "Video cortado en {fragments} fragmentos{}",
                "Video cut into {fragments} segments{}",
                match holes {
                    0 => String::new(),
                    1 => tr!(" (1 hueco)", " (1 gap)").into(),
                    n => trf!(" ({n} huecos)", " ({n} gaps)"),
                }
            ));
        } else if a > EPS || self.edit.video[0].end < self.dur - EPS {
            out.push(trf!(
                "Video recortado a {}",
                "Video trimmed to {}",
                short(b - a)
            ));
        }
        for (i, track) in self.edit.tracks.iter().enumerate() {
            let name = self.lane_name(Lane::Audio(i));
            let mut bits = Vec::new();
            if track.origin.is_some() && self.clean.tracks.get(i) != Some(track) {
                bits.push(tr!("audio importado", "imported audio").into());
            }
            if !track.on {
                bits.push(tr!("silenciada", "muted").to_string());
            } else {
                if track.vol != 100 {
                    bits.push(trf!("volumen {}%", "volume {}%", track.vol));
                }
                if track.segs.len() > 1 {
                    bits.push(trf!("{} fragmentos", "{} segments", track.segs.len()));
                }
                if track.fade_in > 0. || track.fade_out > 0. {
                    bits.push(tr!("volumen suave", "smooth volume").into());
                }
            }
            if !bits.is_empty() {
                out.push(format!("{name}: {}", bits.join(", ")));
            }
        }
        out.truncate(4);
        out
    }

    // ---------- history ----------

    /// Remember the current edit before a change made in several steps (a drag).
    pub fn checkpoint(&mut self) {
        self.hist.push(self.edit.clone());
        if self.hist.len() > HISTORY {
            self.hist.remove(0);
        }
        self.fut.clear();
    }

    /// Forget the last checkpoint if nothing changed since.
    #[cfg(test)]
    pub fn settle(&mut self) {
        if self.hist.last() == Some(&self.edit) {
            self.hist.pop();
        }
    }

    pub fn change(&mut self, f: impl FnOnce(&mut Edit)) {
        let mut next = self.edit.clone();
        f(&mut next);
        if self.edit != next {
            self.checkpoint();
            self.edit = next;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.hist.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.fut.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.hist.pop() {
            self.fut.push(std::mem::replace(&mut self.edit, prev));
            self.clamp_selection();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.fut.pop() {
            self.hist.push(std::mem::replace(&mut self.edit, next));
            self.clamp_selection();
        }
    }

    fn clamp_selection(&mut self) {
        match self.sel {
            Sel::None => return,
            Sel::Text(i) if i < self.edit.texts.len() => return,
            Sel::Zoom(i) if i < self.edit.zooms.len() => return,
            Sel::Text(_) | Sel::Zoom(_) => {
                self.sel = Sel::None;
                return;
            }
            _ => {}
        }
        let lane = self.sel.lane();
        if matches!(lane, Lane::Audio(i) if i >= self.edit.tracks.len()) {
            self.sel = Sel::Fragment(Lane::Video, 0);
            return;
        }
        let segs = self.edit.segs(lane);
        self.sel = match self.sel {
            Sel::Gap(_, i) => match gaps(segs).len() {
                0 => Sel::Fragment(lane, 0),
                n => Sel::Gap(lane, i.min(n - 1)),
            },
            Sel::Fragment(_, i) => Sel::Fragment(lane, i.min(segs.len().saturating_sub(1))),
            other => other,
        };
    }

    // ---------- speed ----------

    pub fn set_speed(&mut self, i: usize, speed: f64) {
        let Some(old) = self.edit.video.get(i).copied() else {
            return;
        };
        if old.speed == speed || old.hold.is_some() {
            return;
        }
        self.change(|edit| edit.set_speed(i, speed));
        // El cabezal sigue sobre la misma imagen.
        let new = self.edit.video[i];
        if self.t >= old.until() {
            self.t += new.until() - old.until();
        } else if self.t > old.at {
            self.t = new.at + (self.t - old.at) * old.speed / speed;
        }
        self.clamp_selection();
    }

    pub fn set_muted(&mut self, i: usize, track: usize, mute: bool) {
        if i < self.edit.video.len() && track < self.edit.tracks.len() {
            self.change(|edit| edit.set_muted(i, track, mute));
        }
    }

    // ---------- cuts ----------

    fn edges(&self, except: Option<(Lane, usize)>) -> Vec<f64> {
        let mut out = vec![0., self.t];
        out.extend(&self.edit.markers);
        // Lo que se está arrastrando no se pega a sí mismo.
        for (i, text) in self.edit.texts.iter().enumerate() {
            if self.sel != Sel::Text(i) {
                out.extend([text.at, text.until()]);
            }
        }
        for (i, zoom) in self.edit.zooms.iter().enumerate() {
            if self.sel != Sel::Zoom(i) {
                out.extend([zoom.at, zoom.until()]);
            }
        }
        for lane in self.lanes() {
            for (i, seg) in self.edit.segs(lane).iter().enumerate() {
                if except != Some((lane, i)) {
                    out.extend([seg.at, seg.until()]);
                }
            }
        }
        out
    }

    /// The magnet: (time, edge it stuck to).
    pub fn snap_to(&self, v: f64, except: Option<(Lane, usize)>) -> (f64, Option<f64>) {
        if !self.snap {
            return (v, None);
        }
        let tolerance = self.extent() / self.zoom * 0.008;
        let best = self
            .edges(except)
            .into_iter()
            .filter(|edge| (edge - v).abs() < tolerance)
            .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()));
        (best.unwrap_or(v), best)
    }

    fn split(segs: &[Seg], t: f64) -> Option<(Vec<Seg>, usize)> {
        let i = segs
            .iter()
            .position(|g| t > g.at + SPLIT_MARGIN && t < g.until() - SPLIT_MARGIN)?;
        let g = segs[i];
        let source = g.source(t);
        let mut next = segs.to_vec();
        next.splice(
            i..=i,
            [
                Seg { end: source, ..g },
                Seg {
                    at: t,
                    start: source,
                    ..g
                },
            ],
        );
        Some((next, i + 1))
    }

    /// Cut one lane at `t`; the new fragment stays selected.
    pub fn split_at(&mut self, lane: Lane, t: f64) -> bool {
        let Some((segs, i)) = Self::split(self.edit.segs(lane), t) else {
            return false;
        };
        self.change(|edit| *edit.segs_mut(lane) = segs);
        self.sel = Sel::Fragment(lane, i);
        true
    }

    pub fn split_all(&mut self, t: f64) {
        let lanes: Vec<_> = self.lanes().collect();
        self.change(|edit| {
            for lane in lanes {
                if let Some((segs, _)) = Self::split(edit.segs(lane), t) {
                    *edit.segs_mut(lane) = segs;
                }
            }
        });
    }

    pub fn close_gap(&mut self, lane: Lane, i: usize) {
        let Some(gap) = gaps(self.edit.segs(lane)).get(i).copied() else {
            return;
        };
        self.change(|edit| shift_after(edit.segs_mut(lane), gap));
        self.sel = Sel::Fragment(lane, gap.next);
    }

    pub fn close_all_gaps(&mut self, lane: Lane) {
        let found = gaps(self.edit.segs(lane));
        if found.is_empty() {
            return;
        }
        self.change(|edit| {
            for gap in found.into_iter().rev() {
                shift_after(edit.segs_mut(lane), gap);
            }
        });
        self.sel = Sel::Fragment(lane, 0);
    }

    /// The last video fragment can't be removed.
    pub fn cant_remove(&self) -> bool {
        match self.sel {
            Sel::None => true,
            Sel::Fragment(Lane::Video, _) => self.edit.video.len() <= 1,
            _ => false,
        }
    }

    /// "Quitar" / "Cerrar hueco" on the selection.
    pub fn remove_selected(&mut self) {
        let (lane, i) = match self.sel {
            Sel::None => return,
            Sel::Text(i) | Sel::Zoom(i) => {
                let text = matches!(self.sel, Sel::Text(_));
                self.change(|edit| {
                    if text && i < edit.texts.len() {
                        edit.texts.remove(i);
                    } else if !text && i < edit.zooms.len() {
                        edit.zooms.remove(i);
                    }
                });
                self.sel = Sel::None;
                return;
            }
            Sel::Gap(lane, i) => return self.close_gap(lane, i),
            Sel::Fragment(lane, i) => (lane, i),
        };
        if self.cant_remove() || i >= self.edit.segs(lane).len() {
            return;
        }
        if lane == Lane::Video {
            return self.remove_video(i);
        }
        self.change(|edit| {
            edit.segs_mut(lane).remove(i);
        });
        let left = self.edit.segs(lane).len();
        self.sel = if left == 0 {
            Sel::Fragment(Lane::Video, 0)
        } else {
            Sel::Fragment(lane, i.min(left - 1))
        };
    }

    /// Move one edge of a fragment (no history: see `checkpoint`). Returns the edge it
    /// stuck to, if any.
    pub fn set_edge(&mut self, lane: Lane, i: usize, side: Side, v: f64) -> Option<f64> {
        let segs = self.edit.segs(lane);
        let g = *segs.get(i)?;
        let (v, hit) = self.snap_to(v, Some((lane, i)));
        let next = match side {
            Side::In => {
                let low =
                    if i > 0 { segs[i - 1].until() } else { 0. }.max(g.at - g.start / g.speed);
                let v = v.min(g.until() - MIN_FRAGMENT).max(low);
                Seg {
                    at: v,
                    start: g.source(v),
                    ..g
                }
            }
            Side::Out => {
                let media = match lane {
                    Lane::Video => g.media,
                    Lane::Audio(i) => self.edit.tracks[i]
                        .origin
                        .as_ref()
                        .map(|origin| origin.media),
                };
                let limit = if media.is_some() || self.edit.video.iter().any(|s| s.speed != 1.) {
                    f64::INFINITY
                } else {
                    self.dur
                };
                let next = segs.get(i + 1).map_or(limit, |n| n.at);
                let source = match g.hold {
                    Some(_) => MAX_HOLD,
                    None => self.source_duration(media),
                };
                let high = next.min(g.at + (source - g.start) / g.speed);
                let v = v.max(g.at + MIN_FRAGMENT).min(high);
                Seg {
                    end: g.source(v),
                    ..g
                }
            }
        };
        self.edit.segs_mut(lane)[i] = next;
        hit
    }

    /// One whole edge change as a single undo step (I, O, "Marcar", arrow keys).
    pub fn mark_edge(&mut self, lane: Lane, i: usize, side: Side, v: f64) {
        let mut next = self.clone();
        if lane == Lane::Video {
            next.trim(&self.edit, i, side, v);
        } else {
            next.set_edge(lane, i, side, v);
        }
        let edit = next.edit;
        let start = (lane == Lane::Video && side == Side::In).then(|| self.edit.video[i].at);
        self.change(|current| *current = edit);
        if let Some(start) = start {
            self.t = start;
        }
    }

    pub fn reset_lane(&mut self, lane: Lane) {
        let segments = match lane {
            Lane::Video => {
                let mut segments = Vec::new();
                let mut at = 0.;
                for media in self.edit.video.iter().map(|segment| segment.media) {
                    if segments.iter().any(|segment: &Seg| segment.media == media) {
                        continue;
                    }
                    let segment = Seg {
                        at,
                        media,
                        ..Seg::whole(self.source_duration(media))
                    };
                    at = segment.until();
                    segments.push(segment);
                }
                segments
            }
            Lane::Audio(i) => {
                let origin = self.edit.tracks[i].origin.as_ref();
                let dur = self.source_duration(origin.map(|o| o.media));
                vec![Seg {
                    at: origin.map_or(0., |o| o.at),
                    ..Seg::whole(dur)
                }]
            }
        };
        self.change(|edit| {
            // Los recortes del video también cortan su audio: vuelven juntos.
            if lane == Lane::Video {
                for track in &mut edit.tracks {
                    let media = track.origin.as_ref().map(|origin| origin.media);
                    if let Some(whole) = segments.iter().find(|segment| segment.media == media) {
                        track.segs = vec![Seg {
                            media: None,
                            ..*whole
                        }];
                    }
                }
            }
            *edit.segs_mut(lane) = segments;
        });
        self.sel = Sel::Fragment(lane, 0);
    }

    /// "Igualar al video".
    pub fn match_video(&mut self, track: usize) {
        let media = self.edit.tracks[track]
            .origin
            .as_ref()
            .map(|origin| origin.media);
        if !self.edit.video.iter().any(|segment| segment.media == media) {
            return;
        }
        self.change(|edit| {
            edit.tracks[track].segs = edit
                .video
                .iter()
                .filter(|segment| segment.media == media && segment.hold.is_none())
                .map(|segment| Seg {
                    media: None,
                    ..*segment
                })
                .collect();
        });
        self.clamp_selection();
    }

    // ---------- playhead and markers ----------

    pub fn step(&mut self, dt: f64) {
        self.t = (self.t + dt).clamp(0., self.duration());
    }

    pub fn toggle_marker(&mut self) {
        let t = self.t;
        self.change(|edit| {
            if let Some(i) = edit.markers.iter().position(|m| (m - t).abs() < 0.25) {
                edit.markers.remove(i);
            } else {
                edit.markers.push(t);
                edit.markers.sort_by(f64::total_cmp);
            }
        });
    }

    pub fn jump_marker(&mut self, forward: bool) -> bool {
        let found = if forward {
            self.edit
                .markers
                .iter()
                .copied()
                .find(|m| *m > self.t + 0.05)
        } else {
            self.edit
                .markers
                .iter()
                .copied()
                .rev()
                .find(|m| *m < self.t - 0.05)
        };
        if let Some(m) = found {
            self.t = m;
        }
        found.is_some()
    }

    pub fn zoom_step(&mut self, closer: bool) {
        self.zoom = stepped(&ZOOMS, self.zoom, closer);
    }
}

fn stepped(list: &[f64], now: f64, closer: bool) -> f64 {
    let i = list.iter().position(|z| *z == now).unwrap_or(0);
    list[if closer {
        (i + 1).min(list.len() - 1)
    } else {
        i.saturating_sub(1)
    }]
}

/// Corta la pista en `t` si cae dentro de un fragmento, sin mover nada.
pub(super) fn cut_at(segs: &mut Vec<Seg>, t: f64) {
    if let Some(i) = segs
        .iter()
        .position(|g| t > g.at + EPS && t < g.until() - EPS)
    {
        let g = segs[i];
        let source = g.source(t);
        segs[i].end = source;
        segs.insert(
            i + 1,
            Seg {
                at: t,
                start: source,
                ..g
            },
        );
    }
}

fn shift_after(segs: &mut [Seg], gap: Gap) {
    for seg in &mut segs[gap.next..] {
        seg.at -= gap.len();
    }
}

// ---------- aspect ratio ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Fit {
    Crop,
    Whole,
    /// Deforma la imagen completa hasta llenar la proporción, sin recortar ni franjas.
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Bars {
    Black,
    Blur,
}

pub struct RatioInfo {
    pub key: &'static str,
    pub w: u32,
    pub h: u32,
    pub name: Label,
    pub usage: Label,
}

const fn ratio(key: &'static str, w: u32, h: u32, name: Label, usage: Label) -> RatioInfo {
    RatioInfo {
        key,
        w,
        h,
        name,
        usage,
    }
}

/// Index 0 is the original shape of the clip (Cut records 16:9).
pub const RATIOS: [RatioInfo; 7] = [
    ratio(
        "16:9",
        16,
        9,
        text("Panorámico", "Widescreen"),
        text(
            "Original de Cut. YouTube, Discord, Twitch.",
            "Cut's original. YouTube, Discord, Twitch.",
        ),
    ),
    ratio(
        "9:16",
        9,
        16,
        same("Vertical"),
        text(
            "TikTok, Reels y YouTube Shorts.",
            "TikTok, Reels, and YouTube Shorts.",
        ),
    ),
    ratio(
        "1:1",
        1,
        1,
        text("Cuadrado", "Square"),
        text("Publicaciones de Instagram y X.", "Instagram and X posts."),
    ),
    ratio(
        "4:5",
        4,
        5,
        same("Feed"),
        text(
            "Instagram y Facebook en el celular.",
            "Instagram and Facebook on mobile.",
        ),
    ),
    ratio(
        "4:3",
        4,
        3,
        text("Clásico", "Classic"),
        text(
            "Monitores antiguos y juegos retro.",
            "Old monitors and retro games.",
        ),
    ),
    ratio(
        "2:3",
        2,
        3,
        text("Vertical alto", "Tall vertical"),
        same("Pinterest."),
    ),
    ratio(
        "21:9",
        21,
        9,
        text("Cine", "Cinema"),
        text("Ultrawide, aspecto de película.", "Ultrawide, movie look."),
    ),
];
pub const CROP_ZOOMS: [f64; 4] = [1., 1.25, 1.5, 2.];

/// How the picture is framed in the output.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Framing {
    pub ratio: usize,
    pub fit: Fit,
    pub bars: Bars,
    pub zoom: f64,
    pub pan: (f64, f64),
}

impl Default for Framing {
    fn default() -> Self {
        Self {
            ratio: 0,
            fit: Fit::Crop,
            bars: Bars::Blur,
            zoom: 1.,
            pan: (0.5, 0.5),
        }
    }
}

impl Framing {
    pub fn changed(&self) -> bool {
        self.ratio != 0
    }

    pub fn aspect(&self, source: (u32, u32)) -> f64 {
        if self.changed() {
            let r = &RATIOS[self.ratio];
            f64::from(r.w) / f64::from(r.h)
        } else {
            f64::from(source.0) / f64::from(source.1)
        }
    }

    pub fn pick(&mut self, ratio: usize) {
        self.ratio = ratio;
        self.pan = (0.5, 0.5);
        self.zoom = 1.;
    }

    /// Crop frame inside the source, as fractions: (x, y, width, height).
    pub fn crop_box(&self, source: (u32, u32)) -> (f64, f64, f64, f64) {
        let target = self.aspect(source);
        let from = f64::from(source.0) / f64::from(source.1);
        let (mut w, mut h) = if target < from {
            (target / from, 1.)
        } else {
            (1., from / target)
        };
        w /= self.zoom;
        h /= self.zoom;
        ((1. - w) * self.pan.0, (1. - h) * self.pan.1, w, h)
    }

    /// Drag the crop frame by a fraction of the source picture.
    #[cfg(test)]
    pub fn drag(&mut self, start: (f64, f64), dx: f64, dy: f64, source: (u32, u32)) {
        let (_, _, w, h) = self.crop_box(source);
        let axis = |pan: f64, d: f64, size: f64| {
            if size < 1. {
                (pan + d / (1. - size)).clamp(0., 1.)
            } else {
                0.5
            }
        };
        self.pan = (axis(start.0, dx, w), axis(start.1, dy, h));
    }

    #[cfg(test)]
    pub fn zoom_step(&mut self, closer: bool) {
        self.zoom = stepped(&CROP_ZOOMS, self.zoom, closer);
    }

    /// Output size for a short side of `short` pixels.
    pub fn dims(&self, short: u32, source: (u32, u32)) -> (u32, u32) {
        let even = |v: f64| ((v / 2.).round() as u32 * 2).max(2);
        let r = self.aspect(source);
        let short = f64::from(short);
        if r >= 1. {
            (even(short * r), even(short))
        } else {
            (even(short), even(short / r))
        }
    }
}

// ---------- export settings ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Preset {
    Original,
    Light,
    Social,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum AudioOut {
    Mix,
    PerSource,
}

pub const MAX_MB: [u32; 4] = [20, 25, 50, 100];
pub const RES: [u32; 2] = [1080, 720];
pub const FPS: [u32; 2] = [60, 30];
pub const BITRATES: [u32; 3] = [25, 15, 10];
/// Lo que ocupan la pista de audio y el índice del archivo en "Liviano", en Mb/s.
const LIGHT_AUDIO: f64 = 0.14;

/// The clip as it was recorded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recorded {
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub mbps: f64,
    pub codec: Codec,
}

impl Recorded {
    /// Lo que hace falta para conservar el detalle del clip al pasarlo a H.264, que es
    /// como se exporta todo lo que se vuelve a codificar.
    pub fn as_h264(self) -> Self {
        Self {
            mbps: (self.mbps * 100. / f64::from(self.codec.percent())).round(),
            codec: Codec::H264,
            ..self
        }
    }

    pub fn short(&self) -> u32 {
        self.w.min(self.h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Settings {
    pub preset: Preset,
    /// 0 is "Original" in the three.
    pub res: u32,
    pub fps: u32,
    pub br: u32,
    pub audio: AudioOut,
    pub max_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: Preset::Original,
            res: 0,
            fps: 0,
            br: 0,
            audio: AudioOut::Mix,
            max_mb: 20,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effective {
    /// Short side of the picture.
    pub h: u32,
    pub fps: u32,
    pub br: f64,
    pub mb: f64,
    pub low: bool,
}

impl Settings {
    pub fn pick_preset(&mut self, preset: Preset, framing: &mut Framing, clip: Recorded) {
        self.preset = preset;
        (self.res, self.fps, self.br) = (0, 0, 0);
        match preset {
            Preset::Original => framing.pick(0),
            Preset::Social => {
                framing.pick(1);
                framing.fit = Fit::Crop;
                self.res = if clip.short() > 1080 { 1080 } else { 0 };
                self.fps = if clip.fps > 60 { 60 } else { 0 };
                self.br = 15;
            }
            Preset::Light | Preset::Custom => {}
        }
    }

    /// Whether the whole video has to be encoded again.
    pub fn reencode(&self, framing: &Framing) -> bool {
        self.preset == Preset::Light
            || self.res != 0
            || self.fps != 0
            || self.br != 0
            || framing.changed()
    }

    /// What the export will really use ("Liviano" picks quality from the size limit).
    pub fn effective(&self, clip: Recorded, total: f64) -> Effective {
        let total = total.max(0.5);
        let short = clip.short();
        if self.preset == Preset::Light {
            let max = f64::from(self.max_mb);
            // Más de lo que tiene el clip solo agranda el archivo.
            let br = (max * 8. * 0.97 / total - LIGHT_AUDIO)
                .min(clip.mbps)
                .max(0.3);
            // Es el máximo que se intenta: al exportar se mide el clip y, si es muy movido
            // para lo que entra, se baja.
            let (h, fps) = match br {
                10.0.. => (1440, 60),
                0.9.. => (1080, 60),
                0.6.. => (720, 60),
                _ => (720, 30),
            };
            return Effective {
                h: short.min(h),
                fps: clip.fps.min(fps),
                br: (br * 10.).round() / 10.,
                mb: ((br + LIGHT_AUDIO) * total / 8.).min(max),
                low: br < 1.,
            };
        }
        let br = if self.br == 0 {
            clip.mbps
        } else {
            f64::from(self.br)
        };
        Effective {
            h: if self.res == 0 { short } else { self.res },
            fps: if self.fps == 0 { clip.fps } else { self.fps },
            br,
            mb: br * total / 8.,
            low: false,
        }
    }
}

// ---------- text ----------

pub fn clock(t: f64) -> String {
    let hundredths = (t.max(0.) * 100. + 1e-6).floor() as u64;
    format!(
        "{:02}:{:02}.{:02}",
        hundredths / 6000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

/// "41,7 s" or "2 min 5 s".
pub fn short(t: f64) -> String {
    if t >= 59.95 {
        let s = t.round() as u64;
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} s", decimal((t * 10.).round() / 10.))
    }
}

/// A number without trailing zeros and with the decimal separator of the language.
pub fn decimal(v: f64) -> String {
    crate::lang::decimal(format!("{v}"))
}

pub fn size_text(mb: f64) -> String {
    if mb >= 1000. {
        crate::lang::decimal(format!("≈ {:.1} GB", mb / 1000.))
    } else {
        format!("≈ {} MB", mb.round() as u64)
    }
}

/// "1:05.5" or "42" typed in the time field.
pub fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let (minutes, seconds) = match text.split_once(':') {
        Some((m, s)) => (Some(m), s),
        None => (None, text.as_str()),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let valid = match seconds.split_once('.') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(seconds),
    };
    if !valid || minutes.is_some_and(|m| !digits(m)) {
        return None;
    }
    let minutes: f64 = minutes.map_or(Ok(0.), str::parse).ok()?;
    Some(minutes * 60. + seconds.parse::<f64>().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Doc {
        Doc::new(
            120.,
            120.,
            vec!["Juego".into(), "Discord".into(), "Micrófono".into()],
        )
    }
    fn seg(at: f64, start: f64, end: f64) -> Seg {
        Seg {
            at,
            start,
            end,
            ..Seg::whole(0.)
        }
    }

    #[test]
    fn la_camara_lenta_estira_video_y_audio_y_corre_lo_que_sigue() {
        let mut d = doc();
        d.split_all(40.);
        d.split_all(50.);
        d.t = 45.;
        let music = Track {
            origin: Some(AudioOrigin {
                media: 7,
                track: 0,
                at: 0.,
                name: "Música".into(),
            }),
            ..Track::fresh(120.)
        };
        d.edit.tracks.push(music.clone());
        let before = d.edit.clone();
        d.set_speed(1, 0.5);
        // 10 s del clip duran 20 s y el cabezal sigue en la misma imagen.
        near(d.edit.video[1].until(), 60.);
        near(d.edit.video[2].at, 60.);
        near(d.edit.total(), 130.);
        near(d.t, 50.);
        near(d.edit.video[1].source(50.), 45.);
        for track in &d.edit.tracks[..3] {
            for t in [10., 41., 59., 61., 129.] {
                let video = d.edit.video[d.edit.video_at(t).unwrap()].source(t);
                near(track.seg_at(t).unwrap().source(t), video);
            }
        }
        assert_eq!(d.edit.tracks[3], music);
        // De 0,5× a 1,5× y de vuelta queda exactamente como estaba.
        d.set_speed(1, 1.5);
        near(d.edit.video[1].len(), 10. / 1.5);
        d.set_speed(1, 1.);
        assert!(
            d.edit
                .tracks
                .iter()
                .flat_map(|t| &t.segs)
                .all(|s| s.speed == 1.)
        );
        near(d.edit.total(), before.total());
        for _ in 0..3 {
            d.undo();
        }
        assert_eq!(d.edit, before);
    }

    #[test]
    fn el_audio_sin_cortar_se_parte_en_los_bordes_del_tramo() {
        let mut d = doc();
        d.split_at(Lane::Video, 40.);
        d.split_at(Lane::Video, 50.);
        assert_eq!(d.edit.tracks[0].segs.len(), 1);
        d.set_speed(1, 2.);
        assert_eq!(d.edit.tracks[0].segs.len(), 3);
        near(d.edit.tracks[0].segs[2].at, 45.);
        near(d.edit.tracks[0].segs[2].source(45.), 50.);
        assert!(!d.edit.muted(1, 0));
        d.set_muted(1, 0, true);
        assert!(d.edit.muted(1, 0) && !d.edit.muted(0, 0) && !d.edit.muted(2, 0));
        // Las demás pistas siguen sonando en ese tramo.
        assert!(!d.edit.muted(1, 1));
        let track = &d.edit.tracks[0];
        assert_eq!(track.gain(&track.segs[1], 42.), 0.);
        assert_eq!(track.gain(&track.segs[0], 10.), 1.);
        d.set_muted(1, 0, false);
        assert!(!d.edit.muted(1, 0));
        assert_eq!(d.changes()[0], "Velocidad cambiada en 1 fragmento");
    }

    #[test]
    fn los_bordes_de_un_tramo_lento_respetan_el_clip() {
        let mut d = doc();
        d.set_speed(0, 0.5);
        near(d.edit.total(), 240.);
        d.snap = false;
        d.set_edge(Lane::Video, 0, Side::Out, 100.);
        near(d.edit.video[0].end, 50.);
        d.set_edge(Lane::Video, 0, Side::Out, 900.);
        near(d.edit.video[0].end, 120.);
        d.set_edge(Lane::Video, 0, Side::In, 20.);
        near(d.edit.video[0].start, 10.);
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    #[test]
    fn cortar_quitar_y_cerrar_hueco_solo_mueven_su_pista() {
        let mut d = doc();
        let lane = Lane::Audio(0);
        assert!(d.split_at(lane, 40.));
        assert_eq!(d.sel, Sel::Fragment(lane, 1));
        assert!(d.split_at(lane, 60.));
        d.sel = Sel::Fragment(lane, 1);
        d.remove_selected();
        let hole = Gap {
            a: 40.,
            b: 60.,
            next: 1,
        };
        assert_eq!(gaps(d.edit.segs(lane)), [hole]);
        let others = (d.edit.video.clone(), d.edit.tracks[1..].to_vec());
        d.sel = Sel::Gap(lane, 0);
        d.remove_selected();
        assert!(gaps(d.edit.segs(lane)).is_empty());
        assert_eq!((d.edit.video.clone(), d.edit.tracks[1..].to_vec()), others);
        assert_eq!(d.sel, Sel::Fragment(lane, 1));
        // The joined fragment plays the source it had before moving.
        near(d.edit.segs(lane)[1].source(40.), 60.);
    }

    #[test]
    fn cerrar_todos_los_huecos_une_la_pista_entera() {
        let mut d = doc();
        d.edit.video = vec![seg(0., 0., 10.), seg(20., 20., 30.), seg(50., 50., 60.)];
        d.close_all_gaps(Lane::Video);
        assert_eq!(
            d.edit.video,
            [seg(0., 0., 10.), seg(10., 20., 30.), seg(20., 50., 60.)]
        );
        d.undo();
        assert_eq!(gaps(&d.edit.video).len(), 2);
    }

    #[test]
    fn no_corta_pegado_a_un_borde_ni_quita_el_ultimo_fragmento_de_video() {
        let mut d = doc();
        assert!(!d.split_at(Lane::Video, 0.1));
        assert!(!d.split_at(Lane::Video, 119.9));
        assert!(d.cant_remove());
        d.remove_selected();
        assert_eq!(d.edit.video.len(), 1);
        assert!(!d.can_undo());
        // An audio track can be left empty; the selection goes back to the video.
        d.sel = Sel::Fragment(Lane::Audio(1), 0);
        d.remove_selected();
        assert!(d.edit.tracks[1].segs.is_empty());
        assert_eq!(d.sel, Sel::Fragment(Lane::Video, 0));
    }

    #[test]
    fn mayus_s_corta_todas_las_pistas_en_un_solo_paso() {
        let mut d = doc();
        d.split_all(30.);
        assert!(d.lanes().all(|lane| d.edit.segs(lane).len() == 2));
        d.undo();
        assert!(!d.dirty());
        assert!(!d.can_undo());
    }

    #[test]
    fn deshacer_y_rehacer_recuperan_cada_ajuste() {
        let mut d = doc();
        d.change(|e| e.tracks[0].vol = 120);
        d.change(|e| e.fade_in = 1.);
        d.change(|e| e.fade_in = 1.);
        d.undo();
        near(d.edit.fade_in, 0.);
        assert_eq!(d.edit.tracks[0].vol, 120);
        d.redo();
        near(d.edit.fade_in, 1.);
        d.undo();
        d.undo();
        assert!(!d.dirty());
        d.change(|e| e.tracks[1].on = false);
        assert!(!d.can_redo());
        for i in 0..80 {
            d.change(|e| e.tracks[0].vol = i);
        }
        assert_eq!(d.hist.len(), 50);
    }

    #[test]
    fn un_arrastre_es_un_solo_paso_y_no_cuenta_si_no_mueve_nada() {
        let mut d = doc();
        d.checkpoint();
        for v in [2., 4., 6.] {
            d.set_edge(Lane::Video, 0, Side::In, v);
        }
        d.settle();
        near(d.edit.video[0].at, 6.);
        d.undo();
        assert!(!d.dirty());
        d.checkpoint();
        d.settle();
        assert!(!d.can_undo());
    }

    #[test]
    fn los_bordes_respetan_vecinos_origen_y_medio_segundo() {
        let mut d = doc();
        d.snap = false;
        d.split_at(Lane::Video, 50.);
        d.set_edge(Lane::Video, 1, Side::In, 10.);
        near(d.edit.video[1].at, 50.);
        d.set_edge(Lane::Video, 0, Side::Out, 80.);
        near(d.edit.video[0].until(), 50.);
        d.set_edge(Lane::Video, 0, Side::Out, 0.);
        near(d.edit.video[0].len(), MIN_FRAGMENT);
        d.set_edge(Lane::Video, 1, Side::In, 200.);
        near(d.edit.video[1].len(), MIN_FRAGMENT);
        // A moved fragment can't show source from before the clip starts.
        let mut d = doc();
        d.snap = false;
        d.edit.video = vec![seg(10., 2., 8.)];
        d.set_edge(Lane::Video, 0, Side::In, 0.);
        assert_eq!(d.edit.video[0], seg(8., 0., 8.));
        d.set_edge(Lane::Video, 0, Side::Out, 500.);
        near(d.edit.video[0].until(), 120.);
    }

    #[test]
    fn marcar_inicio_y_fin_es_un_paso_que_se_deshace() {
        let mut d = doc();
        d.t = 20.;
        d.mark_edge(Lane::Video, 0, Side::In, 20.);
        // El video empieza en el corte y el cabezal sigue sobre la misma imagen.
        assert_eq!(d.edit.span(), (0., 100.));
        near(d.t, 0.);
        d.t = 60.;
        d.mark_edge(Lane::Video, 0, Side::Out, 60.);
        assert_eq!(d.edit.span(), (0., 60.));
        near(d.edit.video[0].start, 20.);
        near(d.edit.video[0].end, 80.);
        d.undo();
        assert_eq!(d.edit.span(), (0., 100.));
        d.undo();
        assert!(!d.dirty() && !d.can_undo());
    }

    #[test]
    fn iman_se_pega_al_cabezal_y_a_otros_cortes_segun_el_zoom() {
        let mut d = doc();
        d.t = 40.;
        near(d.snap_to(40.5, None).0, 40.);
        assert_eq!(d.snap_to(42., None).1, None);
        d.zoom = 8.;
        assert_eq!(d.snap_to(40.5, None).1, None);
        d.zoom = 1.;
        d.snap = false;
        near(d.snap_to(40.5, None).0, 40.5);
    }

    #[test]
    fn igualar_y_restablecer_una_pista() {
        let mut d = doc();
        d.split_at(Lane::Video, 40.);
        d.sel = Sel::Fragment(Lane::Video, 0);
        d.remove_selected();
        d.sel = Sel::Fragment(Lane::Audio(2), 0);
        d.match_video(2);
        assert_eq!(d.edit.tracks[2].segs, d.edit.video);
        d.reset_lane(Lane::Audio(2));
        assert_eq!(d.edit.tracks[2].segs, [Seg::whole(120.)]);
    }

    #[test]
    fn marcadores_se_ponen_quitan_y_saltan() {
        let mut d = doc();
        for t in [50., 10., 30.] {
            d.t = t;
            d.toggle_marker();
        }
        assert_eq!(d.edit.markers, [10., 30., 50.]);
        assert!(d.jump_marker(true));
        near(d.t, 50.);
        assert!(!d.jump_marker(true));
        assert!(d.jump_marker(false));
        near(d.t, 30.);
        d.t = 30.2;
        d.toggle_marker();
        assert_eq!(d.edit.markers, [10., 50.]);
    }

    #[test]
    fn volumen_suave_sube_y_baja_en_cada_fragmento() {
        let mut d = doc();
        let track = &mut d.edit.tracks[2];
        track.vol = 120;
        track.fade_in = 0.5;
        track.fade_out = 1.;
        track.segs = vec![seg(10., 10., 20.), seg(30., 30., 40.)];
        for (t, gain) in [(10.25, 0.6), (15., 1.2), (19.5, 0.6), (30.25, 0.6)] {
            near(track.gain(track.seg_at(t).unwrap(), t), gain);
        }
        assert!(track.seg_at(25.).is_none());
    }

    #[test]
    fn fundidos_de_video_salen_de_negro_y_vuelven() {
        let mut d = doc();
        d.edit.video = vec![seg(20., 20., 60.)];
        d.edit.fade_in = 1.;
        d.edit.fade_out = 2.;
        for (t, black) in [(20., 1.), (20.5, 0.5), (40., 0.), (59., 0.5), (60., 1.)] {
            near(d.edit.black_at(t), black);
        }
    }

    #[test]
    fn resume_los_cambios_sin_exportar() {
        let mut d = doc();
        assert!(d.changes().is_empty());
        d.edit.video = vec![seg(21.4, 21.4, 34.), seg(46., 46., 63.1)];
        d.edit.tracks[1].on = false;
        d.edit.tracks[2].vol = 120;
        d.edit.tracks[2].fade_in = 0.5;
        assert_eq!(
            d.changes(),
            [
                "Video cortado en 2 fragmentos (2 huecos)",
                "Discord: silenciada",
                "Micrófono: volumen 120%, volumen suave"
            ]
        );
        assert!(d.dirty());
        let edit = d.edit.clone();
        d.mark_exported(&edit);
        assert!(!d.dirty());
        d.edit = Edit::fresh(120., 3);
        d.edit.video[0].end = 41.7;
        assert_eq!(d.changes(), ["Video recortado a 41,7 s"]);
    }

    #[test]
    fn proporciones_dan_las_dimensiones_del_diseno() {
        let dims = |ratio| {
            Framing {
                ratio,
                ..Default::default()
            }
            .dims(1080, (1920, 1080))
        };
        assert_eq!(dims(0), (1920, 1080));
        assert_eq!(dims(1), (1080, 1920));
        assert_eq!(dims(2), (1080, 1080));
        assert_eq!(dims(3), (1080, 1350));
        assert_eq!(dims(4), (1440, 1080));
        assert_eq!(dims(5), (1080, 1620));
        assert_eq!(dims(6), (2520, 1080));
        // Original keeps the real shape of an MP4 that is not 16:9.
        assert_eq!(Framing::default().dims(480, (640, 480)), (640, 480));
    }

    #[test]
    fn encuadre_se_arrastra_sin_salirse_y_acerca() {
        let source = (1920, 1080);
        let mut f = Framing::default();
        f.pick(1);
        let (x, y, w, h) = f.crop_box(source);
        near(w, 0.31640625);
        near(h, 1.);
        near(x, (1. - w) / 2.);
        near(y, 0.);
        f.drag((0.5, 0.5), 0.1, 0.4, source);
        near(f.pan.0, 0.5 + 0.1 / (1. - w));
        near(f.pan.1, 0.5);
        f.drag((0.5, 0.5), 9., 0., source);
        near(f.pan.0, 1.);
        for _ in 0..6 {
            f.zoom_step(true);
        }
        near(f.zoom, 2.);
        near(f.crop_box(source).3, 0.5);
        f.pick(2);
        assert_eq!((f.zoom, f.pan), (1., (0.5, 0.5)));
    }

    #[test]
    fn presets_y_liviano_calculan_la_calidad() {
        let clip = Recorded {
            w: 1920,
            h: 1080,
            fps: 120,
            mbps: 40.,
            codec: Codec::H264,
        };
        let hevc = Recorded {
            mbps: 24.,
            codec: Codec::Hevc,
            ..clip
        };
        assert_eq!(hevc.as_h264(), clip);
        let mut s = Settings::default();
        let mut f = Framing::default();
        assert!(!s.reencode(&f));
        s.pick_preset(Preset::Light, &mut f, clip);
        assert!(s.reencode(&f));
        s.max_mb = 25;
        let e = s.effective(clip, 41.7);
        assert_eq!((e.h, e.fps, e.br), (1080, 60, 4.5));
        assert!(e.mb <= 25. && !e.low);
        s.max_mb = 20;
        for (total, size) in [(30., (1080, 60)), (120., (1080, 60)), (200., (720, 60))] {
            let e = s.effective(clip, total);
            assert_eq!((e.h, e.fps), size);
        }
        // Un tramo corto no pesa más que el original.
        assert_eq!(s.effective(clip, 2.).br, 40.);
        s.max_mb = 10;
        let e = s.effective(clip, 300.);
        assert_eq!((e.h, e.fps), (720, 30));
        assert!(e.low);
        s.pick_preset(Preset::Social, &mut f, clip);
        assert_eq!(
            (f.ratio, f.fit, s.fps, s.br, s.res),
            (1, Fit::Crop, 60, 15, 0)
        );
        let e = s.effective(clip, 10.);
        assert_eq!(f.dims(e.h, (1920, 1080)), (1080, 1920));
        s.pick_preset(Preset::Original, &mut f, clip);
        assert!(!s.reencode(&f));
        near(s.effective(clip, 41.7).mb, 208.5);
        let slow = Recorded { fps: 60, ..clip };
        s.pick_preset(Preset::Social, &mut f, slow);
        assert_eq!(s.fps, 0);
    }

    #[test]
    fn textos_de_tiempo_y_tamano() {
        assert_eq!(clock(37.12), "00:37.12");
        assert_eq!(clock(120.), "02:00.00");
        assert_eq!(short(12.), "12 s");
        assert_eq!(short(41.7), "41,7 s");
        assert_eq!(short(6.6000000001), "6,6 s");
        assert_eq!(short(59.97), "1 min 0 s");
        assert_eq!(short(119.8), "2 min 0 s");
        assert_eq!(short(125.), "2 min 5 s");
        assert_eq!(size_text(208.4), "≈ 208 MB");
        assert_eq!(size_text(1500.), "≈ 1,5 GB");
        assert_eq!(parse_time("1:05.5"), Some(65.5));
        assert_eq!(parse_time(" 42 "), Some(42.));
        assert_eq!(parse_time("1:05,5"), Some(65.5));
        for bad in ["", "a", "1:", ":5", "1:2:3", "1.", "-3", "1e3"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }
}
