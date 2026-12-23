//! Las ondas de audio: picos medidos sobre el sonido que se guarda, con una escala
//! común para el replay, los medidores y el Editor.
use std::{collections::VecDeque, time::Duration};

/// Un bloque de audio (1024 muestras a 48 kHz) dura 21,3 ms.
const BLOCKS_PER_SECOND: f64 = 48_000. / 1024.;
/// Tramos en que se divide el replay al enviarlo a la ventana.
const TAPE: u64 = 240;
/// Tramos de un medidor y bloques que resume cada uno: unos 2,4 segundos en total.
pub const CELLS: usize = 56;
const CELL: u64 = 2;
/// Retraso normal del mezclador; más que esto es una fuente que dejó de sonar.
const LATE: u64 = 24;
/// El limitador no deja pasar picos más altos (-3 dBFS).
const CEILING: f32 = 0.708;

pub fn blocks(time: Duration) -> f64 {
    time.as_secs_f64() * BLOCKS_PER_SECOND
}

/// Altura con que se dibuja un pico: lo suave se ve y lo fuerte no se aplasta arriba.
pub fn height(peak: f32) -> f32 {
    let height = (peak / CEILING).clamp(0., 1.).powf(0.6);
    if height < 0.03 { 0. } else { height }
}

/// Resume varios picos seguidos: un golpe corto se nota y un pasaje parejo no llena todo.
pub fn summary(peaks: impl Iterator<Item = f32>) -> f32 {
    let (mut top, mut sum, mut count) = (0f32, 0f32, 0u32);
    for peak in peaks {
        top = top.max(peak);
        sum += peak;
        count += 1;
    }
    (top + sum / count.max(1) as f32) / 2.
}

/// El pico de cada bloque, sin huecos, hasta el bloque `end`.
#[derive(Clone)]
pub struct Wave {
    peaks: VecDeque<f32>,
    end: u64,
    keep: usize,
}

impl Default for Wave {
    fn default() -> Self {
        Self::lasting(CELLS * CELL as usize + LATE as usize)
    }
}

impl Wave {
    fn lasting(keep: usize) -> Self {
        Self {
            peaks: VecDeque::new(),
            end: 0,
            keep,
        }
    }

    pub fn replay(retain: Duration) -> Self {
        Self::lasting(blocks(retain) as usize + LATE as usize)
    }

    pub fn clear(&mut self) {
        self.peaks.clear();
    }

    /// Completa con silencio los bloques que no llegaron antes de `end`.
    pub fn advance(&mut self, end: u64) {
        if end <= self.end {
            return;
        }
        let missing = (end - self.end).min(self.keep as u64) as usize;
        self.peaks.extend(std::iter::repeat_n(0., missing));
        self.end = end;
        let extra = self.peaks.len().saturating_sub(self.keep);
        self.peaks.drain(..extra);
    }

    pub fn put(&mut self, block: u64, peak: f32) {
        self.advance(block + 1);
        if block + 1 == self.end
            && let Some(last) = self.peaks.back_mut()
        {
            *last = last.max(peak);
        }
    }

    /// Agrega los bloques de `other` que aún no tiene.
    pub fn follow(&mut self, other: &Self) {
        let new = other.end.saturating_sub(self.end);
        let start = other.peaks.len().saturating_sub(new as usize);
        self.advance(other.end - (other.peaks.len() - start) as u64);
        for (i, peak) in other.peaks.range(start..).enumerate() {
            self.put(other.end - (other.peaks.len() - start - i) as u64, *peak);
        }
    }

    fn span(&self, from: u64, to: u64) -> u8 {
        let first = self.end - self.peaks.len() as u64;
        let (from, to) = (from.max(first), to.min(self.end));
        if from >= to {
            return 0;
        }
        let range = (from - first) as usize..(to - first) as usize;
        (height(summary(self.peaks.range(range).copied())) * 255.).round() as u8
    }

    /// Lo último que sonó, del tramo más viejo al más nuevo.
    pub fn recent(&self, now: Duration) -> Vec<u8> {
        let now = blocks(now) as u64;
        let end = if now.saturating_sub(self.end) > LATE {
            now
        } else {
            self.end
        };
        // Solo tramos completos: así ninguno cambia después de aparecer.
        let last = end / CELL;
        (0..CELLS as u64)
            .map(|i| match (last + i).checked_sub(CELLS as u64) {
                Some(cell) => self.span(cell * CELL, (cell + 1) * CELL),
                None => 0,
            })
            .collect()
    }

