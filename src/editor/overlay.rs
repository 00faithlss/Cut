//! El teclado y el mouse que se ven sobre el clip. Los dibuja el mismo compositor que los
//! textos, así la vista previa y la exportación quedan iguales.
use windows::{
    Win32::Graphics::{
        Direct2D::{
            Common::D2D_RECT_F, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE,
            D2D1_ROUNDED_RECT, ID2D1RenderTarget, ID2D1SolidColorBrush,
        },
        DirectWrite::{
            DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        },
    },
    core::Interface,
};

use super::{
    clip::Clip,
    items::Font,
    model::Edit,
    text::{Picture, Writer, solid},
};
use crate::lang::{Label, same, text};
use crate::{
    keys::{self, Presses, bit},
    replay::Result,
};

/// Qué pasa con las pulsaciones grabadas con el clip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Show {
    /// Se dibujan sobre el video.
    #[default]
    On,
    Off,
    /// No se dibujan: el archivo nuevo las lleva aparte, como el original.
    Apart,
}

/// Cómo se muestran las teclas y el mouse en un montaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Overlay {
    pub show: Show,
    /// Solo las teclas de moverse y las que las rodean.
    pub compact: bool,
    /// Índice en [`UNITS`].
    pub size: usize,
    /// Índice en [`SPOTS`].
    pub spot: usize,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            show: Show::On,
            compact: false,
            size: 1,
            spot: 3,
        }
    }
}

/// Lado de una tecla, en partes del lado corto de la imagen: en un video vertical se ve
/// igual de grande.
pub const UNITS: [(f64, Label); 3] = [
    (0.034, text("Chico", "Small")),
    (0.044, text("Mediano", "Medium")),
    (0.056, text("Grande", "Large")),
];

/// Tres columnas arriba y tres abajo.
pub const SPOTS: [Label; 6] = [
    text("Arriba a la izquierda", "Top left"),
    text("Arriba al centro", "Top center"),
    text("Arriba a la derecha", "Top right"),
    text("Abajo a la izquierda", "Bottom left"),
    text("Abajo al centro", "Bottom center"),
    text("Abajo a la derecha", "Bottom right"),
];

/// El teclado con unas teclas pulsadas, listo para dibujar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Board {
    compact: bool,
    pressed: u32,
    /// Lado de una tecla, en píxeles.
    unit: u32,
}

impl Board {
    /// Ancho y alto del dibujo, en píxeles.
    fn size(&self) -> (u32, u32) {
        let (right, bottom) = extent(&cells(self.compact));
        let unit = self.unit as f32;
        (
            ((right + APART + MOUSE_WIDE) * unit).ceil() as u32,
            (bottom * unit).ceil() as u32,
        )
    }
}

/// Hasta dónde llega el teclado, en lados de tecla.
fn extent(cells: &[Cell]) -> (f32, f32) {
    cells.iter().fold((0., 0.), |(right, bottom), cell| {
        (right.max(cell.x + cell.wide), bottom.max(cell.y + 1.))
    })
}

impl Overlay {
    pub fn board(&self, pressed: u32, canvas: (u32, u32)) -> Board {
        let short = f64::from(canvas.0.min(canvas.1));
        let shown = cells(self.compact)
            .iter()
            .fold(MOUSE, |all, cell| all | bit(cell.key));
        Board {
            compact: self.compact,
            // Una tecla que no se ve no obliga a dibujar otra vez.
            pressed: pressed & shown,
            unit: (short * UNITS[self.size.min(UNITS.len() - 1)].0)
                .round()
                .max(3.) as u32,
        }
    }

    /// Un ejemplo con algunas teclas pulsadas: correr hacia adelante y disparar.
    pub fn sample(&self, canvas: (u32, u32)) -> Board {
        self.board(bit(0x10) | bit(b'W') | LEFT, canvas)
    }

    /// Esquina superior izquierda de un dibujo, en píxeles.
    pub fn corner(&self, canvas: (u32, u32), drawn: (u32, u32)) -> (f64, f64) {
        let spot = self.spot.min(SPOTS.len() - 1);
        let margin = f64::from(canvas.0.min(canvas.1)) * 0.03;
        let along = |place: usize, last: usize, canvas: u32, drawn: u32| {
            let free = f64::from(canvas) - f64::from(drawn) - 2. * margin;
            (margin + free * place as f64 / last as f64).round()
        };
        (
            along(spot % 3, 2, canvas.0, drawn.0),
            along(spot / 3, 1, canvas.1, drawn.1),
        )
    }

