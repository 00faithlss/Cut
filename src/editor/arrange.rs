//! Reordenar el montaje: cambiar un fragmento de lugar, duplicarlo o congelar la imagen.
//! El audio que va con el video, los textos, los zooms y los marcadores lo acompañan.
use super::model::{Doc, EPS, Edit, Lane, Seg, Sel, cut_at};

/// Lo que dura una imagen recién congelada.
const HOLD: f64 = 2.;

/// Copia de lo que una pista tiene entre `a` y `b`.
fn slice(segs: &[Seg], a: f64, b: f64) -> Vec<Seg> {
    let mut part = segs.to_vec();
    cut_at(&mut part, a);
    cut_at(&mut part, b);
    part.retain(|seg| seg.at >= a - EPS && seg.until() <= b + EPS);
    part
}

impl Edit {
    /// Abre `len` segundos en `t`, en el video y en las pistas que van con él. Un texto o un
    /// zoom que cruza `t` dura lo mismo que antes; con `stretch` cubre también lo abierto.
    fn open_space(&mut self, t: f64, len: f64, stretch: bool) {
        let shift = |segs: &mut Vec<Seg>| {
            cut_at(segs, t);
            for seg in segs.iter_mut().filter(|seg| seg.at >= t - EPS) {
                seg.at += len;
            }
        };
        for segs in self.glued() {
            shift(segs);
        }
        shift(&mut self.video);
        if !stretch {
            let later = |at: &mut f64| {
                if *at >= t - EPS {
                    *at += len;
                }
            };
            self.texts.iter_mut().for_each(|text| later(&mut text.at));
            self.zooms.iter_mut().for_each(|zoom| later(&mut zoom.at));
            self.markers.iter_mut().for_each(later);
            return;
        }
        self.retime(|x| if x > t + EPS { x + len } else { x });
    }

    /// Intercambia los fragmentos `i` e `i + 1`; si hay un hueco entre ellos, se conserva.
    fn swap(&mut self, i: usize) {
        let (first, second) = (self.video[i], self.video[i + 1]);
        let (a, b) = (first.at, first.until());
        let (c, d) = (second.at, second.until());
        let to = |middle: f64| {
            if middle < a || middle >= d {
                0.
            } else if middle < b {
                d - b
            } else if middle >= c {
                a - c
            } else {
                (d - c) - (b - a)
            }
        };
        let swap = |segs: &mut Vec<Seg>| {
            for t in [a, b, c, d] {
                cut_at(segs, t);
            }
            for seg in segs.iter_mut() {
                seg.at += to(seg.at + seg.len() / 2.);
            }
            segs.sort_by(|x, y| x.at.total_cmp(&y.at));
        };
        for segs in self.glued() {
            swap(segs);
        }
        swap(&mut self.video);
        // Cada texto y cada zoom sigue al fragmento donde está su mayor parte.
        for text in &mut self.texts {
            text.at = (text.at + to(text.at + text.len / 2.)).max(0.);
        }
        for zoom in &mut self.zooms {
            zoom.at = (zoom.at + to(zoom.at + zoom.len / 2.)).max(0.);
        }
        for marker in &mut self.markers {
            *marker += to(*marker);
        }
        self.texts.sort_by(|x, y| x.at.total_cmp(&y.at));
        self.zooms.sort_by(|x, y| x.at.total_cmp(&y.at));
        self.markers.sort_by(f64::total_cmp);
    }
}

impl Doc {
    /// Si el fragmento de video seleccionado puede ir antes o después del vecino.
    pub fn can_move(&self, forward: bool) -> bool {
        match self.sel {
            Sel::Fragment(Lane::Video, i) if forward => i + 1 < self.edit.video.len(),
            Sel::Fragment(Lane::Video, i) => i > 0 && i < self.edit.video.len(),
            _ => false,
        }
    }

    pub fn move_fragment(&mut self, forward: bool) {
        let Sel::Fragment(_, i) = self.sel else {
            return;
        };
        if !self.can_move(forward) {
            return;
        }
        let (left, to) = if forward { (i, i + 1) } else { (i - 1, i - 1) };
        let inside = self.t - self.edit.video[i].at;
        let len = self.edit.video[i].len();
        self.change(|edit| edit.swap(left));
        self.sel = Sel::Fragment(Lane::Video, to);
        // El cabezal acompaña al fragmento.
        self.t = self.edit.video[to].at + if inside < len { inside.max(0.) } else { 0. };
    }

