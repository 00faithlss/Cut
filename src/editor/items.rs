//! Textos y zooms del montaje, y los cambios que mueven todo a la vez: quitar un tramo
//! o alargarlo arrastra su audio, sus textos, sus zooms y los marcadores.
use super::model::{Doc, EPS, Edit, MAX_HOLD, MIN_FRAGMENT, Seg, Sel, Side, cut_at};
use crate::lang::{Label, same, text};

pub const COLORS: [(u32, Label); 6] = [
    (0xFFFFFF, text("Blanco", "White")),
    (0xFF5B14, text("Naranja Cut", "Cut orange")),
    (0xFFD23F, text("Amarillo", "Yellow")),
    (0x3DD9C1, text("Turquesa", "Turquoise")),
    (0xFF6FB5, text("Rosa", "Pink")),
    (0x111110, text("Negro", "Black")),
];
/// Alto de la letra como fracción del ancho de la imagen.
pub const SIZES: [(f64, &str); 4] = [(0.034, "S"), (0.05, "M"), (0.072, "L"), (0.11, "XL")];
/// Lo que tarda un texto en entrar y en salir.
const MOVE: f64 = 0.3;
pub const CLOSER: [(f64, Label); 3] = [
    (1.5, text("1,5×", "1.5×")),
    (2., same("2×")),
    (3., same("3×")),
];
pub const MAX_TEXT: usize = 60;
/// Lo que dura acercarse o alejarse con la entrada suave.
const EASE: f64 = 0.4;
const MIN_ITEM: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
pub enum Font {
    Title,
    Mono,
}

/// Cómo entra un texto; sale siempre desvaneciéndose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Motion {
    #[default]
    None,
    Fade,
    Rise,
    Pop,
}

pub const MOTIONS: [(Motion, Label); 4] = [
    (Motion::None, text("Ninguna", "None")),
    (Motion::Fade, text("Aparecer", "Fade in")),
    (Motion::Rise, text("Subir", "Rise")),
    (Motion::Pop, text("Saltar", "Pop")),
];

/// Un texto a mitad de su animación.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Pose {
    pub alpha: f64,
    /// Cuánto más abajo está, en altos de la imagen.
    pub drop: f64,
    pub scale: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Text {
    pub at: f64,
    pub len: f64,
    pub text: String,
    pub color: u32,
    /// Índice en `SIZES`.
    pub size: usize,
    pub font: Font,
    /// Fondo detrás de las letras.
    pub back: bool,
    /// Centro del texto en la imagen exportada, de 0 a 1.
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub motion: Motion,
    /// Solo en los textos que devuelve `texts_at`; `None` es el texto quieto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Zoom {
    pub at: f64,
    pub len: f64,
    pub times: f64,
    /// Centro de la parte que se ve, de 0 a 1.
    pub x: f64,
    pub y: f64,
    pub ease: bool,
}

impl Text {
    pub fn until(&self) -> f64 {
        self.at + self.len
    }
    pub fn shows(&self, t: f64) -> bool {
        t >= self.at && t < self.until()
    }
    pub fn place(&mut self, x: f64, y: f64) {
        (self.x, self.y) = (x.clamp(0.05, 0.95), y.clamp(0.06, 0.94));
    }

    /// Dónde va la animación en `t`, o `None` si el texto ya está quieto.
    fn posed(&self, t: f64) -> Option<Pose> {
        let time = MOVE.min(self.len / 2.);
        if self.motion == Motion::None || time <= 0. {
            return None;
        }
        let enter = ((t - self.at) / time).clamp(0., 1.);
        let leave = ((self.until() - t) / time).clamp(0., 1.);
        if enter >= 1. && leave >= 1. {
            return None;
        }
        let ease = 1. - (1. - enter).powi(3);
        Some(Pose {
            alpha: ease.min(leave),
            drop: if self.motion == Motion::Rise {
                0.05 * (1. - ease)
            } else {
                0.
            },
            // Se pasa un poco de su tamaño antes de quedarse quieto.
            scale: if self.motion == Motion::Pop {
                let back = enter - 1.;
                0.6 + 0.4 * (1. + 2.7 * back.powi(3) + 1.7 * back.powi(2))
            } else {
                1.
            },
        })
    }
}

impl Zoom {
    pub fn until(&self) -> f64 {
        self.at + self.len
    }