    /// Dónde queda el dibujo, en fracciones de la imagen.
    pub fn area(&self, canvas: (u32, u32)) -> (f64, f64, f64, f64) {
        let drawn = self.board(0, canvas).size();
        let (left, top) = self.corner(canvas, drawn);
        let (w, h) = (f64::from(canvas.0), f64::from(canvas.1));
        (
            left / w,
            top / h,
            f64::from(drawn.0) / w,
            f64::from(drawn.1) / h,
        )
    }

    /// Lo que hay que dibujar en un instante del clip, si se muestra algo.
    pub fn at(self, clip: &Clip, time: f64) -> Option<(Self, u32)> {
        (self.show == Show::On && !clip.presses.is_empty())
            .then(|| (self, keys::at(&clip.presses, time)))
    }
}

/// Las pulsaciones con los tiempos del montaje, para el archivo nuevo.
pub fn retimed<'a>(edit: &Edit, media: impl Fn(Option<usize>) -> Option<&'a Clip>) -> Presses {
    let origin = edit.span().0;
    let mut out = Presses::new();
    let mut push = |time: f64, state: u32| match out.last_mut() {
        Some(last) if last.1 == state => {}
        Some(last) if time - last.0 < 0.0005 => last.1 = state,
        _ => out.push((time, state)),
    };
    for seg in &edit.video {
        let presses = media(seg.media).map_or(&[][..], |clip| &clip.presses);
        push(seg.at - origin, keys::at(presses, seg.shown(seg.at)));
        if seg.hold.is_none() {
            for &(time, state) in presses {
                if time > seg.start && time < seg.end {
                    push(seg.at - origin + (time - seg.start) / seg.speed, state);
                }
            }
        }
        push(seg.until() - origin, 0);
    }
    if out.iter().all(|press| press.1 == 0) {
        out.clear();
    }
    out
}

const LEFT: u32 = bit(0x01);
const RIGHT: u32 = bit(0x02);
const MIDDLE: u32 = bit(0x04);
const BACK: u32 = bit(0x05);
const FORWARD: u32 = bit(0x06);
const MOUSE: u32 = LEFT | RIGHT | MIDDLE | BACK | FORWARD;

/// Una tecla, con su sitio en lados de tecla.
struct Cell {
    key: u8,
    name: String,
    x: f32,
    y: f32,
    wide: f32,
}

/// Separación entre teclas.
const SPACE: f32 = 0.1;

/// Las teclas con el ancho y el corrimiento de un teclado de verdad: cada fila empieza más a
/// la derecha que la de arriba, porque Tab, Caps y Shift son cada vez más largas.
fn cells(compact: bool) -> Vec<Cell> {
    // La tecla de la izquierda con su ancho, las letras y, al final, la barra espaciadora.
    type Row = (&'static [(u8, Label, f32)], &'static [u8]);
    const COMPACT: &[Row] = &[
        (&[(0x09, same("Tab"), 1.5)], b"QWER"),
        (&[(0x10, same("Shift"), 1.75)], b"ASDF"),
        (
            &[
                (0x11, same("Ctrl"), 1.5),
                (0x20, text("Espacio", "Space"), 4.25),
            ],
            b"",
        ),
    ];
    const FULL: &[Row] = &[
        (&[(0x1b, same("Esc"), 1.)], b"12345"),
        (&[(0x09, same("Tab"), 1.5)], b"QWERT"),
        (&[(0x14, same("Caps"), 1.75)], b"ASDFG"),
        (&[(0x10, same("Shift"), 2.25)], b"ZXCVB"),
        (
            &[
                (0x11, same("Ctrl"), 1.75),
                (0x12, same("Alt"), 1.5),
                (0x20, text("Espacio", "Space"), 4.),
            ],
            b"",
        ),
    ];
    let rows = if compact { COMPACT } else { FULL };
    let mut out = Vec::new();
    for (y, (named, letters)) in rows.iter().enumerate() {
        let mut from = 0.;
        let letters = letters
            .iter()
            .map(|letter| (*letter, char::from(*letter).to_string(), 1.));
        let named = named
            .iter()
            .map(|(key, name, wide)| (*key, name.get().to_string(), *wide));
        for (key, name, wide) in named.chain(letters) {
            // Una tecla de dos lados ocupa también la separación que habría entre dos.
            out.push(Cell {
                key,
                name,
                x: from * (1. + SPACE),
                y: y as f32 * (1. + SPACE),
                wide: wide * (1. + SPACE) - SPACE,
            });
            from += wide;
        }
    }
    out
}

