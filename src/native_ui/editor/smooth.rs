//! Smooth scrolling: the wheel moves a target and every frame covers part of the way.
use super::Editor;
use gpui::*;
use std::time::Instant;

#[derive(Default)]
pub struct Glide {
    pub target: Option<f32>,
    tick: Option<Instant>,
}

impl Glide {
    /// Next position of something that is at `current` and can go from `min` to `max`.
    fn step(&mut self, current: f32, min: f32, max: f32, now: Instant) -> Option<f32> {
        let Some(target) = self.target.map(|t| t.clamp(min, max)) else {
            self.tick = None;
            return None;
        };
        let dt = self
            .tick
            .map_or(1. / 60., |tick| (now - tick).as_secs_f32().min(0.05));
        let next = current + (target - current) * (1. - (-dt * 16.).exp());
        if (target - next).abs() < 0.5 {
            *self = Self::default();
            return Some(target);
        }
        self.tick = Some(now);
        Some(next)
    }
}

/// What scrolls vertically.
#[derive(Clone, Copy)]
pub enum Pane {
    Lanes,
    Side,
    Sheet,
}

pub fn sideways(event: &ScrollWheelEvent, window: &Window) -> bool {
    let delta = event.delta.pixel_delta(window.line_height());
    event.modifiers.shift || delta.x.abs() > delta.y.abs()
}

impl Editor {
    fn pane(&mut self, pane: Pane) -> (ScrollHandle, &mut Glide) {
        match pane {
            Pane::Lanes => (self.lanes_scroll.clone(), &mut self.glide_lanes),
            Pane::Side => (self.side_scroll.clone(), &mut self.glide_side),
            Pane::Sheet => (self.sheet_scroll.clone(), &mut self.glide_sheet),
        }
    }

    pub(super) fn wheel(
        &mut self,
        pane: Pane,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
        let (handle, glide) = self.pane(pane);
        let from = glide.target.unwrap_or(f32::from(handle.offset().y));
        let max = f32::from(handle.max_offset().height);
        glide.target = Some((from + delta).clamp(-max, 0.));
        cx.notify();
    }

    pub(super) fn reset_scroll(&mut self, pane: Pane) {
        let (handle, glide) = self.pane(pane);
        *glide = Glide::default();
        handle.set_offset(Point::default());
    }

    /// One frame of every scroll in motion.
    pub(super) fn animate_scroll(&mut self, window: &mut Window) {
        let now = Instant::now();
        let max = self.max_scroll_x();
        if let Some(x) = self.glide_x.step(self.scroll_x, 0., max, now) {
            self.scroll_x = x;
        }
        let mut moving = self.glide_x.target.is_some();
        for pane in [Pane::Lanes, Pane::Side, Pane::Sheet] {
            let (handle, glide) = self.pane(pane);
            let mut offset = handle.offset();
            let max = f32::from(handle.max_offset().height);
            if let Some(y) = glide.step(f32::from(offset.y), -max, 0., now) {
                offset.y = px(y);
                handle.set_offset(offset);
            }
            moving |= glide.target.is_some();
        }
        if moving {
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::time::Duration;

    #[test]
    fn el_scroll_avanza_sin_saltos_y_se_detiene_en_su_destino() {
        let mut glide = Glide {
            target: Some(-500.),
            tick: None,
        };
        let mut now = Instant::now();
        let mut at = 0.;
        while let Some(next) = glide.step(at, -300., 0., now) {
            assert!(next < at && at - next < 100.);
            at = next;
            now += Duration::from_millis(16);
        }
        // El destino no pasa del final.
        assert_eq!(at, -300.);
        assert!(glide.target.is_none());
    }
}