    pub fn place(&mut self, x: f64, y: f64) {
        let half = 0.5 / self.times;
        (self.x, self.y) = (x.clamp(half, 1. - half), y.clamp(half, 1. - half));
    }

    /// Parte de la imagen que se ve con un acercamiento dado.
    fn window(&self, times: f64) -> (f64, f64, f64, f64) {
        let size = 1. / times;
        let start = |center: f64| (center - size / 2.).clamp(0., 1. - size);
        (start(self.x), start(self.y), size, size)
    }

    pub fn target(&self) -> (f64, f64, f64, f64) {
        self.window(self.times)
    }

    fn at(&self, t: f64) -> (f64, f64, f64, f64) {
        if !self.ease {
            return self.target();
        }
        let near = EASE.min(self.len / 2.);
        let p = ((t - self.at).min(self.until() - t) / near).clamp(0., 1.);
        let p = p * p * (3. - 2. * p);
        self.window(1. + (self.times - 1.) * p)
    }
}

impl Edit {
    /// Parte de la imagen que se ve en `t`: entera si no hay ningún zoom.
    pub fn window_at(&self, t: f64) -> (f64, f64, f64, f64) {
        self.zooms
            .iter()
            .rev()
            .find(|zoom| t >= zoom.at && t < zoom.until())
            .map_or((0., 0., 1., 1.), |zoom| zoom.at(t))
    }

    pub fn texts_at(&self, t: f64) -> Vec<Text> {
        let shown = self.texts.iter().filter(|text| text.shows(t));
        shown
            .map(|text| Text {
                pose: text.posed(t),
                ..text.clone()
            })
            .collect()
    }

    /// Lleva a otro sitio cada instante del montaje que no está en una pista.
    pub(super) fn retime(&mut self, to: impl Fn(f64) -> f64) {
        for text in &mut self.texts {
            let end = to(text.until());
            text.at = to(text.at);
            text.len = end - text.at;
        }
        for zoom in &mut self.zooms {
            let end = to(zoom.until());
            zoom.at = to(zoom.at);
            zoom.len = end - zoom.at;
        }
        for marker in &mut self.markers {
            *marker = to(*marker);
        }
        let end = self.span().1;
        self.texts.retain(|t| t.len >= 0.3 && t.at < end - EPS);
        self.zooms.retain(|z| z.len >= 0.3 && z.at < end - EPS);
        self.markers.retain(|m| *m <= end + EPS);
        self.markers.dedup_by(|a, b| (*a - *b).abs() < EPS);
    }

    /// Las pistas que van con el video: las suyas y las de los videos importados. La
    /// música agregada no se mueve.
    pub(super) fn glued(&mut self) -> impl Iterator<Item = &mut Vec<Seg>> {
        let media: Vec<_> = self.video.iter().map(|seg| seg.media).collect();
        self.tracks
            .iter_mut()
            .filter(move |track| media.contains(&track.origin.as_ref().map(|o| o.media)))
            .map(|track| &mut track.segs)
    }

    /// Quita lo que hay entre `a` y `b` y cierra el hueco.
    fn remove_range(&mut self, a: f64, b: f64) {
        let gap = b - a;
        let take = |segs: &mut Vec<Seg>| {
            cut_at(segs, a);
            cut_at(segs, b);
            segs.retain(|seg| seg.at < a - EPS || seg.at >= b - EPS);
            for seg in segs.iter_mut().filter(|seg| seg.at >= b - EPS) {
                seg.at -= gap;
            }
        };
        for segs in self.glued() {
            take(segs);
        }
        take(&mut self.video);
        self.markers.retain(|m| *m < a || *m >= b);
        self.retime(|t| {
            if t < a {
                t
            } else if t < b {
                a
            } else {
                t - gap
            }
        });
    }

