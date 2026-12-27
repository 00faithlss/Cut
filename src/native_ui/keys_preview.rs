//! Vista previa del teclado en Ajustes: el mismo dibujo que queda en los clips, en su
//! tamaño y lugar.
use super::{
    Studio,
    theme::{Theme, hex, hexa, px},
};
use crate::{
    editor::{
        overlay::{Overlay, UNITS},
        text::Writer,
    },
    replay::Result,
};
use gpui::{prelude::*, *};
use std::sync::Arc;

/// Los clips siempre salen en 16:9.
const CLIP: (u32, u32) = (1920, 1080);
const WIDE: f32 = 480.;
const HIGH: f32 = 270.;
/// Al doble de como se ve en una pantalla al 100 %, para que siga nítido en las demás.
const DRAWN: (u32, u32) = (960, 540);

/// Un dibujo por forma y tamaño; moverlo de lugar no obliga a dibujarlo otra vez.
#[derive(Default)]
pub(super) struct Boards {
    asked: bool,
    images: Vec<Arc<RenderImage>>,
}

impl Boards {
    fn get(&self, look: Overlay) -> Option<Arc<RenderImage>> {
        self.images.get(index(look)).cloned()
    }
}

fn index(look: Overlay) -> usize {
    usize::from(look.compact) * UNITS.len() + look.size.min(UNITS.len() - 1)
}

fn draw() -> Result<Vec<Arc<RenderImage>>> {
    let _com = crate::com::Mta::enter()?;
    let writer = Writer::new()?;
    let mut images = Vec::new();
    for compact in [false, true] {
        for size in 0..UNITS.len() {
            let look = Overlay {
                compact,
                size,
                ..Overlay::default()
            };
            let mut picture = writer.board(&look.sample(DRAWN))?;
            // GPUI espera el color sin multiplicar por la opacidad.
            for [b, g, r, a] in picture.data.as_chunks_mut::<4>().0 {
                if *a > 0 {
                    for color in [b, g, r] {
                        *color = (u32::from(*color) * 255 / u32::from(*a)).min(255) as u8;
                    }
                }
            }
            let image = image::RgbaImage::from_raw(picture.width, picture.height, picture.data)
                .ok_or(tr!(
                    "El dibujo del teclado está incompleto.",
                    "The keyboard drawing is incomplete."
                ))?;
            images.push(Arc::new(RenderImage::new(vec![image::Frame::new(image)])));
        }
    }
    Ok(images)
}

impl Studio {
    pub(super) fn keys_preview(&mut self, th: &Theme, cx: &mut Context<Self>) -> Div {
        if !self.boards.asked {
            self.boards.asked = true;
            let work = cx.background_spawn(async { draw().map_err(|error| error.to_string()) });
            cx.spawn(async move |this, cx| {
                let drawn = work.await;
                let _ = this.update(cx, |this, cx| {
                    match drawn {
                        Ok(images) => this.boards.images = images,
                        Err(error) => crate::log_warn!("Vista previa del teclado: {error}"),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let look = self.prefs.keys_look;
        let (left, top, wide, high) = look.area(CLIP);
        let keys = self.boards.get(look).map(|image| {
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let _ = window.paint_image(bounds, Corners::default(), image, 0, false);
                },
            )
            .absolute()
            .left(relative(left as f32))
            .top(relative(top as f32))
            .w(relative(wide as f32))
            .h(relative(high as f32))
        });
        // Una partida de mentira, igual en los dos temas: el teclado deja ver lo de atrás.
        let aim = || div().absolute().bg(hexa(0xFAFAF7, 0.7));
        div()
            .relative()
            .w(px(WIDE))
            .h(px(HIGH))
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(th.line)
            .bg(linear_gradient(
                180.,
                linear_color_stop(hex(0x6B7F8C), 0.),
                linear_color_stop(hex(0x2C3230), 1.),
            ))
            .child(
                aim()
                    .left(px(WIDE / 2. - 6.))
                    .top(px(HIGH / 2. - 0.5))
                    .w(px(12.))
                    .h(px(1.)),
            )
            .child(
                aim()
                    .left(px(WIDE / 2. - 0.5))
                    .top(px(HIGH / 2. - 6.))
                    .w(px(1.))
                    .h(px(12.)),
            )
            .children(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::{Boards, CLIP, Overlay, UNITS, draw};

    #[test]
    fn hay_un_dibujo_con_la_forma_de_cada_opcion() {
        let boards = Boards {
            asked: true,
            images: draw().unwrap(),
        };
        for compact in [false, true] {
            for size in 0..UNITS.len() {
                let look = Overlay {
                    compact,
                    size,
                    ..Overlay::default()
                };
                let drawn = boards.get(look).unwrap().size(0);
                let (_, _, wide, high) = look.area(CLIP);
                let shape = wide * f64::from(CLIP.0) / (high * f64::from(CLIP.1));
                let ours = f64::from(drawn.width.0) / f64::from(drawn.height.0);
                assert!((shape / ours - 1.).abs() < 0.02, "{compact} {size}");
            }
        }
        assert_eq!(boards.images.len(), 2 * UNITS.len());
    }
}
