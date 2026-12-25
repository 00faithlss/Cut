//! Movimiento compartido de la ventana: lo que se desliza, lo que aparece y se va, y el
//! paso de una página a otra. Todo puede cambiar de rumbo a mitad de camino sin saltos.
use gpui::{Pixels, Window, px};
use std::time::Instant;

/// Lo máximo que avanza un cuadro. El primero de una página nueva tarda más, porque hay
/// que preparar sus letras e iconos: sin tope, se comía el comienzo del movimiento.
const LONGEST: f32 = 1. / 30.;
/// Cuánto tarda algo en aparecer y en irse.
const SHOW: f32 = 0.18;
const HIDE: f32 = 0.12;
/// Cuánto tarda en irse una página y en llegar la siguiente.
const LEAVE: f32 = 0.08;
const ENTER: f32 = 0.26;
/// Lo que se ve de una página cuando deja su lugar a la siguiente. Si se borrara del
/// todo, el fondo quedaría solo un instante y se notaría como un destello.
const SWAP: f32 = 0.25;
/// Rapidez con que se desliza una marca: llega en unos 250 ms.
const PULL: f32 = 24.;

/// El cuadro que se está dibujando.
pub(super) struct Beat {
    now: Instant,
    /// Algo sigue en movimiento: hace falta otro cuadro.
    pub(super) moving: bool,
}

impl Beat {
    pub(super) fn new(now: Instant) -> Self {
        Self { now, moving: false }
    }
}

#[derive(Clone, Copy, Default)]
struct Clock(Option<Instant>);

impl Clock {
    /// Segundos desde el cuadro anterior; ninguno en el primero.
    fn lapse(&mut self, beat: &mut Beat) -> f32 {
        beat.moving = true;
        self.0
            .replace(beat.now)
            .map_or(0., |last| (beat.now - last).as_secs_f32().min(LONGEST))
    }
}

/// Llega rápido y frena de a poco.
fn ease(k: f32) -> f32 {
    1. - (1. - k).powi(3)
}

/// Un número que va hacia su destino como un resorte que no rebota. Conserva su
/// velocidad si el destino cambia.
#[derive(Clone, Copy)]
pub(super) struct Spring {
    at: f32,
    speed: f32,
    clock: Clock,
}

impl Spring {
    pub(super) fn new(at: f32) -> Self {
        Self {
            at,
            speed: 0.,
            clock: Clock::default(),
        }
    }

    /// Dónde está en este cuadro, camino a `to`.
    pub(super) fn toward(&mut self, to: f32, beat: &mut Beat) -> f32 {
        let far = self.at - to;
        if far.abs() < 0.002 && self.speed.abs() < 0.05 {
            *self = Self::new(to);
            return to;
        }
        let dt = self.clock.lapse(beat);
        let push = self.speed + PULL * far;
        let left = (-PULL * dt).exp();
        self.at = to + (far + push * dt) * left;
        self.speed = (self.speed - PULL * push * dt) * left;
        self.at
    }
}

/// Algo que aparece y se va. Recuerda lo último que mostró para poder despedirlo.
pub(super) struct Shown<T> {
    last: Option<T>,
    k: f32,
    clock: Clock,
}

impl<T> Default for Shown<T> {
    fn default() -> Self {
        Self {
            last: None,
            k: 0.,
            clock: Clock::default(),
        }
    }
}

impl<T: Clone> Shown<T> {
    /// Lo que hay que dibujar en este cuadro y cuánto se ve, de 0 a 1.
    pub(super) fn step(&mut self, wanted: Option<T>, beat: &mut Beat) -> Option<(T, f32)> {
        let open = wanted.is_some();
        if open {
            self.last = wanted;
        }
        if self.last.is_some() && self.k != f32::from(u8::from(open)) {
            let dt = self.clock.lapse(beat);
            let by = if open { dt / SHOW } else { -dt / HIDE };
            self.k = (self.k + by).clamp(0., 1.);
        } else {
            self.clock = Clock::default();
        }
        if !open && self.k == 0. {
            self.last = None;
        }
        self.last.clone().map(|last| (last, ease(self.k)))
    }

    /// Cuánto se ve; 0 si no hay nada.
    pub(super) fn alpha(&self) -> f32 {
        ease(self.k)
    }
}

/// El paso de una página a otra: la anterior se desvanece en su lugar y la nueva llega
/// desde el lado hacia el que se avanza.
pub(super) struct Turn<T> {
    leaving: Option<T>,
    /// Lo que se veía y lo corrida que estaba la página al empezar a irse.
    from: (f32, f32),
    /// Cuánto se ve al empezar a llegar.
    base: f32,
    /// Hacia dónde se avanza: 1 si la nueva va después, −1 si va antes.
    side: f32,
    k: f32,
    clock: Clock,
}

impl<T> Turn<T> {
    /// Una página que ya está en su lugar.
    pub(super) fn settled() -> Self {
        Self {
            k: 1.,
            ..Self::entering()
        }
    }

