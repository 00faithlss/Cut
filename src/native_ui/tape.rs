//! El audio del replay, medido por el motor de captura. La escala corresponde a la
//! duración elegida; lo que aún no está en el replay queda vacío.
use super::theme::{self, Theme, px};
use super::widgets::Glyphs;
use crate::wave::Tape;
use gpui::{prelude::*, *};

const RAMP: [char; 8] = ['·', ':', ';', '+', 'x', 'X', '%', '#'];
const CW: f64 = 9.;
const CH: f64 = 13.;

pub struct TapeView {
    tape: Tape,
    available: u64,
    duration: u64,
    visible: bool,
    pub light: bool,
}

impl TapeView {
    pub fn new(light: bool) -> Self {
        Self {
            tape: Tape::default(),
            available: 0,
            duration: 30,
            visible: false,
            light,
        }
    }

    /// Recibe el estado del replay; devuelve si hay que volver a dibujar la cinta.
    pub fn observe(&mut self, available: u64, duration: u64, tape: &Tape, visible: bool) -> bool {
        let duration = duration.max(1);
        let available = available.min(duration);
        let changed = (tape.end, available, duration, visible)
            != (self.tape.end, self.available, self.duration, self.visible);
        if changed {
            self.tape.clone_from(tape);
            self.available = available;
            self.duration = duration;
            self.visible = visible;
        }
        changed && visible
    }
}

/// Altura y posición de cada columna, contada desde la más nueva. El grupo de audio
/// de cada columna es siempre el mismo: al avanzar se desplaza sin cambiar de forma.
fn columns(tape: &Tape, available: u64, duration: u64, w: f64) -> Vec<(f64, f64)> {
    let (width, columns) = tape.columns(CW / w * duration as f64);
    let pitch = width / duration as f64 * w;
    let oldest = tape.end_seconds() - available as f64;
    columns
        .iter()
        .rev()
        .enumerate()
        .filter(|(_, (at, height))| available > 0 && at + width > oldest && *height > 0.)
        .map(|(i, (_, height))| (f64::from(*height), w - pitch * (i as f64 + 0.5)))
        .filter(|(_, x)| *x > -CW)
        .collect()
}

fn paint_tape(
    bounds: Bounds<Pixels>,
    tape: &Tape,
    available: u64,
    duration: u64,
    th: Theme,
    window: &mut Window,
) {
    // Drawn in design pixels; `px` scales them back to the screen.
    let w: f64 = (f32::from(bounds.size.width) / theme::scale()) as f64;
    let h: f64 = (f32::from(bounds.size.height) / theme::scale()) as f64;
    if w < 20. || h < CH {
        return;
    }
    let rows = (h / CH).floor() as usize;
    let mid = (rows as f64 - 1.) / 2.;
    let head = w - 2.;
    let ox = bounds.origin.x;
    let oy = bounds.origin.y;
    // Marcas correspondientes a los cuartos de la duración elegida.
    for q in 0..4 {
        let x = ((w - 2.) * q as f64 / 4.).round() as f32;
        window.paint_quad(fill(
            Bounds::new(point(ox + px(x), oy), size(px(1.), bounds.size.height)),
            th.tape_tick,
        ));
    }
    let visible = columns(tape, available, duration, head);
    let mut face = font(theme::mono());
    face.weight = FontWeight::MEDIUM;
    let glyphs = Glyphs::new(window, &RAMP, face, px(10.), px(CH as f32));
    let accent = th.accent;
    let pad_y = (h - rows as f64 * CH) / 2.;
    for r in 0..rows {
        let d = (r as f64 - mid).abs();
        let y = oy + px((pad_y + r as f64 * CH) as f32);
        for (a, x) in &visible {
            let reach = a * (mid + 0.5);
            if d > reach {
                continue;
            }
            let inten = 1. - d / (mid + 0.5);
            let lvl = ((a * 0.55 + inten * 0.45) * RAMP.len() as f64)
                .floor()
                .min(RAMP.len() as f64 - 1.) as usize;
            let age = (x / w).clamp(0., 1.);
            let hot = *x > head - CW * 3. && *a > 0.72 && d < 1.5;
            let k = inten * (0.35 + 0.65 * age);
            let color = if hot {
                accent
            } else {
                let level = if th.light {
                    185. - 150. * k
                } else {
                    70. + 150. * k
                };
                let g = level.round() as f32 / 255.;
                let alpha = (0.25 + 0.75 * age) as f32;
                Rgba {
                    r: g,
                    g,
                    b: (g - 3. / 255.).max(0.),
                    a: alpha,
                }
                .into()
            };
            glyphs.paint(window, lvl, point(ox + px((x - CW / 2.) as f32), y), color);
        }
    }
    window.paint_quad(fill(
        Bounds::new(
            point(ox + px(head as f32), oy),
            size(px(2.), bounds.size.height),
        ),
        accent,
    ));
}

impl Render for TapeView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let th = if self.light {
            Theme::light()
        } else {
            Theme::dark()
        };
        let tape = self.tape.clone();
        let (available, duration) = (self.available, self.duration);
        div().size_full().overflow_hidden().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    paint_tape(bounds, &tape, available, duration, th, window)
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn la_cinta_solo_muestra_lo_que_hay_en_el_replay() {
        let mut wave = crate::wave::Wave::replay(std::time::Duration::from_secs(30));
        for block in 0..1400 {
            wave.put(block, 0.5);
        }
        let tape = wave.tape(30);
        assert!(columns(&tape, 0, 30, 320.).is_empty());
        let few = columns(&tape, 10, 30, 320.);
        let all = columns(&tape, 30, 30, 320.);
        // Diez de treinta segundos ocupan el tercio derecho.
        assert!(few.iter().all(|(_, x)| *x > 320. * 0.62));
        assert!(all.len() > few.len() * 5 / 2);
        assert!(
            all.windows(2)
                .all(|pair| pair[0].1 - pair[1].1 >= CW - 0.01)
        );
    }

    #[test]
    fn la_cinta_se_redibuja_solo_si_cambio_y_se_ve() {
        let mut wave = crate::wave::Wave::replay(std::time::Duration::from_secs(30));
        wave.put(100, 0.5);
        let mut view = TapeView::new(false);
        assert!(view.observe(2, 30, &wave.tape(30), true));
        assert!(!view.observe(2, 30, &wave.tape(30), true));
        wave.put(110, 0.5);
        assert!(!view.observe(2, 30, &wave.tape(30), false));
        assert!(view.observe(2, 30, &wave.tape(30), true));
    }
}
