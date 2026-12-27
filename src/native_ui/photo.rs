//! Visor de pantallazos de la Biblioteca: ver, recortar, copiar y guardar el recorte
//! como una imagen nueva junto a la original.
use super::{
    Escape,
    theme::{self, Theme, hex, hexa, px},
    viewer::{
        Area, Handoff, Near, STEP_SIDE, inner_width, keycap, measure, step_button, step_side,
    },
    widgets::{self, cta, ghost, icon},
};
use crate::{
    library::{self, Entry, Local},
    photo::{Crop, Grip, Photo},
};
use gpui::{prelude::*, *};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// Cuánto dura "Copiado" en el botón.
const COPIED: Duration = Duration::from_secs(2);
/// Distancia a un borde del recorte desde la que se puede tomar.
const REACH: f32 = 12.;
/// Cuánto hay que arrastrar para empezar otro recorte: un clic suelto no lo borra.
const SLACK: f32 = 4.;

pub(super) enum PhotoEvent {
    Close,
    Reveal(PathBuf),
    Delete(PathBuf),
    /// El recorte nuevo.
    Saved(PathBuf),
    /// Pasar a lo anterior o, con `true`, a lo siguiente.
    Step(bool),
}

impl EventEmitter<PhotoEvent> for PhotoViewer {}

struct Grab {
    grip: Grip,
    /// Dónde se tomó, en la imagen y en la ventana.
    from: (f32, f32),
    at: Point<Pixels>,
    start: Crop,
    moved: bool,
}

pub(super) struct PhotoViewer {
    entry: Arc<Entry>,
    near: Near,
    /// Se llegó desde otro clip: el diálogo ya estaba en pantalla y no vuelve a entrar.
    stepped: bool,
    poster: Option<Arc<RenderImage>>,
    size: (u32, u32),
    owner: isize,
    light: bool,
    pub(super) focus: FocusHandle,
    photo: Option<Arc<Photo>>,
    /// La imagen al tamaño en que se ve: reducida por la GPU, el texto se ve dentado.
    shown: Option<((u32, u32), Arc<RenderImage>)>,
    fitting: bool,
    trash: Vec<Arc<RenderImage>>,
    area: Area,
    stage: Area,
    crop: Option<Crop>,
    grab: Option<Grab>,
    over: Grip,
    full: bool,
    saving: bool,
    copied: bool,
    copies: usize,
    error: Option<String>,
    today: Local,
}