    /// Alarga `by` segundos un fragmento del video, y con él el audio que lo acompaña.
    fn extend(&mut self, i: usize, side: Side, by: f64) {
        let old = self.video[i];
        // Lo que viene desde aquí se corre para hacer sitio.
        let edge = old.until();
        let own = old.media;
        let grow = |seg: &mut Seg| match side {
            Side::In => seg.start = (seg.start - by * seg.speed).max(0.),
            Side::Out => seg.end += by * seg.speed,
        };
        let shift = |segs: &mut Vec<Seg>| {
            for seg in segs.iter_mut() {
                if seg.at >= edge - EPS {
                    seg.at += by;
                }
            }
        };
        let touched = match side {
            Side::In => old.at,
            Side::Out => edge,
        };
        let video: Vec<_> = self.video.iter().map(|seg| seg.media).collect();
        for track in &mut self.tracks {
            let media = track.origin.as_ref().map(|o| o.media);
            if !video.contains(&media) {
                continue;
            }
            let joined = track.segs.iter().position(|seg| {
                let (at, source) = match side {
                    Side::In => (seg.at, seg.start),
                    Side::Out => (seg.until(), seg.end),
                };
                let wanted = match side {
                    Side::In => old.start,
                    Side::Out => old.end,
                };
                old.hold.is_none()
                    && media == own
                    && (at - touched).abs() < 0.02
                    && (source - wanted).abs() < 0.02
            });
            shift(&mut track.segs);
            if side == Side::In {
                // Lo que ya estaba dentro del fragmento también se corre.
                for (n, seg) in track.segs.iter_mut().enumerate() {
                    if seg.at >= old.at - EPS && seg.at < edge - EPS && Some(n) != joined {
                        seg.at += by;
                    }
                }
            }
            if let Some(n) = joined {
                grow(&mut track.segs[n]);
            }
        }
        shift(&mut self.video);
        grow(&mut self.video[i]);
        self.retime(|t| {
            let from = if side == Side::In { old.at } else { edge };
            if t >= from - EPS && t > 0. { t + by } else { t }
        });
    }
}

impl Doc {
    fn source_room(&self, seg: &Seg) -> f64 {
        if seg.hold.is_some() {
            return (MAX_HOLD - seg.end).max(0.);
        }
        (self.source_duration(seg.media) - seg.end).max(0.) / seg.speed
    }

    /// Mueve un borde del fragmento `i` partiendo de `original`, sin dejar huecos.
    /// Devuelve el punto al que se pegó.
    pub fn trim(&mut self, original: &Edit, i: usize, side: Side, v: f64) -> Option<f64> {
        let seg = *original.video.get(i)?;
        self.edit = original.clone();
        let (v, hit) = self.snap_to(v, Some((super::model::Lane::Video, i)));
        match side {
            Side::Out => {
                let v = v
                    .max(seg.at + MIN_FRAGMENT)
                    .min(seg.until() + self.source_room(&seg));
                if v < seg.until() - EPS {
                    self.edit.remove_range(v, seg.until());
                } else if v > seg.until() + EPS {
                    self.edit.extend(i, side, v - seg.until());
                }
            }
            Side::In => {
                let v = v
                    .min(seg.until() - MIN_FRAGMENT)
                    .max(seg.at - seg.start / seg.speed);
                if v > seg.at + EPS {
                    self.edit.remove_range(seg.at, v);
                } else if v < seg.at - EPS {
                    self.edit.extend(i, side, seg.at - v);
                }
            }
        }
        hit
    }

    /// Fragmento bajo el cabezal que se puede recortar ahí.
    pub fn trimmable(&self) -> Option<usize> {
        let i = self.edit.video_at(self.t)?;
        let seg = self.edit.video[i];
        (self.t > seg.at + 0.05 && self.t < seg.until() - 0.05).then_some(i)
    }

    /// Quita lo que el fragmento tiene antes (`In`) o después del cabezal.
    pub fn trim_here(&mut self, side: Side) {
        let Some(i) = self.trimmable() else { return };
        let (seg, t) = (self.edit.video[i], self.t);
        self.change(|edit| match side {
            Side::In => edit.remove_range(seg.at, t),
            Side::Out => edit.remove_range(t, seg.until()),
        });
        if side == Side::In {
            self.t = seg.at;
        }
        self.sel = Sel::Fragment(super::model::Lane::Video, i);
    }

    /// Quita un fragmento del video con su audio y junta lo que queda.
    pub(super) fn remove_video(&mut self, i: usize) {
        let seg = self.edit.video[i];
        self.change(|edit| edit.remove_range(seg.at, seg.until()));
        if self.t > seg.until() {
            self.t -= seg.len();
        } else if self.t > seg.at {
            self.t = seg.at;
        }
        self.sel = Sel::None;
    }