/// Ancho del mouse, en lados de tecla; el alto sale del teclado, hasta un límite.
const MOUSE_WIDE: f32 = 2.;
const MOUSE_HIGH: f32 = 3.2;
/// Aire entre el teclado y el mouse, con sitio para los botones laterales.
const APART: f32 = 0.5;

const ACCENT: u32 = 0xFF5B14;
const INK: u32 = 0xFAFAF7;
const GROUND: u32 = 0x080808;

struct Pens {
    target: ID2D1RenderTarget,
    ground: ID2D1SolidColorBrush,
    edge: ID2D1SolidColorBrush,
    ink: ID2D1SolidColorBrush,
    on: ID2D1SolidColorBrush,
    dark: ID2D1SolidColorBrush,
    line: f32,
}

impl Pens {
    fn new(target: &ID2D1RenderTarget, unit: f32) -> Result<Self> {
        let brush =
            |color, alpha| unsafe { target.CreateSolidColorBrush(&solid(color, alpha), None) };
        Ok(Self {
            ground: brush(GROUND, 0.72)?,
            edge: brush(INK, 0.34)?,
            ink: brush(INK, 0.95)?,
            on: brush(ACCENT, 1.)?,
            dark: brush(GROUND, 1.)?,
            line: (unit * 0.035).max(1.),
            target: target.clone(),
        })
    }

    /// Una pieza con borde, apagada o encendida.
    fn piece(&self, rect: D2D_RECT_F, radius: f32, on: bool) {
        // El borde se dibuja a ambos lados de la línea: por dentro queda nítido.
        let half = self.line / 2.;
        let shape = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + half,
                top: rect.top + half,
                right: rect.right - half,
                bottom: rect.bottom - half,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            let fill = if on { &self.on } else { &self.ground };
            self.target.FillRoundedRectangle(&shape, fill);
            let edge = if on { &self.on } else { &self.edge };
            self.target
                .DrawRoundedRectangle(&shape, edge, self.line, None);
        }
    }

    fn mouse(&self, body: D2D_RECT_F, unit: f32, pressed: u32) {
        let (wide, high) = (body.right - body.left, body.bottom - body.top);
        let (middle, split) = ((body.left + body.right) / 2., body.top + high * 0.42);
        let radius = wide * 0.46;
        // Los laterales asoman por la izquierda, detrás del cuerpo.
        let side = |key: u32, from: f32| {
            let top = body.top + high * from;
            self.piece(
                D2D_RECT_F {
                    left: body.left - unit * 0.24,
                    top,
                    right: body.left + unit * 0.12,
                    bottom: top + high * 0.17,
                },
                unit * 0.08,
                pressed & key != 0,
            );
        };
        side(FORWARD, 0.44);
        side(BACK, 0.65);
        self.piece(body, radius, false);
        let shape = D2D1_ROUNDED_RECT {
            rect: body,
            radiusX: radius,
            radiusY: radius,
        };
        for (key, left, right) in [(LEFT, body.left, middle), (RIGHT, middle, body.right)] {
            if pressed & key != 0 {
                let half = D2D_RECT_F {
                    left,
                    top: body.top,
                    right,
                    bottom: split,
                };
                // El recorte deja del cuerpo solo la parte de ese botón.
                unsafe {
                    self.target
                        .PushAxisAlignedClip(&half, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.target.FillRoundedRectangle(&shape, &self.on);
                    self.target.PopAxisAlignedClip();
                }
            }
        }
        let line = |left: f32, top: f32, right: f32, bottom: f32| unsafe {
            let bar = D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            };
            self.target.FillRectangle(&bar, &self.edge);
        };
        let half = self.line / 2.;
        line(
            body.left + self.line,
            split - half,
            body.right - self.line,
            split + half,
        );
        line(
            middle - half,
            body.top + self.line,
            middle + half,
            split - half,
        );
        let wheel = D2D_RECT_F {
            left: middle - wide * 0.09,
            top: body.top + high * 0.12,
            right: middle + wide * 0.09,
            bottom: body.top + high * 0.31,
        };
        unsafe {
            let shape = D2D1_ROUNDED_RECT {
                rect: wheel,
                radiusX: wide * 0.09,
                radiusY: wide * 0.09,
            };
            // Opaca, para que se distinga con los dos botones encendidos.
            self.target.FillRoundedRectangle(&shape, &self.dark);
        }
        self.piece(wheel, wide * 0.09, pressed & MIDDLE != 0);
    }
}