    /// Repite lo seleccionado justo después: un fragmento con su audio, un texto o un zoom.
    pub fn duplicate(&mut self) {
        match self.sel {
            Sel::Fragment(Lane::Video, i) if i < self.edit.video.len() => {
                let seg = self.edit.video[i];
                let (a, b) = (seg.at, seg.until());
                self.change(|edit| {
                    let copies: Vec<_> = edit.glued().map(|segs| slice(segs, a, b)).collect();
                    edit.open_space(b, b - a, false);
                    let moved = |seg: Seg| Seg {
                        at: seg.at + b - a,
                        ..seg
                    };
                    for (segs, copy) in edit.glued().zip(copies) {
                        segs.extend(copy.into_iter().map(moved));
                        segs.sort_by(|x, y| x.at.total_cmp(&y.at));
                    }
                    edit.video.insert(i + 1, moved(seg));
                });
                self.sel = Sel::Fragment(Lane::Video, i + 1);
                self.t = b;
            }
            Sel::Text(i) if i < self.edit.texts.len() => {
                let mut copy = self.edit.texts[i].clone();
                copy.at = self.after(copy.at, copy.len);
                self.t = copy.at;
                self.change(|edit| edit.texts.insert(i + 1, copy));
                self.sel = Sel::Text(i + 1);
            }
            Sel::Zoom(i) if i < self.edit.zooms.len() => {
                let mut copy = self.edit.zooms[i];
                copy.at = self.after(copy.at, copy.len);
                self.t = copy.at;
                self.change(|edit| edit.zooms.insert(i + 1, copy));
                self.sel = Sel::Zoom(i + 1);
            }
            _ => {}
        }
    }

    pub fn can_duplicate(&self) -> bool {
        matches!(
            self.sel,
            Sel::Fragment(Lane::Video, _) | Sel::Text(_) | Sel::Zoom(_)
        )
    }

    /// Dónde cabe otro elemento igual, sin pasarse del final del video.
    fn after(&self, at: f64, len: f64) -> f64 {
        (at + len).min((self.edit.span().1 - len).max(0.))
    }