    /// Corta lo seleccionado en el cabezal: un texto, un zoom, una pista de audio o el
    /// video junto con su audio.
    pub fn split_here(&mut self) -> bool {
        let t = self.t;
        match self.sel {
            Sel::Text(i) if self.edit.texts.get(i).is_some_and(|x| x.shows(t)) => {
                self.split_text(i, t)
            }
            Sel::Zoom(i)
                if self
                    .edit
                    .zooms
                    .get(i)
                    .is_some_and(|z| t >= z.at && t < z.until()) =>
            {
                self.split_zoom(i, t)
            }
            Sel::Fragment(lane @ super::model::Lane::Audio(_), _) => self.split_at(lane, t),
            _ => self.split_video(t),
        }
    }

    /// Igual, en otro punto y sin mover el cabezal (tijeras y menú).
    pub fn split_selected(&mut self, t: f64) {
        let at = self.snap_to(t, None).0;
        let back = std::mem::replace(&mut self.t, at);
        self.split_here();
        self.t = back;
    }

    fn split_text(&mut self, i: usize, t: f64) -> bool {
        let text = self.edit.texts[i].clone();
        if t - text.at < 0.3 || text.until() - t < 0.3 {
            return false;
        }
        self.change(|edit| {
            edit.texts[i].len = t - text.at;
            edit.texts.insert(
                i + 1,
                Text {
                    at: t,
                    len: text.until() - t,
                    ..text
                },
            );
        });
        self.sel = Sel::Text(i + 1);
        true
    }

    fn split_zoom(&mut self, i: usize, t: f64) -> bool {
        let zoom = self.edit.zooms[i];
        if t - zoom.at < 0.3 || zoom.until() - t < 0.3 {
            return false;
        }
        self.change(|edit| {
            edit.zooms[i].len = t - zoom.at;
            edit.zooms.insert(
                i + 1,
                Zoom {
                    at: t,
                    len: zoom.until() - t,
                    ..zoom
                },
            );
        });
        self.sel = Sel::Zoom(i + 1);
        true
    }

    fn split_video(&mut self, t: f64) -> bool {
        let Some(i) = self.edit.video_at(t) else {
            return false;
        };
        let seg = self.edit.video[i];
        if t - seg.at < 0.1 || seg.until() - t < 0.1 {
            return false;
        }
        self.change(|edit| edit.cut_video(i, t));
        self.sel = Sel::Fragment(super::model::Lane::Video, i + 1);
        true
    }

    /// Tres segundos del clip a media velocidad alrededor del cabezal.
    pub fn add_slow(&mut self) {
        let Some(i) = self.edit.video_at(self.t) else {
            return;
        };
        let seg = self.edit.video[i];
        if seg.hold.is_some() {
            return;
        }
        let half = 1.5 / seg.speed;
        let a = if self.t - half < seg.at + 0.2 {
            seg.at
        } else {
            self.t - half
        };
        let b = if self.t + half > seg.until() - 0.2 {
            seg.until()
        } else {
            self.t + half
        };
        let slow = i + usize::from(a > seg.at);
        let middle = (a + b) / 2.;
        let t = self.t;
        self.change(|edit| {
            if b < seg.until() {
                edit.cut_video(i, b);
            }
            if a > seg.at {
                edit.cut_video(i, a);
            }
            debug_assert_eq!(edit.video_at(middle), Some(slow));
            edit.set_speed(slow, 0.5);
        });
        self.t = a + (t - a) * seg.speed / 0.5;
        self.sel = Sel::Fragment(super::model::Lane::Video, slow);
    }

    // ---------- textos y zooms ----------

    fn new_span(&self, len: f64) -> (f64, f64) {
        let end = self.edit.span().1;
        let len = len.min(end);
        (self.t.clamp(0., (end - len).max(0.)), len)
    }

    pub fn add_text(&mut self) {
        let (at, len) = self.new_span(3.);
        let i = self.edit.texts.partition_point(|text| text.at <= at);
        self.change(|edit| {
            edit.texts.insert(
                i,
                Text {
                    at,
                    len,
                    text: tr!("TU TEXTO", "YOUR TEXT").into(),
                    color: COLORS[0].0,
                    size: 1,
                    font: Font::Title,
                    back: true,
                    x: 0.5,
                    y: 0.8,
                    motion: Motion::None,
                    pose: None,
                },
            );
        });
        self.sel = Sel::Text(i);
        self.t = self.t.max(at);
    }

    pub fn add_zoom(&mut self) {
        let (at, len) = self.new_span(4.);
        let i = self.edit.zooms.partition_point(|zoom| zoom.at <= at);
        self.change(|edit| {
            edit.zooms.insert(
                i,
                Zoom {
                    at,
                    len,
                    times: 2.,
                    x: 0.5,
                    y: 0.5,
                    ease: true,
                },
            );
        });
        self.sel = Sel::Zoom(i);
        self.t = self.t.max(at);
    }