/// Un teclado ya dibujado, con todo apagado y con todo encendido. Las teclas no se tapan
/// entre ellas, así que cada combinación se arma copiando solo las pulsadas: dibujarla
/// entera cada vez haría esperar a la captura.
pub struct Layers {
    compact: bool,
    unit: u32,
    off: Picture,
    on: Picture,
    /// El mouse con cada combinación de botones usada: sus piezas sí se tapan.
    mice: Vec<(u32, Picture)>,
}

/// Un rectángulo del dibujo, en píxeles: izquierda, arriba, derecha y abajo.
type Area = (usize, usize, usize, usize);

fn paste(from: &Picture, to: &mut Picture, (left, top, right, bottom): Area) {
    let row = to.width as usize * 4;
    let (right, bottom) = (right.min(to.width as usize), bottom.min(to.height as usize));
    for y in top..bottom {
        let span = y * row + left * 4..y * row + right * 4;
        to.data[span.clone()].copy_from_slice(&from.data[span]);
    }
}

impl Cell {
    fn rect(&self, unit: f32) -> D2D_RECT_F {
        D2D_RECT_F {
            left: (self.x * unit).round(),
            top: (self.y * unit).round(),
            right: ((self.x + self.wide) * unit).round(),
            bottom: ((self.y + 1.) * unit).round(),
        }
    }
}

impl Writer {
    /// El teclado con lo pulsado; reutiliza en `layers` lo que ya está dibujado.
    pub fn assemble(&self, board: &Board, layers: &mut Option<Layers>) -> Result<Picture> {
        let cells = cells(board.compact);
        let draw = |pressed, cells: &[Cell]| self.pieces(&Board { pressed, ..*board }, cells);
        if layers
            .as_ref()
            .is_none_or(|known| (known.compact, known.unit) != (board.compact, board.unit))
        {
            *layers = Some(Layers {
                compact: board.compact,
                unit: board.unit,
                off: draw(0, &cells)?,
                on: draw(!MOUSE, &cells)?,
                mice: Vec::new(),
            });
        }
        let layers = layers
            .as_mut()
            .ok_or(tr!("No hay teclado.", "There's no keyboard."))?;
        let mouse = board.pressed & MOUSE;
        if mouse != 0 && !layers.mice.iter().any(|(known, _)| *known == mouse) {
            layers.mice.push((mouse, draw(mouse, &[])?));
        }
        let mut picture = layers.off.clone();
        for cell in &cells {
            if board.pressed & bit(cell.key) != 0 {
                let rect = cell.rect(board.unit as f32);
                let area = (
                    rect.left as usize,
                    rect.top as usize,
                    rect.right as usize,
                    rect.bottom as usize,
                );
                paste(&layers.on, &mut picture, area);
            }
        }
        if let Some((_, drawn)) = layers.mice.iter().find(|(known, _)| *known == mouse) {
            let (width, height) = (picture.width as usize, picture.height as usize);
            // Todo lo que queda a la derecha de las teclas.
            let left = (extent(&cells).0 * board.unit as f32).round() as usize;
            paste(drawn, &mut picture, (left, 0, width, height));
        }
        Ok(picture)
    }

    /// El teclado y el mouse dibujados de una vez.
    pub fn board(&self, board: &Board) -> Result<Picture> {
        self.pieces(board, &cells(board.compact))
    }