impl PhotoViewer {
    pub(super) fn new(
        entry: Arc<Entry>,
        size: (u32, u32),
        crop: bool,
        light: bool,
        owner: isize,
        cx: &mut Context<Self>,
    ) -> Self {
        let path = entry.path.clone();
        let work = cx.background_spawn(async move {
            Photo::open(&path)
                .map(Arc::new)
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(photo) => {
                        // El archivo pudo cambiar desde que se listó.
                        if this.size != photo.size() {
                            this.size = photo.size();
                            this.crop = this.crop.map(|_| Crop::whole(this.size));
                        }
                        this.photo = Some(photo);
                    }
                    Err(error) => {
                        this.error = Some(trf!(
                            "No se pudo abrir el pantallazo. {error}",
                            "Couldn't open the screenshot. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            entry,
            near: Near::default(),
            stepped: false,
            poster: None,
            size,
            owner,
            light,
            focus: cx.focus_handle(),
            photo: None,
            shown: None,
            fitting: false,
            trash: Vec::new(),
            area: Area::default(),
            stage: Area::default(),
            crop: crop.then(|| Crop::whole(size)),
            grab: None,
            over: Grip::New,
            full: false,
            saving: false,
            copied: false,
            copies: 0,
            error: None,
            today: Local::now(),
        }
    }

    pub(super) fn path(&self) -> &PathBuf {
        &self.entry.path
    }

    pub(super) fn set_near(&mut self, near: Near, cx: &mut Context<Self>) {
        if self.near != near {
            self.near = near;
            cx.notify();
        }
    }

    /// Lo que recibe el visor que reemplaza a este.
    pub(super) fn handoff(&self) -> Handoff {
        Handoff {
            full: self.full,
            stage: self.stage.get(),
            poster: None,
        }
    }

    /// Sigue donde estaba el visor anterior, sin volver a entrar.
    pub(super) fn take_over(&mut self, from: Handoff) {
        self.stepped = true;
        self.full = from.full;
        self.stage.set(from.stage);
        self.poster = from.poster;
    }

    /// Cambiar de imagen a mitad de un recorte lo perdería.
    fn can_step(&self) -> bool {
        self.crop.is_none() && !self.saving
    }

    fn step(&mut self, ahead: bool, cx: &mut Context<Self>) {
        let there = if ahead {
            self.near.ahead
        } else {
            self.near.back
        };
        if there && self.can_step() {
            cx.emit(PhotoEvent::Step(ahead));
        }
    }

    pub(super) fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        if self.light != light {
            self.light = light;
            cx.notify();
        }
    }

    /// Las imágenes que siguen en la memoria de la ventana: GPUI no las suelta solas.
    pub(super) fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut images = std::mem::take(&mut self.trash);
        images.extend(self.shown.take().map(|(_, image)| image));
        images
    }

    pub(super) fn saving(&self) -> bool {
        self.saving
    }

    /// Pide la imagen al tamaño en que se va a dibujar. Mientras llega se ve la anterior.
    fn fit(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        let Some(photo) = self.photo.clone() else {
            return;
        };
        let (w, h) = photo.size();
        let want = (
            (width.round() as u32).clamp(1, w),
            (height.round() as u32).clamp(1, h),
        );
        if self.fitting || self.shown.as_ref().is_some_and(|(size, _)| *size == want) {
            return;
        }
        self.fitting = true;
        let work = cx.background_spawn(async move {
            let image = photo.fitted(want.0, want.1);
            Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
        });
        cx.spawn(async move |this, cx| {
            let image = work.await;
            let _ = this.update(cx, |this, cx| {
                this.fitting = false;
                this.poster = None;
                if let Some((_, old)) = this.shown.replace((want, image)) {
                    this.trash.push(old);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- acciones ----------

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            cx.emit(PhotoEvent::Close);
        }
    }

    fn toggle_crop(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.crop = match self.crop {
            Some(_) => None,
            None => Some(Crop::whole(self.size)),
        };
        self.grab = None;
        cx.notify();
    }

    fn toggle_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.full = !self.full;
        if window.is_fullscreen() != self.full {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// El recorte elegido, si deja algo fuera.
    fn chosen(&self) -> Option<Crop> {
        self.crop.filter(|crop| *crop != Crop::whole(self.size))
    }

    /// Copia lo que se ve: el recorte si hay uno, o la imagen completa.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.photo.clone() else {
            return;
        };
        let crop = self.chosen();
        let owner = self.owner;
        self.error = None;
        let work = cx.background_spawn(async move {
            match crop {
                Some(crop) => photo.cropped(crop).clipboard(),
                None => photo.clipboard(),
            }
            .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await.and_then(|image| {
                library::copy_image(owner, &image).map_err(|error| error.to_string())
            });
            let generation = this.update(cx, |this, cx| {
                this.copies += 1;
                this.copied = result.is_ok();
                if let Err(error) = result {
                    this.error = Some(trf!("No se pudo copiar. {error}", "Couldn't copy. {error}"));
                }
                cx.notify();
                this.copies
            });
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                if generation.is_ok_and(|generation| generation == this.copies) {
                    this.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Guarda el recorte junto al original, que no cambia.
    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(photo), Some(crop)) = (self.photo.clone(), self.chosen()) else {
            return;
        };
        if std::mem::replace(&mut self.saving, true) {
            return;
        }
        self.error = None;
        let path = self.entry.path.clone();
        let work = cx.background_spawn(async move {
            let directory = path.parent().unwrap_or(&path);
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let saved = photo
                .cropped(crop)
                .save(directory, &crate::library::trimmed_stem(&stem))
                .map_err(|error| error.to_string())?;
            // Sin la marca, el recorte de un pantallazo renombrado no saldría en la lista.
            if let Err(error) = crate::clip_space::adopt(&saved) {
                crate::log_warn!("No se pudo marcar el recorte: {error}");
            }
            Ok::<_, String>(saved)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(path) => {
                        crate::log_info!(
                            "Recorte de pantallazo guardado: {}.",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        );
                        cx.emit(PhotoEvent::Saved(path));
                    }
                    Err(error) => {
                        crate::log_warn!("No se pudo guardar el recorte del pantallazo: {error}");
                        this.error = Some(trf!(
                            "No se pudo guardar. {error}",
                            "Couldn't save. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            cx.emit(PhotoEvent::Delete(self.entry.path.clone()));
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        if mods.alt {
            return;
        }
        match (event.keystroke.key.as_str(), mods.control) {
            ("c", true) => self.copy(cx),
            ("s", true) | ("enter", false) if self.crop.is_some() => self.save(cx),
            ("r", false) => self.toggle_crop(cx),
            ("f", false) => self.toggle_full(window, cx),
            ("delete", false) => self.delete(cx),
            (key @ ("left" | "right"), false) => {
                if !event.is_held {
                    self.step(key == "right", cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.crop.is_some() {
            self.toggle_crop(cx);
        } else if self.full {
            self.toggle_full(window, cx);
        } else {
            self.close(cx);
        }
    }

    // ---------- mouse ----------

    /// Píxeles de la imagen por cada píxel de la ventana.
    fn ratio(&self) -> f32 {
        self.size.0 as f32 / f32::from(self.area.get().size.width).max(1.)
    }

    fn on_image(&self, at: Point<Pixels>) -> (f32, f32) {
        let origin = self.area.get().origin;
        let ratio = self.ratio();
        (
            f32::from(at.x - origin.x) * ratio,
            f32::from(at.y - origin.y) * ratio,
        )
    }

    fn grip(&self, crop: Crop, at: Point<Pixels>) -> Grip {
        let reach = REACH * theme::scale() * self.ratio();
        crop.grip(self.on_image(at), reach, self.size)
    }

    fn press(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(crop) = self.crop.filter(|_| !self.saving) else {
            return;
        };
        self.grab = Some(Grab {
            grip: self.grip(crop, ev.position),
            from: self.on_image(ev.position),
            at: ev.position,
            start: crop,
            moved: false,
        });
        cx.notify();
    }

    fn drag(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(crop) = self.crop else {
            return;
        };
        let to = self.on_image(ev.position);
        if let Some(grab) = &mut self.grab {
            if ev.pressed_button != Some(MouseButton::Left) {
                self.grab = None;
                cx.notify();
                return;
            }
            let slack = SLACK * theme::scale();
            grab.moved |= grab.grip != Grip::New
                || f32::from(ev.position.x - grab.at.x).abs() > slack
                || f32::from(ev.position.y - grab.at.y).abs() > slack;
            if grab.moved {
                self.crop = Some(grab.start.dragged(grab.grip, grab.from, to, self.size));
                cx.notify();
            }
        } else {
            let over = self.grip(crop, ev.position);
            if self.over != over {
                self.over = over;
                cx.notify();
            }
        }
    }

    fn release(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.grab.take().is_some() {
            cx.notify();
        }
    }

    // ---------- dibujo ----------

    fn footer(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let tool = |id: &'static str, name: &'static str, label: &'static str| {
            ghost(th, id)
                .h(px(42.))
                .px(px(14.))
                .gap(px(10.))
                .rounded(px(13.))
                .text_size(px(13.))
                .child(icon(name, 16., th.secondary))
                .child(label)
        };
        let row = div().flex().flex_none().items_center().gap(px(8.));
        let copied = if self.copied { "check" } else { "copy" };
        let Some(crop) = self.crop else {
            return row
                .child(
                    tool("photo-crop", "scissors", tr!("Recortar", "Crop"))
                        .child(keycap(th, "R"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_crop(cx))),
                )
                .child(
                    tool(
                        "photo-reveal",
                        "folder",
                        tr!("Mostrar en la carpeta", "Show in folder"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(PhotoEvent::Reveal(this.entry.path.clone()))
                    })),
                )
                .child(
                    tool("photo-delete", "trash", tr!("Eliminar", "Delete"))
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
                .child(div().flex_1())
                .child(
                    cta(th, "photo-copy")
                        .gap(px(10.))
                        .h(px(42.))
                        .px(px(18.))
                        .rounded(px(13.))
                        .text_size(px(13.))
                        .child(icon(copied, 16., th.on_accent))
                        .child(if self.copied {
                            tr!("Copiado", "Copied")
                        } else {
                            tr!("Copiar imagen", "Copy image")
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                );
        };
        let ready = self.chosen().is_some() && !self.saving;
        row.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    widgets::mono_text(
                        format!("{} × {}", crop.width(), crop.height()),
                        13.,
                        th.body(),
                    )
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(th.muted)
                        .child(tr!(
                            "Arrastra sobre la imagen o desde sus bordes.",
                            "Drag on the image or from its edges."
                        )),
                ),
        )
        .when(ready, |d| {
            d.child(
                tool("photo-reset", "reset", tr!("Restablecer", "Reset")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.crop = Some(Crop::whole(this.size));
                        cx.notify();
                    },
                )),
            )
        })
        .child(
            tool("photo-cancel", "x", tr!("Cancelar", "Cancel"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_crop(cx))),
        )
        .child(
            tool(
                "photo-crop-copy",
                copied,
                if self.copied {
                    tr!("Copiado", "Copied")
                } else {
                    tr!("Copiar", "Copy")
                },
            )
            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
        )
        .child(
            cta(th, "photo-save")
                .gap(px(10.))
                .h(px(42.))
                .px(px(18.))
                .rounded(px(13.))
                .text_size(px(13.))
                .opacity(if ready { 1. } else { 0.45 })
                .child(icon("save", 16., th.on_accent))
                .child(if self.saving {
                    tr!("Guardando…", "Saving…")
                } else {
                    tr!("Guardar recorte", "Save crop")
                })
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        )
    }
}

/// Oscurece lo que queda fuera del recorte y dibuja sus bordes y tiradores.
fn paint_crop(
    bounds: Bounds<Pixels>,
    crop: Crop,
    size: (u32, u32),
    thirds: bool,
    window: &mut Window,
) {
    let at = |x: u32, y: u32| {
        point(
            bounds.left() + bounds.size.width * (x as f32 / size.0.max(1) as f32),
            bounds.top() + bounds.size.height * (y as f32 / size.1.max(1) as f32),
        )
    };
    let (a, b) = (at(crop.left, crop.top), at(crop.right, crop.bottom));
    let (first, last) = (bounds.origin, bounds.bottom_right());
    let mut rect = |from: Point<Pixels>, to: Point<Pixels>, color: Hsla| {
        window.paint_quad(fill(Bounds::from_corners(from, to), color));
    };
    let shade = hexa(0x050505, 0.66);
    rect(first, point(last.x, a.y), shade);
    rect(point(first.x, b.y), last, shade);
    rect(point(first.x, a.y), point(a.x, b.y), shade);
    rect(point(b.x, a.y), point(last.x, b.y), shade);
    let one = gpui::px(1.);
    if thirds {
        let line = hexa(0xFAFAF7, 0.28);
        for i in 1..3 {
            let x = a.x + (b.x - a.x) * (i as f32 / 3.);
            let y = a.y + (b.y - a.y) * (i as f32 / 3.);
            rect(point(x, a.y), point(x + one, b.y), line);
            rect(point(a.x, y), point(b.x, y + one), line);
        }
    }
    let edge = hexa(0xFAFAF7, 0.85);
    rect(a, point(b.x, a.y + one), edge);
    rect(point(a.x, b.y - one), b, edge);
    rect(a, point(a.x + one, b.y), edge);
    rect(point(b.x - one, a.y), b, edge);
    // Esquinas en ángulo y una barra en cada lado, por dentro para que no se corten.
    let grip = hex(theme::ACCENT);
    let thick = px(4.);
    let (long_x, long_y) = (px(20.).min((b.x - a.x) / 3.), px(20.).min((b.y - a.y) / 3.));
    for (x, inner_x) in [(a.x, a.x + long_x), (b.x - long_x, b.x)] {
        rect(point(x, a.y), point(inner_x, a.y + thick), grip);
        rect(point(x, b.y - thick), point(inner_x, b.y), grip);
    }
    for (y, inner_y) in [(a.y, a.y + long_y), (b.y - long_y, b.y)] {
        rect(point(a.x, y), point(a.x + thick, inner_y), grip);
        rect(point(b.x - thick, y), point(b.x, inner_y), grip);
    }
    let (mid_x, mid_y) = (
        a.x + (b.x - a.x - long_x) / 2.,
        a.y + (b.y - a.y - long_y) / 2.,
    );
    rect(point(mid_x, a.y), point(mid_x + long_x, a.y + thick), grip);
    rect(point(mid_x, b.y - thick), point(mid_x + long_x, b.y), grip);
    rect(point(a.x, mid_y), point(a.x + thick, mid_y + long_y), grip);
    rect(point(b.x - thick, mid_y), point(b.x, mid_y + long_y), grip);
}

fn cursor(grip: Grip) -> CursorStyle {
    match grip {
        Grip::New => CursorStyle::Crosshair,
        Grip::Whole => CursorStyle::OpenHand,
        Grip::Sides {
            left,
            top,
            right,
            bottom,
        } => match (left || right, top || bottom) {
            (true, true) if left == top => CursorStyle::ResizeUpLeftDownRight,
            (true, true) => CursorStyle::ResizeUpRightDownLeft,
            (true, false) => CursorStyle::ResizeLeftRight,
            _ => CursorStyle::ResizeUpDown,
        },
    }
}

impl Render for PhotoViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.trash.drain(..) {
            let _ = window.drop_image(image);
        }
        let th = if self.light {
            Theme::light()
        } else {
            Theme::dark()
        };
        let (w, h) = (self.size.0 as f32, self.size.1.max(1) as f32);
        let aspect = w / h;
        let full = self.full;
        let view = window.viewport_size();
        let stage = self.stage.get().size;
        let room = if full {
            f32::from(stage.height).max(1.)
        } else {
            (f32::from(view.height) - f32::from(px(46. + 40. + 42. + 36. + 42. + 44.))).max(160.)
        };
        // El diálogo crece con la ventana hasta donde la imagen entra entera.
        let dialog_w = px(940.).max(gpui::px(room * aspect).min(view.width * 0.86) + px(46.));
        let near = self.near;
        let can_step = self.can_step();
        let steps = (near.back || near.ahead) && self.crop.is_none();
        let side = px(if steps { STEP_SIDE } else { 20. });
        let sw = if full {
            f32::from(stage.width)
        } else {
            inner_width(dialog_w, view.width, side)
        };
        // Una imagen chica no se estira más del doble.
        let vw = sw.max(1.).min(room * aspect).min(w * 2.);
        let vh = (vw / aspect).max(1.);
        self.fit(vw * window.scale_factor(), vh * window.scale_factor(), cx);
        let image = self
            .shown
            .as_ref()
            .map(|(_, image)| image.clone())
            .or_else(|| self.poster.clone());
        let crop = self.crop;
        let size = self.size;
        let thirds = self.grab.as_ref().is_some_and(|grab| grab.moved);
        let radius = if crop.is_some() { 0. } else { 14. };
        let picture = div()
            .relative()
            .flex_none()
            .w(gpui::px(vw))
            .h(gpui::px(vh))
            .rounded(px(radius))
            .bg(hex(0x050505))
            .child(measure(&self.area))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Some(image) = image {
                            let corners = Corners::all(px(radius));
                            let _ = window.paint_image(bounds, corners, image, 0, false);
                        }
                        if let Some(crop) = crop {
                            paint_crop(bounds, crop, size, thirds, window);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let stage_area = self.stage.clone();
        let over = match &self.grab {
            Some(grab) if grab.grip == Grip::Whole => CursorStyle::ClosedHand,
            Some(grab) => cursor(grab.grip),
            None => cursor(self.over),
        };
        let stage = div()
            .id("photo-stage")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if stage_area.get().size != bounds.size {
                            stage_area.set(bounds);
                            widgets::redraw_measured(window);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .map(|d| {
                if full {
                    d.flex_1().min_h(px(0.))
                } else {
                    d.flex_none().h(gpui::px(vh))
                }
            })
            .when(crop.is_some(), |d| {
                d.cursor(over)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            })
            .child(picture);
        let meta = format!(
            "{} · {} × {} · {}",
            library::when_label(self.entry.when, self.today),
            size.0,
            size.1,
            library::size(self.entry.bytes)
        );
        let square = |id: &'static str, name: &'static str| {
            ghost(&th, id)
                .size(px(38.))
                .px(px(0.))
                .justify_center()
                .rounded(px(12.))
                .child(icon(name, 15., th.secondary))
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(12.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.entry.game.clone()),
                            )
                            .child(
                                widgets::mono_text(self.entry.file.clone(), 11., th.muted)
                                    .min_w(px(0.))
                                    .truncate()
                                    .pb(px(2.)),
                            ),
                    )
                    .child(widgets::mono_text(meta, 11., th.muted).truncate()),
            )
            .child(
                square("photo-full", if full { "full_off" } else { "full_on" })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_full(window, cx))),
            )
            .child(
                square("photo-close", "x").on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let footer = self.footer(&th, cx);
        let stepped = self.stepped;
        let error = self.error.clone().map(|error| {
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(th.danger())
                .child(error)
        });
        let dialog = div()
            .id("photo")
            .track_focus(&self.focus)
            .key_context("CutViewer")
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_key_down(cx.listener(Self::key))
            // occlude() oculta el fondo al puntero: el arrastre dentro del diálogo se oye aquí.
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .gap(px(18.))
            .bg(th.dialog())
            .map(|d| {
                if full {
                    d.size_full().pt(px(20.)).px(px(24.)).pb(px(22.))
                } else {
                    d.w_full()
                        .max_w(dialog_w)
                        .max_h_full()
                        .pt(px(20.))
                        .px(px(22.))
                        .pb(px(22.))
                        .rounded(px(26.))
                        .border_1()
                        .border_color(th.ghost_border)
                        .shadow_lg()
                }
            })
            .child(header)
            .child(stage)
            .children(error)
            .child(footer);
        div()
            .id("photo-scrim")
            // Lo que queda detrás no recibe clics, ruedas ni el paso del mouse.
            .occlude()
            .size_full()
            // La barra de título de Cut queda encima; el visor empieza debajo.
            .pt(px(46.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(th.text)
            .font_family(theme::sans())
            .text_size(px(16.))
            .bg(if full { hex(0x050505) } else { th.modal_scrim })
            .when(!full, |d| d.px(side).pb(px(20.)).pt(px(46. + 20.)))
            // Fuera del diálogo: el arrastre sigue aunque el puntero salga de él.
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .child(dialog.with_animation(
                "photo-in",
                Animation::new(Duration::from_millis(450)),
                move |el, d| {
                    let k = if stepped { 1. } else { widgets::ease_out(d) };
                    el.opacity(k).mt(px(16. * (1. - k)))
                },
            ))
            .when(steps, |d| {
                let back = step_button(&th, "photo-back", "chevl", near.back && can_step)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx)));
                let ahead = step_button(&th, "photo-ahead", "chevr", near.ahead && can_step)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx)));
                d.child(step_side(false, back))
                    .child(step_side(true, ahead))
            })
    }
}