    /// Cuándo empieza y cuánto dura el texto o el zoom seleccionado.
    pub fn item_span(&self, sel: Sel) -> Option<(f64, f64)> {
        match sel {
            Sel::Text(i) => self.edit.texts.get(i).map(|x| (x.at, x.len)),
            Sel::Zoom(i) => self.edit.zooms.get(i).map(|x| (x.at, x.len)),
            _ => None,
        }
    }

    fn set_item_span(&mut self, sel: Sel, at: f64, len: f64) {
        match sel {
            Sel::Text(i) => (self.edit.texts[i].at, self.edit.texts[i].len) = (at, len),
            Sel::Zoom(i) => (self.edit.zooms[i].at, self.edit.zooms[i].len) = (at, len),
            _ => {}
        }
    }

    /// Arrastra un texto o un zoom entero, desde donde estaba al empezar.
    pub fn move_item(&mut self, sel: Sel, (at, len): (f64, f64), by: f64) -> Option<f64> {
        let last = (self.edit.span().1 - len).max(0.);
        let wanted = (at + by).clamp(0., last);
        let (start, hit) = self.snap_to(wanted, None);
        let (start, hit) = if hit.is_some() {
            (start, hit)
        } else {
            let (end, hit) = self.snap_to(wanted + len, None);
            (end - len, hit)
        };
        self.set_item_span(sel, start.clamp(0., last), len);
        hit
    }