    /// Las teclas de `drawn` y el mouse, en el lugar que tienen en el teclado completo.
    fn pieces(&self, board: &Board, drawn: &[Cell]) -> Result<Picture> {
        let unit = board.unit as f32;
        let (right, bottom) = extent(&cells(board.compact));
        let (width, height) = board.size();
        let letters = self.format(Font::Title, unit * 0.44)?;
        let words = self.format(Font::Title, unit * 0.34)?;
        for format in [&letters, &words] {
            unsafe { format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)? };
        }
        // En las teclas largas el nombre va a la izquierda, como en un teclado.
        let sides = self.format(Font::Title, unit * 0.34)?;
        unsafe {
            sides.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            sides.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        }
        let data = self.surface(width, height, |target| {
            let pens = Pens::new(&target.cast()?, unit)?;
            for cell in drawn {
                let rect = cell.rect(unit);
                let on = board.pressed & bit(cell.key) != 0;
                pens.piece(rect, unit * 0.2, on);
                let name: Vec<u16> = cell.name.encode_utf16().collect();
                let side = cell.wide > 1.4 && cell.key != 0x20;
                let format = match name.len() {
                    1 => &letters,
                    _ if side => &sides,
                    _ => &words,
                };
                let rect = D2D_RECT_F {
                    left: rect.left + if side { unit * 0.24 } else { 0. },
                    ..rect
                };
                unsafe {
                    target.DrawText(
                        &name,
                        format,
                        &rect,
                        if on { &pens.dark } else { &pens.ink },
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            let high = bottom.min(MOUSE_HIGH) * unit;
            let left = (right + APART) * unit;
            let top = (height as f32 - high).max(0.);
            pens.mouse(
                D2D_RECT_F {
                    left,
                    top,
                    right: left + MOUSE_WIDE * unit,
                    bottom: top + high,
                },
                unit,
                board.pressed,
            );
            Ok(())
        })?;
        Ok(Picture {
            width,
            height,
            halo: 0,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = bit(b'W');

    #[test]
    fn cada_tecla_se_ve_una_vez_y_las_filas_van_en_escalera() {
        for compact in [false, true] {
            let cells = cells(compact);
            let mut seen = 0;
            for cell in &cells {
                assert_ne!(bit(cell.key), 0, "{}", cell.name);
                assert_eq!(seen & bit(cell.key), 0, "{}", cell.name);
                seen |= bit(cell.key);
            }
            // Todo lo que se registra tiene dónde verse.
            assert!(compact || seen | MOUSE == u32::MAX);
            for (at, cell) in cells.iter().enumerate() {
                for other in &cells[at + 1..] {
                    let apart = other.y != cell.y || other.x >= cell.x + cell.wide;
                    assert!(apart, "{} tapa a {}", cell.name, other.name);
                }
            }
            // Q, A y Z bajan en escalera; la barra llega hasta el final.
            let x = |key: u8| cells.iter().find(|c| c.key == key).map(|c| c.x);
            assert!(x(b'Q') < x(b'A'));
            assert!(compact || x(b'1') < x(b'Q') && x(b'A') < x(b'Z'));
            let last = cells.last().unwrap();
            assert!((last.x + last.wide - extent(&cells).0).abs() < 0.001);
        }
    }

    #[test]
    fn el_teclado_enciende_lo_pulsado_y_cabe_en_la_imagen() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let orange = |picture: &Picture| {
            let pixels = picture.data.as_chunks::<4>().0.iter();
            pixels.filter(|p| **p == [0x14, 0x5B, 0xFF, 0xFF]).count()
        };
        for canvas in [(1920, 1080), (1080, 1920), (426, 240)] {
            for size in 0..UNITS.len() {
                for spot in 0..SPOTS.len() {
                    let overlay = Overlay {
                        size,
                        spot,
                        ..Overlay::default()
                    };
                    let idle = writer.board(&overlay.board(0, canvas)).unwrap();
                    let drawn = (idle.width, idle.height);
                    let (left, top) = overlay.corner(canvas, drawn);
                    assert!(left >= 0. && top >= 0.);
                    assert!(left + f64::from(drawn.0) <= f64::from(canvas.0));
                    assert!(top + f64::from(drawn.1) <= f64::from(canvas.1));
                    assert_eq!(orange(&idle), 0);
                }
            }
        }
        let overlay = Overlay::default();
        let lit = |state| orange(&writer.board(&overlay.board(state, (1920, 1080))).unwrap());
        assert!(lit(W) > 800);
        assert!(lit(W | LEFT) > lit(W));
        for key in [LEFT, RIGHT, MIDDLE, BACK, FORWARD] {
            assert!(lit(key) > 40, "{key:x}");
        }
        // En el compacto no hay números: pulsarlos no cambia el dibujo.
        let compact = Overlay {
            compact: true,
            ..overlay
        };
        let size = (1920, 1080);
        assert_eq!(compact.board(bit(b'1'), size), compact.board(0, size));
    }

    #[test]
    fn armar_el_teclado_por_partes_da_el_mismo_dibujo() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let mut layers = None;
        let mut random = 0x40529u32;
        for canvas in [(1920, 1080), (2560, 1440), (1080, 1920), (426, 240)] {
            for size in 0..UNITS.len() {
                for compact in [false, true] {
                    let overlay = Overlay {
                        size,
                        compact,
                        ..Overlay::default()
                    };
                    for _ in 0..12 {
                        random ^= random << 13;
                        random ^= random >> 17;
                        random ^= random << 5;
                        for pressed in [0, u32::MAX, random, random & MOUSE, random & !MOUSE] {
                            let board = overlay.board(pressed, canvas);
                            let whole = writer.board(&board).unwrap();
                            let parts = writer.assemble(&board, &mut layers).unwrap();
                            assert_eq!((whole.width, whole.height), (parts.width, parts.height));
                            assert!(whole.data == parts.data, "{canvas:?} {board:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "Mide tiempos: cargo test --release -- --ignored --nocapture"]
    fn cuanto_tarda_una_combinacion_nueva() {
        let _com = crate::com::Mta::enter().unwrap();
        let writer = Writer::new().unwrap();
        let mut layers = None;
        for canvas in [(1920, 1080), (3840, 2160)] {
            let boards: Vec<_> = (0..200u32)
                .map(|n| Overlay::default().board(n.wrapping_mul(0x9E37_79B9), canvas))
                .collect();
            writer.assemble(&boards[0], &mut layers).unwrap();
            let time = |draw: &mut dyn FnMut(&Board) -> Result<Picture>| {
                let mut spent: Vec<_> = boards
                    .iter()
                    .map(|board| {
                        let start = std::time::Instant::now();
                        draw(board).unwrap();
                        start.elapsed()
                    })
                    .collect();
                spent.sort();
                (spent[100], spent[198])
            };
            println!(
                "{canvas:?}: entero {:?}, por partes {:?} (mediana y percentil 99)",
                time(&mut |board| writer.board(board)),
                time(&mut |board| writer.assemble(board, &mut layers))
            );
        }
    }

    #[test]
    fn cada_posicion_queda_donde_dice_su_nombre() {
        let (canvas, drawn) = ((1920, 1080), (400, 200));
        for (spot, name) in SPOTS.iter().map(|name| name.get()).enumerate() {
            let overlay = Overlay {
                spot,
                ..Overlay::default()
            };
            let (left, top) = overlay.corner(canvas, drawn);
            let (x, y) = (left + 200. - 960., top + 100. - 540.);
            assert_eq!(name.starts_with("Arriba"), y < 0., "{name}");
            assert_eq!(name.ends_with("izquierda"), x < 0., "{name}");
            assert_eq!(name.ends_with("derecha"), x > 0., "{name}");
        }
    }

    #[test]
    fn las_pulsaciones_siguen_los_cortes_y_la_velocidad() {
        let clip = Clip {
            presses: vec![(0., W), (3., 0), (5., LEFT), (6., 0)],
            ..Clip::blank(10.)
        };
        let mut edit = Edit::fresh(10., 0);
        let whole = edit.video[0];
        let seg = |at, start, end, speed| super::super::model::Seg {
            at,
            start,
            end,
            speed,
            ..whole
        };
        edit.video = vec![seg(2., 2., 4., 1.), seg(5., 5., 7., 0.5)];
        let presses = retimed(&edit, |_| Some(&clip));
        // El hueco del principio se exporta en negro y sin teclas.
        assert_eq!(presses, [(2., W), (3., 0), (5., LEFT), (7., 0)]);
        // Con la imagen congelada se queda lo que se pulsaba en ese instante.
        edit.video = vec![super::super::model::Seg {
            hold: Some(5.5),
            ..seg(0., 0., 2., 1.)
        }];
        assert_eq!(retimed(&edit, |_| Some(&clip)), [(0., LEFT), (2., 0)]);
        edit.video = vec![seg(0., 7., 9., 1.)];
        assert!(retimed(&edit, |_| Some(&clip)).is_empty());
    }
}