    /// Una página que llega sin que otra se vaya.
    pub(super) fn entering() -> Self {
        Self {
            leaving: None,
            from: (0., 0.),
            base: 0.,
            side: 1.,
            k: 0.,
            clock: Clock::default(),
        }
    }

    pub(super) fn go(&mut self, old: T, forward: bool) {
        // Si todavía se va una página, se elige otra sin haber visto la anterior.
        if self.leaving.is_none() {
            self.from = self.place();
            self.leaving = Some(old);
            self.k = 0.;
        }
        self.side = if forward { 1. } else { -1. };
    }

    pub(super) fn leaving(&self) -> Option<&T> {
        self.leaving.as_ref()
    }

    /// Cuánto se ve la página dibujada, y cuánto le falta para llegar, de −1 a 1.
    pub(super) fn place(&self) -> (f32, f32) {
        if self.leaving.is_some() {
            let (seen, shift) = self.from;
            return (seen + (SWAP - seen) * self.k, shift);
        }
        let k = ease(self.k);
        (self.base + (1. - self.base) * k, self.side * (1. - k))
    }

    pub(super) fn step(&mut self, beat: &mut Beat) {
        if self.leaving.is_none() && self.k == 1. {
            self.clock = Clock::default();
            return;
        }
        let dt = self.clock.lapse(beat);
        let long = if self.leaving.is_some() { LEAVE } else { ENTER };
        self.k = (self.k + dt / long).min(1.);
        if self.leaving.is_some() && self.k == 1. {
            self.leaving = None;
            self.base = SWAP;
            self.k = 0.;
            // La página nueva cuenta desde su primer cuadro.
            self.clock = Clock::default();
        }
    }
}

/// A píxeles enteros de la pantalla: Windows coloca las letras en filas enteras, y a
/// media fila el texto temblaría respecto de su tarjeta.
pub(super) fn snap(at: f32, window: &Window) -> Pixels {
    let scale = window.scale_factor();
    px((at * scale).round() / scale)
}

/// Cuánto cubre la marca a la opción `i`: 1 si está encima, 0 si no la toca.
pub(super) fn near(at: f32, i: usize) -> f32 {
    (1. - (at - i as f32).abs()).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Repite un paso cada 8 ms hasta que nada se mueva y devuelve cuánto tardó.
    fn play(mut step: impl FnMut(&mut Beat)) -> Duration {
        let start = Instant::now();
        let mut now = start;
        loop {
            let mut beat = Beat::new(now);
            step(&mut beat);
            if !beat.moving {
                return now - start;
            }
            now += Duration::from_millis(8);
            assert!(now - start < Duration::from_secs(2), "no termina");
        }
    }

    #[test]
    fn la_marca_llega_sin_pasarse_y_no_salta_si_cambia_de_destino() {
        let mut spring = Spring::new(0.);
        let mut last = 0.;
        let took = play(|beat| {
            let at = spring.toward(4., beat);
            assert!(at >= last && at <= 4.);
            last = at;
        });
        assert_eq!(last, 4.);
        assert!(took > Duration::from_millis(150) && took < Duration::from_millis(500));

        let start = Instant::now();
        let mut spring = Spring::new(0.);
        for i in 0..8 {
            last = spring.toward(4., &mut Beat::new(start + Duration::from_millis(i * 8)));
        }
        let back = spring.toward(0., &mut Beat::new(start + Duration::from_millis(64)));
        assert!((back - last).abs() < 0.6, "{last} {back}");
    }

    #[test]
    fn un_cuadro_lento_no_se_come_el_movimiento() {
        let start = Instant::now();
        let mut shown = Shown::default();
        shown.step(Some(()), &mut Beat::new(start));
        let late = &mut Beat::new(start + Duration::from_secs(1));
        assert!(shown.step(Some(()), late).unwrap().1 < 0.6);
    }

    #[test]
    fn lo_que_se_cierra_se_despide_y_deja_de_dibujarse() {
        let mut shown = Shown::default();
        play(|beat| _ = shown.step(Some("menú"), beat));
        assert_eq!(shown.alpha(), 1.);
        let mut faded = false;
        play(|beat| {
            faded |= matches!(shown.step(None, beat), Some(("menú", k)) if k < 1.);
        });
        assert!(faded);
        assert_eq!(shown.step(None, &mut Beat::new(Instant::now())), None);
    }

    #[test]
    fn la_pagina_nueva_espera_a_que_se_vaya_la_anterior() {
        let mut turn = Turn::entering();
        play(|beat| turn.step(beat));
        assert_eq!(turn.place(), (1., 0.));

        turn.go("a", false);
        // Otra elección mientras se va: la que se dibuja sigue siendo la misma.
        turn.go("b", true);
        assert_eq!(turn.leaving(), Some(&"a"));
        assert_eq!(turn.place(), (1., 0.));
        let mut entered = false;
        play(|beat| {
            turn.step(beat);
            if turn.leaving().is_none() && !entered {
                entered = true;
                // Llega desde abajo, tan tenue como se fue la otra.
                assert_eq!(turn.place(), (SWAP, 1.));
            }
        });
        assert!(entered);
        assert_eq!(turn.place(), (1., 0.));
    }
}