    pub fn tape(&self, seconds: u64) -> Tape {
        let step = ((seconds as f64 * BLOCKS_PER_SECOND) as u64)
            .div_ceil(TAPE)
            .max(1);
        let last = self.end / step;
        let first = last.saturating_sub(TAPE - 1);
        Tape {
            end: self.end,
            step,
            first,
            spans: (first..=last)
                .map(|i| self.span(i * step, (i + 1) * step))
                .collect(),
        }
    }

    #[cfg(test)]
    pub fn loudest(&self) -> f64 {
        f64::from(self.peaks.iter().copied().fold(0., f32::max))
    }
}

/// El audio del replay, resumido para la ventana. Cada tramo cubre siempre los mismos
/// bloques, así que conserva su forma mientras se desplaza.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Tape {
    pub end: u64,
    step: u64,
    first: u64,
    spans: Vec<u8>,
}

impl Tape {
    /// Columnas de al menos `narrowest` segundos: cuándo empieza cada una, cuánto dura
    /// y su altura. El tiempo se cuenta en segundos desde que se inició el replay.
    pub fn columns(&self, narrowest: f64) -> (f64, Vec<(f64, f32)>) {
        if self.step == 0 {
            return (0., Vec::new());
        }
        let span = self.step as f64 / BLOCKS_PER_SECOND;
        let group = ((narrowest / span).ceil() as u64).max(1);
        let mut columns = Vec::new();
        let mut i = 0;
        while i < self.spans.len() {
            let column = (self.first + i as u64) / group;
            let next = (((column + 1) * group - self.first) as usize).min(self.spans.len());
            let height = summary(self.spans[i..next].iter().map(|v| f32::from(*v) / 255.));
            columns.push(((column * group) as f64 * span, height));
            i = next;
        }
        (group as f64 * span, columns)
    }

    pub fn end_seconds(&self) -> f64 {
        self.end as f64 / BLOCKS_PER_SECOND
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_columna_conserva_su_forma_mientras_avanza_el_replay() {
        let mut wave = Wave::replay(Duration::from_secs(30));
        for block in 0..2000 {
            wave.put(block, (block * 37 % 100) as f32 / 150.);
        }
        let (_, before) = wave.tape(30).columns(0.4);
        for block in 2000..2100 {
            wave.put(block, 0.2);
        }
        let (_, after) = wave.tape(30).columns(0.4);
        // Sin la primera, que puede estar cortada, ni la última, que aún se graba.
        let same = before[1..before.len() - 1]
            .iter()
            .filter(|old| after[1..].contains(old))
            .count();
        assert!(same > 50, "Solo {same} columnas iguales");
        assert!(
            before[1..before.len() - 1]
                .iter()
                .all(|(at, height)| after[1..].iter().all(|(t, h)| t != at || h == height))
        );
    }

    #[test]
    fn un_golpe_aparece_en_su_momento_y_el_resto_queda_en_silencio() {
        let mut wave = Wave::replay(Duration::from_secs(30));
        wave.advance(1000);
        wave.put(1000, 0.7);
        wave.advance(1400);
        let (width, columns) = wave.tape(30).columns(0.4);
        let loud: Vec<_> = columns.iter().filter(|(_, height)| *height > 0.).collect();
        let hit = 1000. / BLOCKS_PER_SECOND;
        assert_eq!(loud.len(), 1);
        assert!(loud[0].0 <= hit && hit < loud[0].0 + width);
    }

    #[test]
    fn una_fuente_que_calla_vacia_su_medidor() {
        let mut wave = Wave::default();
        for block in 0..500 {
            wave.put(block, 0.5);
        }
        let at = |block: f64| Duration::from_secs_f64(block / BLOCKS_PER_SECOND);
        assert!(wave.recent(at(505.)).iter().all(|cell| *cell > 0));
        assert!(wave.recent(at(700.)).iter().all(|cell| *cell == 0));
    }

    #[test]
    fn el_replay_sigue_a_la_mezcla_sin_perder_ni_repetir_bloques() {
        let (mut mix, mut replay) = (Wave::default(), Wave::replay(Duration::from_secs(60)));
        for block in 0..1000u64 {
            mix.put(block, block as f32);
            if block % 7 == 0 {
                replay.follow(&mix);
            }
        }
        replay.follow(&mix);
        assert_eq!(replay.end, 1000);
        assert!(replay.peaks.iter().enumerate().all(|(i, v)| *v == i as f32));
        // Tras una pausa larga queda silencio y la memoria sigue acotada.
        mix.put(1_000_000, 1.);
        replay.follow(&mix);
        assert_eq!(replay.end, 1_000_001);
        assert!(replay.peaks.len() <= replay.keep);
    }
}