    /// Deja quieta la imagen del cabezal durante dos segundos, sin el audio del clip.
    pub fn freeze(&mut self) {
        let end = self.edit.span().1;
        let t = self.t.min(end - self.frame() / 2.);
        let Some(i) = self.edit.video_at(t) else {
            return;
        };
        let seg = self.edit.video[i];
        if seg.hold.is_some() {
            return;
        }
        let hold = Seg {
            start: 0.,
            end: HOLD,
            speed: 1.,
            mute: false,
            hold: Some(seg.source(t)),
            ..seg
        };
        // Pegado a un borde no se corta: quedaría un fragmento de un par de fotogramas.
        let (at, place) = if t - seg.at < 0.1 {
            (seg.at, i)
        } else if seg.until() - t < 0.1 {
            (seg.until(), i + 1)
        } else {
            (t, i + 1)
        };
        self.change(|edit| {
            edit.open_space(at, HOLD, true);
            edit.video.insert(place, Seg { at, ..hold });
        });
        self.sel = Sel::Fragment(Lane::Video, place);
        self.t = at;
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{AudioOrigin, Side, Track};
    use super::*;

    /// Tres fragmentos: 0-10, 10-30 y 30-60, con dos pistas del clip y música.
    fn doc() -> Doc {
        let mut doc = Doc::new(60., 60., vec!["Juego".into(), "Micrófono".into()]);
        doc.snap = false;
        doc.edit.tracks.push(Track {
            origin: Some(AudioOrigin {
                media: 7,
                track: 0,
                at: 0.,
                name: "Música".into(),
            }),
            ..doc.edit.tracks[0].clone()
        });
        for t in [10., 30.] {
            doc.t = t;
            assert!(doc.split_here());
        }
        doc
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }
    /// Las pistas del clip suenan con lo que se ve, y nada se superpone.
    fn in_sync(doc: &Doc) {
        let mut t = 0.013;
        while t < doc.edit.span().1 {
            let video = doc.edit.video[doc.edit.video_at(t).unwrap()];
            for track in &doc.edit.tracks[..2] {
                match (video.hold, track.seg_at(t)) {
                    (None, Some(seg)) => near(seg.source(t), video.source(t)),
                    (Some(_), None) => {}
                    other => panic!("{t}: {other:?}"),
                }
            }
            t += 0.37;
        }
        let lanes = doc.edit.tracks.iter().map(|track| &track.segs);
        for segs in lanes.chain([&doc.edit.video]) {
            assert!(segs.windows(2).all(|w| w[0].until() <= w[1].at + 1e-6));
        }
    }

    #[test]
    fn mover_un_fragmento_lleva_su_audio_y_sus_textos() {
        let mut d = doc();
        d.t = 12.;
        d.add_text();
        d.edit.markers = vec![5., 15., 40.];
        d.sel = Sel::Fragment(Lane::Video, 1);
        let before = d.edit.clone();
        assert!(d.can_move(false));
        d.move_fragment(false);
        assert_eq!(d.sel, Sel::Fragment(Lane::Video, 0));
        near(d.edit.video[0].start, 10.);
        near(d.edit.video[1].start, 0.);
        near(d.edit.video[1].at, 20.);
        near(d.edit.texts[0].at, 2.);
        near(d.t, 2.);
        assert_eq!(d.edit.markers, [5., 25., 40.]);
        in_sync(&d);
        assert_eq!(d.edit.tracks[2], before.tracks[2]);
        assert!(!d.can_move(false));
        d.move_fragment(true);
        assert_eq!(d.edit.video, before.video);
        in_sync(&d);
        d.undo();
        d.undo();
        assert_eq!(d.edit, before);
    }

    #[test]
    fn mover_conserva_el_hueco() {
        let mut d = doc();
        for seg in &mut d.edit.video[1..] {
            seg.at += 5.;
        }
        d.sel = Sel::Fragment(Lane::Video, 0);
        d.move_fragment(true);
        near(d.edit.video[0].len(), 20.);
        near(d.edit.video[1].at, 25.);
        near(d.edit.video[2].at, 35.);
    }

    #[test]
    fn duplicar_repite_el_fragmento_con_su_audio() {
        let mut d = doc();
        d.set_speed(1, 2.);
        d.sel = Sel::Fragment(Lane::Video, 1);
        d.duplicate();
        assert_eq!(d.edit.video.len(), 4);
        near(d.edit.total(), 60.);
        near(d.edit.video[2].at, 20.);
        near(d.edit.video[2].start, 10.);
        near(d.edit.video[2].speed, 2.);
        in_sync(&d);
        // Un texto que cruza el corte no se alarga con la copia.
        d.t = 29.;
        d.add_text();
        d.sel = Sel::Fragment(Lane::Video, 2);
        d.duplicate();
        near(d.edit.texts[0].len, 3.);
        d.undo();
        d.undo();
        d.t = 1.;
        d.add_text();
        d.duplicate();
        near(d.edit.texts[1].at, 4.);
        assert_eq!(d.sel, Sel::Text(1));
    }

    #[test]
    fn congelar_deja_la_imagen_quieta_y_en_silencio() {
        let mut d = doc();
        d.t = 20.;
        d.freeze();
        assert_eq!(d.sel, Sel::Fragment(Lane::Video, 2));
        near(d.edit.total(), 62.);
        for t in [20., 21., 21.9] {
            near(d.edit.video[2].shown(t), 20.);
        }
        near(d.edit.video[3].shown(22.), 20.);
        in_sync(&d);
        // La música sigue sin cortes.
        assert_eq!(d.edit.tracks[2].segs.len(), 1);
        // Se alarga más allá de lo que dura el clip, y no cambia de velocidad.
        let original = d.edit.clone();
        d.trim(&original, 2, Side::Out, 90.);
        near(d.edit.video[2].until(), 80.);
        in_sync(&d);
        d.set_speed(2, 2.);
        near(d.edit.video[2].speed, 1.);
        d.t = 40.;
        assert!(d.split_here());
        near(d.edit.video[3].shown(50.), 20.);
        in_sync(&d);
    }

    #[test]
    fn congelar_en_un_corte_no_deja_restos() {
        let mut d = doc();
        d.t = 10.02;
        d.freeze();
        assert_eq!(d.edit.video.len(), 4);
        near(d.edit.video[1].at, 10.);
        d.t = d.edit.span().1;
        d.freeze();
        assert_eq!(d.edit.video.len(), 5);
        assert!(d.edit.video[4].hold.is_some());
        in_sync(&d);
    }
}