    pub fn set_item_edge(&mut self, sel: Sel, side: Side, v: f64) -> Option<f64> {
        let (at, len) = self.item_span(sel)?;
        let (v, hit) = self.snap_to(v, None);
        let end = at + len;
        match side {
            Side::In => {
                let at = v.clamp(0., (end - MIN_ITEM).max(0.));
                self.set_item_span(sel, at, end - at);
            }
            Side::Out => {
                let end = v.max(at + MIN_ITEM).min(self.edit.span().1.max(end));
                self.set_item_span(sel, at, end - at);
            }
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{AudioOrigin, Lane, Track};
    use super::*;

    fn doc() -> Doc {
        let mut doc = Doc::new(120., 60., vec!["Juego".into(), "Micrófono".into()]);
        doc.snap = false;
        doc
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }
    /// En todo instante, cada pista suena con la misma parte del clip que se ve.
    fn in_sync(doc: &Doc) {
        let end = doc.edit.span().1;
        let mut t = 0.013;
        while t < end {
            let video = doc.edit.video[doc.edit.video_at(t).unwrap()].source(t);
            for track in &doc.edit.tracks[..2] {
                near(track.seg_at(t).unwrap().source(t), video);
            }
            t += 0.37;
        }
    }

    #[test]
    fn quitar_un_fragmento_cierra_el_hueco_en_todas_las_pistas() {
        let mut d = doc();
        d.t = 40.;
        assert!(d.split_here());
        d.t = 50.;
        assert!(d.split_here());
        d.edit.markers = vec![10., 45., 60.];
        d.t = 48.;
        d.add_text();
        assert_eq!(d.edit.texts[0].until(), 51.);
        d.t = 100.;
        d.sel = Sel::Fragment(Lane::Video, 1);
        let before = d.edit.clone();
        d.remove_selected();
        near(d.edit.total(), 110.);
        near(d.t, 90.);
        near(d.edit.video[1].at, 40.);
        assert_eq!(d.edit.markers, [10., 50.]);
        // Del texto queda el segundo que estaba fuera del tramo.
        near(d.edit.texts[0].at, 40.);
        near(d.edit.texts[0].len, 1.);
        in_sync(&d);
        assert_eq!(d.sel, Sel::None);
        d.undo();
        assert_eq!(d.edit, before);
    }

    #[test]
    fn recortar_en_el_cabezal_quita_antes_o_despues() {
        let mut d = doc();
        d.t = 60.;
        d.split_here();
        d.t = 20.;
        d.trim_here(Side::In);
        near(d.edit.total(), 100.);
        near(d.t, 0.);
        near(d.edit.video[0].start, 20.);
        in_sync(&d);
        d.t = 10.;
        d.trim_here(Side::Out);
        near(d.edit.video[0].end, 30.);
        near(d.edit.video[1].at, 10.);
        in_sync(&d);
        // En el borde de un fragmento no hay nada que recortar.
        d.t = 10.;
        assert_eq!(d.trimmable(), None);
    }

    #[test]
    fn arrastrar_un_borde_recorta_o_recupera_sin_desincronizar() {
        let mut d = doc();
        d.t = 40.;
        d.split_here();
        d.t = 80.;
        d.split_here();
        for (side, to) in [
            (Side::Out, 60.),
            (Side::In, 55.),
            (Side::Out, 200.),
            (Side::In, 5.),
        ] {
            let original = d.edit.clone();
            d.trim(&original, 1, side, to);
            in_sync(&d);
        }
        // El fragmento recupera todo el clip, pero no más.
        near(d.edit.video[1].end, 120.);
        near(d.edit.video[1].at, 40.);
        assert!(d.edit.video[1].start >= 0.);
        let original = d.edit.clone();
        d.trim(&original, 1, Side::Out, 0.);
        near(d.edit.video[1].len(), MIN_FRAGMENT);
        in_sync(&d);
    }

    #[test]
    fn restablecer_el_video_tambien_recupera_su_audio() {
        let mut d = doc();
        d.t = 40.;
        d.trim_here(Side::In);
        d.t = 10.;
        d.trim_here(Side::Out);
        assert!(d.edit.total() < 60.);
        d.reset_lane(Lane::Video);
        near(d.edit.total(), 120.);
        in_sync(&d);
    }

    #[test]
    fn la_musica_importada_se_queda_en_su_sitio() {
        let mut d = doc();
        let music = Track {
            origin: Some(AudioOrigin {
                media: 3,
                track: 0,
                at: 0.,
                name: "Música".into(),
            }),
            ..d.edit.tracks[0].clone()
        };
        d.edit.tracks.push(music.clone());
        d.t = 30.;
        d.split_here();
        d.trim_here(Side::Out);
        d.remove_selected();
        assert_eq!(d.edit.tracks[2], music);
    }

    #[test]
    fn camara_lenta_de_un_clic_y_textos_que_acompanan() {
        let mut d = doc();
        d.t = 70.;
        d.add_text();
        d.t = 30.;
        d.add_slow();
        assert_eq!(d.sel, Sel::Fragment(Lane::Video, 1));
        assert_eq!(d.edit.video.len(), 3);
        near(d.edit.video[1].len(), 6.);
        near(d.edit.video[1].source(d.t), 30.);
        near(d.edit.texts[0].at, 73.);
        in_sync(&d);
        // Cerca del inicio no deja un fragmento diminuto.
        let mut d = doc();
        d.t = 1.;
        d.add_slow();
        assert_eq!(d.edit.video.len(), 2);
        near(d.edit.video[0].speed, 0.5);
    }

    #[test]
    fn el_zoom_entra_suave_y_no_se_sale_de_la_imagen() {
        let mut d = doc();
        d.t = 10.;
        d.add_zoom();
        let zoom = &mut d.edit.zooms[0];
        zoom.place(0., 1.);
        assert_eq!(zoom.target(), (0., 0.5, 0.5, 0.5));
        assert_eq!(d.edit.window_at(9.9), (0., 0., 1., 1.));
        near(d.edit.window_at(10.).2, 1.);
        near(d.edit.window_at(12.).2, 0.5);
        let entering = d.edit.window_at(10.2);
        assert!(entering.2 < 1. && entering.2 > 0.5);
        for t in [10.05, 10.2, 13.8] {
            let (x, y, w, h) = d.edit.window_at(t);
            assert!(x >= 0. && y >= 0. && x + w <= 1. + 1e-9 && y + h <= 1. + 1e-9);
        }
        d.edit.zooms[0].ease = false;
        near(d.edit.window_at(10.).2, 0.5);
    }

    #[test]
    fn mover_y_estirar_un_texto_respeta_el_final() {
        let mut d = doc();
        d.add_text();
        let span = d.item_span(Sel::Text(0)).unwrap();
        d.move_item(Sel::Text(0), span, 500.);
        assert_eq!(d.item_span(Sel::Text(0)), Some((117., 3.)));
        d.set_item_edge(Sel::Text(0), Side::In, 119.9);
        assert_eq!(d.item_span(Sel::Text(0)), Some((119.5, 0.5)));
        d.t = 119.7;
        assert!(!d.split_text(0, d.t));
    }
}
