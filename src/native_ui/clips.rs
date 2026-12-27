//! "Clips" tab: capture source, video/audio profile and replay duration.
use super::theme::px;
use super::{
    Select, Studio,
    theme::{self, Theme},
    widgets::{card, divider, ghost, h1, h2, icon, mono_text},
};
use crate::{
    audio::ClipAudio,
    codec::{Codec, Support},
    controller::Command as C,
    export_folder::Folder,
    replay::Storage,
};
use gpui::{prelude::*, *};

const RES: [u32; 4] = [720, 1080, 1440, 2160];
const FPS: [u32; 4] = [30, 60, 90, 120];
const BITRATE: [u32; 4] = [10, 20, 40, 80];
pub(super) const DURATIONS: [u64; 6] = [15, 30, 60, 120, 300, 600];
pub(super) const DURATION_LABELS: [&str; 6] = ["15 s", "30 s", "1 min", "2 min", "5 min", "10 min"];

fn index_of(values: &[u32], v: u64) -> usize {
    values.iter().position(|x| *x as u64 == v).unwrap_or(0)
}

fn out_res(height: u64) -> &'static str {
    match height {
        720 => "1280 × 720",
        1440 => "2560 × 1440",
        2160 => "3840 × 2160",
        _ => "1920 × 1080",
    }
}

fn set_res(s: &mut Studio, i: usize) {
    s.set_profile(|p| p.height = RES[i] as _);
}
fn set_fps(s: &mut Studio, i: usize) {
    s.set_profile(|p| p.fps = FPS[i] as _);
}
fn set_bitrate(s: &mut Studio, i: usize) {
    s.set_profile(|p| p.bitrate = BITRATE[i] as _);
}
fn set_codec(s: &mut Studio, i: usize) {
    let codec = Codec::ALL[i];
    let able = crate::codec::support(codec);
    s.codec_tip = (!able.records || !able.plays).then_some(codec);
    if s.codec_tip.is_none() {
        s.set_profile(|p| p.codec = codec);
    }
}

fn codec_text(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => tr!(
            "El más compatible: se reproduce en todas partes.",
            "The most compatible: plays everywhere."
        ),
        Codec::Hevc => {
            tr!(
                "Mismo detalle con cerca de 40 % menos de espacio. Lo graban casi todas las GPU de los últimos años.",
                "Same detail in about 40% less space. Almost every GPU from recent years can record it."
            )
        }
        Codec::Av1 => tr!(
            "El más eficiente: cerca de la mitad del espacio de H.264.",
            "The most efficient: about half the space of H.264."
        ),
    }
}

/// Lo que conviene saber antes de compartir esos clips.
fn codec_warning(codec: Codec) -> Option<&'static str> {
    match codec {
        Codec::H264 => None,
        _ => Some(tr!(
            "Discord, WhatsApp y otros programas pueden no abrir estos clips. Copiar para Discord los convierte a H.264.",
            "Discord, WhatsApp, and other programs may not open these clips. Copy for Discord converts them to H.264."
        )),
    }
}

/// Por qué no se puede elegir un códec en este equipo.
fn codec_missing(codec: Codec, able: Support) -> String {
    if !able.records {
        let needs = match codec {
            Codec::Av1 => {
                tr!(
                    " Necesita una NVIDIA RTX 40, una AMD RX 7000, una Intel Arc o algo más nuevo.",
                    " It needs an NVIDIA RTX 40, an AMD RX 7000, an Intel Arc, or something newer."
                )
            }
            _ => "",
        };
        trf!(
            "Tu GPU no puede grabar en {}.{needs}",
            "Your GPU can't record in {}.{needs}",
            codec.name()
        )
    } else {
        trf!(
            "Tu GPU graba en {0}, pero Windows no puede reproducirlo. Instala la extensión de video {0} de Microsoft Store y vuelve a abrir Cut.",
            "Your GPU can record in {0}, but Windows can't play it. Install the {0} video extension from the Microsoft Store and reopen Cut.",
            codec.name()
        )
    }
}

fn set_audio_mode(s: &mut Studio, i: usize) {
    s.set_audio(|a| {
        a.clip_audio = if i == 0 {
            ClipAudio::Mixed
        } else {
            ClipAudio::Separate
        }
    });
}
pub(super) fn set_duration(s: &mut Studio, i: usize) {
    s.set_profile(|p| p.seconds = DURATIONS[i] as _);
}
fn set_storage(s: &mut Studio, i: usize) {
    s.set_profile(|p| {
        p.storage = [Storage::Auto, Storage::Memory, Storage::Disk][i];
    });
}

impl Studio {
    fn source_card(
        &self,
        th: &Theme,
        id: &'static str,
        copy: (&'static str, &'static str, &'static str),
        on: bool,
        cx: &mut Context<Self>,
        monitor: bool,
    ) -> Stateful<Div> {
        let (ic, title, text) = copy;
        let hover = th.cap_edge;
        let dot = if on {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(18.))
                .h(px(18.))
                .rounded_full()
                .bg(th.accent)
                .child(
                    div()
                        .w(px(8.))
                        .h(px(8.))
                        .rounded_full()
                        .bg(theme::hex(th.bg)),
                )
        } else {
            div()
                .w(px(18.))
                .h(px(18.))
                .rounded_full()
                .border_1()
                .border_color(th.faint)
        };
        div()
            .id(id)
            .tab_stop(true)
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(20.))
            .rounded(px(18.))
            .border_1()
            .border_color(if on { th.cap_edge } else { th.card_border })
            .bg(if on { th.nav_on } else { th.field })
            .cursor_pointer()
            .when(!on, move |d| d.hover(move |s| s.border_color(hover)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(icon(ic, 24., if on { th.accent } else { th.muted }))
                    .child(dot),
            )
            .child(
                div()
                    .mt(px(16.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(th.muted)
                    .child(text),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pick_kind(monitor);
                cx.notify();
            }))
    }

    pub(super) fn clips(&mut self, th: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.state.profile.clone();
        let monitor = p.monitor;
        let mbps = f64::from(p.bitrate * p.codec.percent()) / 100.;
        let mb = mbps * p.seconds as f64 / 8.;
        let disk = p.on_disk();
        let heavy = mb >= 2000. && !disk;
        let est = if mb >= 1000. {
            crate::lang::decimal(format!("≈ {:.1} GB", mb / 1000.))
        } else {
            format!("≈ {} MB", mb.round() as u64)
        };
        let lit = ((mb / 6000.).min(1.) * 40.).round().max(1.) as usize;
        let dur_idx = DURATIONS.iter().position(|d| *d == p.seconds).unwrap_or(5);
        let source_value = self.source_label();
        let mix = self.state.settings.clip_audio == ClipAudio::Mixed;
        let window_unavailable = self.state.window_capture.is_some();

        // --- Fuente de captura ---
        let source_section = card(th)
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .mb(px(20.))
                    .child(h2(tr!("Fuente de captura", "Capture source")))
                    .child(
                        ghost(th, "clips-refresh")
                            .child(icon("refresh", 15., th.text))
                            .child(tr!("Actualizar fuentes", "Refresh sources"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_sources();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        self.source_card(
                            th,
                            "src-window",
                            (
                                "window",
                                tr!("Ventana del juego", "Game window"),
                                if window_unavailable {
                                    tr!("No disponible en esta versión de Windows. Usa la pantalla completa.", "Not available on this version of Windows. Use full screen.")
                                } else {
                                    tr!("Solo esa ventana. Si se cierra, Cut espera a que vuelva.", "Only that window. If it closes, Cut waits for it to come back.")
                                },
                            ),
                            !monitor,
                            cx,
                            false,
                        )
                        .when(window_unavailable, |card| card.opacity(0.55)),
                    )
                    .child(self.source_card(
                        th,
                        "src-monitor",
                        (
                            "monitor",
                            tr!("Pantalla completa", "Full screen"),
                            tr!("Todo el monitor, incluidas las demás ventanas.", "The whole monitor, including other windows."),
                        ),
                        monitor,
                        cx,
                        true,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .mt(px(20.))
                    .pt(px(20.))
                    .border_t_1()
                    .border_color(th.line)
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child(if monitor { tr!("Pantalla", "Display") } else { tr!("Ventana", "Window") }),
                    )
                    .child(self.select_button(
                        th,
                        Select::Source,
                        "source-select",
                        source_value,
                        true,
                        cx,
                    )),
            );

        // --- Video y audio ---
        let group =
            |this: &mut Self,
             label: &'static str,
             id: &'static str,
             labels: Vec<String>,
             sel: usize,
             mono: bool,
             apply: fn(&mut Studio, usize),
             cx: &mut Context<Self>| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(
                        div()
                            .w(px(112.))
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(th.secondary)
                            .child(label),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(
                        this.segmented(th, id, labels, sel, mono, 34., 13., false, apply, cx),
                    ))
            };
        let res_labels = RES.iter().map(|v| format!("{v}p")).collect();
        let fps_labels = FPS.iter().map(|v| v.to_string()).collect();
        let br_labels = BITRATE
            .iter()
            .map(|v| format!("{} Mb/s", v * p.codec.percent() / 100))
            .collect();
        let codec_labels = Codec::ALL.iter().map(|c| c.name().to_string()).collect();
        let hint = |text: String, color: Hsla| {
            div()
                .ml(px(132.))
                .mt(px(-10.))
                .text_size(px(12.))
                .line_height(relative(1.5))
                .text_color(color)
                .child(text)
        };
        let missing = self
            .codec_tip
            .map(|codec| codec_missing(codec, crate::codec::support(codec)));
        let found = self.finder.found.clone();
        let video = card(th)
            .p(px(28.))
            .child(h2(tr!("Video y audio", "Video and audio")).mb(px(24.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(super::finder::lit(found.as_ref(), th, "seg-res", group(
                        self,
                        tr!("Resolución", "Resolution"),
                        "seg-res",
                        res_labels,
                        index_of(&RES, p.height as u64),
                        true,
                        set_res,
                        cx,
                    )))
                    .child(super::finder::lit(found.as_ref(), th, "seg-fps", group(
                        self,
                        tr!("Fotogramas", "Frame rate"),
                        "seg-fps",
                        fps_labels,
                        index_of(&FPS, p.fps as u64),
                        true,
                        set_fps,
                        cx,
                    )))
                    .when_some(
                        self.state.fresh_fps.filter(|_| self.state.active && self.pending_profile.is_none()),
                        |d, fps| d.child(hint(
                            trf!("Cut recibe {fps} imágenes nuevas por segundo. Con poco movimiento puede recibir menos.", "Cut is receiving {fps} new frames per second. It may receive fewer when there's little movement."),
                            th.muted,
                        )),
                    )
                    .when_some(
                        self.state.display_hz.filter(|hz| p.fps > hz + 1),
                        |d, hz| {
                            d.child(
                                div()
                                    .ml(px(132.))
                                    .mt(px(-10.))
                                    .text_size(px(12.))
                                    .line_height(relative(1.5))
                                    .text_color(th.muted)
                                    .child(trf!(
                                        "Tu pantalla funciona a {hz} Hz: por encima de eso el clip repite imágenes.", "Your display runs at {hz} Hz: above that, the clip repeats images."
                                    )),
                            )
                        },
                    )
                    .child(super::finder::lit(found.as_ref(), th, "seg-codec", group(
                        self,
                        tr!("Códec", "Codec"),
                        "seg-codec",
                        codec_labels,
                        p.codec as usize,
                        true,
                        set_codec,
                        cx,
                    )))
                    .child(hint(codec_text(p.codec).into(), th.muted))
                    .when_some(
                        missing.or(codec_warning(p.codec).map(Into::into)),
                        |d, text| d.child(hint(text, th.warn_text)),
                    )
                    .child(super::finder::lit(found.as_ref(), th, "seg-br", group(
                        self,
                        "Bitrate",
                        "seg-br",
                        br_labels,
                        index_of(&BITRATE, p.bitrate as u64),
                        true,
                        set_bitrate,
                        cx,
                    )))
                    .child(super::finder::lit(found.as_ref(), th, "seg-audio", group(
                        self,
                        tr!("Pistas de audio", "Audio tracks"),
                        "seg-audio",
                        vec![tr!("Una pista (mezcla)", "One track (mix)").into(), tr!("Varias pistas", "Multiple tracks").into()],
                        if mix { 0 } else { 1 },
                        false,
                        set_audio_mode,
                        cx,
                    )))
                    .child(
                        div()
                            .ml(px(132.))
                            .text_size(px(12.))
                            .line_height(relative(1.5))
                            .text_color(th.muted)
                            .child(if mix {
                                tr!("Todas las fuentes incluidas en una sola pista AAC.", "All included sources on a single AAC track.")
                            } else {
                                tr!("La mezcla, más una pista por aplicación y otra para el micrófono.", "The mix, plus one track per app and another for the microphone.")
                            }),
                    ),
            );

        let left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(24.))
            .child(source_section)
            .child(video);

        // --- Duración del replay ---
        let tiles = div()
            .flex()
            .gap(px(3.))
            .mt(px(14.))
            .children((0..40).map(|i| {
                let k = i as f32 / 39.;
                let color = if i < lit {
                    if k < 0.5 {
                        th.est_a
                    } else if k < 0.8 {
                        th.est_b
                    } else {
                        th.est_c
                    }
                } else {
                    th.tile_off
                };
                div().flex_1().h(px(22.)).rounded(px(2.)).bg(color)
            }));
        let diagram = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(34.))
                    .h(px(26.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(th.faint)
                    .child(
                        div()
                            .w(px(11.))
                            .h(px(11.))
                            .rounded_full()
                            .border_1()
                            .border_color(th.faint),
                    ),
            )
            .child(icon("arrow", 15., th.faint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(50.))
                    .h(px(28.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(th.text)
                    .child(
                        div()
                            .w(px(17.))
                            .h(px(11.))
                            .rounded_full()
                            .border_1()
                            .border_color(th.accent),
                    ),
            );
        let duration_card = card(th)
            .flex_none()
            .w(px(400.))
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(h2(tr!("Duración del replay", "Replay length")))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(th.muted)
                            .child(trf!("Lo que guarda {}", "What {} saves", self.state.hotkey.label())),
                    ),
            )
            .child(
                div()
                    .mt(px(28.))
                    .mb(px(24.))
                    .font_family(theme::mono())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(88.))
                    .line_height(relative(1.))
                    .child(format!("{:02}:{:02}", p.seconds / 60, p.seconds % 60)),
            )
            .child(self.segmented(
                th,
                "seg-duration",
                DURATION_LABELS.iter().map(|s| s.to_string()).collect(),
                dur_idx,
                false,
                44.,
                14.,
                true,
                set_duration,
                cx,
            ))
            .child(
                div()
                    .mt(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(div().text_size(px(13.)).text_color(th.secondary).child(tr!("Guardar el historial en", "Keep the history in")))
                    .child(self.segmented(
                        th,
                        "seg-storage",
                        vec![tr!("Automático", "Automatic").into(), tr!("Memoria", "Memory").into(), tr!("Disco", "Disk").into()],
                        match p.storage {
                            Storage::Auto => 0,
                            Storage::Memory => 1,
                            Storage::Disk => 2,
                        },
                        false,
                        34.,
                        13.,
                        false,
                        set_storage,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(relative(1.5))
                            .text_color(th.muted)
                            .whitespace_normal()
                            .child(match (p.storage, disk) {
                                (Storage::Auto, false) => tr!("Ahora en memoria: lo más rápido. Pasa al disco solo si el historial supera los 500 MB.", "Now in memory: the fastest option. It only moves to disk if the history goes over 500 MB.").to_string(),
                                (Storage::Auto, true) => tr!("Ahora en el disco: este historial pasa de 500 MB, así Cut casi no usa RAM.", "Now on disk: this history is over 500 MB, so Cut uses almost no RAM.").to_string(),
                                (Storage::Memory, _) => tr!("Lo más rápido, sin escribir en el disco. Usa tanta RAM como mide el historial.", "The fastest option, without writing to disk. Uses as much RAM as the size of the history.").to_string(),
                                (Storage::Disk, _) => tr!("Cut casi no usa RAM: el historial va a archivos temporales que se borran solos. Escribe en el disco mientras graba.", "Cut uses almost no RAM: the history goes to temporary files that delete themselves. Writes to disk while recording.").to_string(),
                            }),
                    ),
            )
            .child(
                div()
                    .mt(px(28.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(10.))
                            .child(div().text_size(px(13.)).text_color(th.secondary).child(if disk {
                                tr!("Disco del replay estimado", "Estimated replay disk use")
                            } else {
                                tr!("RAM del replay estimada", "Estimated replay RAM")
                            }))
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(22.))
                                    .text_color(if heavy { th.accent_text } else { th.text })
                                    .child(est),
                            ),
                    )
                    .child(tiles)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .mt(px(8.))
                            .child(mono_text(
                                trf!("{}p · {} FPS · {mbps:.0} Mb/s · sin audio", "{}p · {} FPS · {mbps:.0} Mb/s · no audio", p.height, p.fps),
                                11.,
                                th.muted,
                            ))
                            .child(mono_text("6 GB", 11., th.muted)),
                    )
                    .when(heavy, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .mt(px(14.))
                                .w_full()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .line_height(relative(1.5))
                                .text_color(th.warn_text)
                                .child(div().flex_none().pt(px(1.)).child(icon("alert", 15., th.warn_text)))
                                .child(div().flex_1().min_w(px(0.)).whitespace_normal().child(tr!("Replay largo: necesita RAM disponible. Cut libera los fotogramas que salen del historial; guardar comparte el buffer.", "Long replay: needs available RAM. Cut frees frames as they leave the history; saving shares the buffer."))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .mt(px(24.))
                    .p(px(16.))
                    .rounded(px(16.))
                    .bg(th.field)
                    .border_1()
                    .border_color(th.field_border)
                    .child(diagram)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(trf!("Salida 16:9 · {} px", "16:9 output · {} px", out_res(p.height as u64))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(th.muted)
                                    .child(tr!("Las fuentes 4:3 se estiran hasta llenar el cuadro.", "4:3 sources are stretched to fill the frame.")),
                            ),
                    ),
            )
            .child(self.folder_row(th, Folder::Clips, cx).mt(px(24.)))
            .child(self.folder_row(th, Folder::Photos, cx).mt(px(20.)))
            .child(
                self.setting_row(
                    th,
                    "game-folders",
                    tr!("Organizar por juego", "Organize by game"),
                    if self.prefs.game_folders {
                        tr!("Cut crea una subcarpeta por juego y otra para el escritorio.", "Cut creates a subfolder for each game and another for the desktop.")
                    } else {
                        tr!("Clips y pantallazos se guardan sin crear subcarpetas.", "Clips and screenshots are saved without creating subfolders.")
                    },
                    self.prefs.game_folders,
                    true,
                )
                .mt(px(20.))
                .border_t_1()
                .border_color(th.line)
                .pb(px(0.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.game_folders = !this.prefs.game_folders;
                    if let Err(error) = this.prefs.save(this.library) {
                        this.prefs.game_folders = !this.prefs.game_folders;
                        this.controller.send(C::Error(trf!(
                            "No se pudo guardar la opción de carpetas: {error}", "Couldn't save the folder option: {error}"
                        )));
                    }
                    cx.notify();
                })),
            );

        let _ = divider;
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(32.))
                .child(h1(th, "Clips"))
                .child(
                    div()
                        .flex()
                        .gap(px(24.))
                        .items_start()
                        .child(left)
                        .child(duration_card),
                )
                .into_any_element(),
        ]
    }

    /// Una carpeta con su ruta y los botones para abrirla o elegir otra.
    fn folder_row(&self, th: &Theme, folder: Folder, cx: &mut Context<Self>) -> Div {
        let (id, name, path) = match folder {
            Folder::Clips => ("folder-clips", "folder", &self.state.directory),
            Folder::Photos => ("folder-photos", "camera", &self.state.photos),
        };
        self.lit(th, id, div())
            .flex()
            .items_center()
            .gap(px(12.))
            .pt(px(20.))
            .border_t_1()
            .border_color(th.line)
            .child(icon(name, 18., th.muted))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(th.muted)
                            .child(folder.title()),
                    )
                    .child(
                        div()
                            .font_family(theme::mono())
                            .text_size(px(12.))
                            .truncate()
                            .child(super::widgets::short_path(path, 22)),
                    ),
            )
            .child(
                ghost(th, ("folder-open", folder as usize))
                    .child(tr!("Abrir", "Open"))
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.controller.send(C::Directory(folder));
                    })),
            )
            .child(
                ghost(th, ("folder-change", folder as usize))
                    .child(tr!("Cambiar…", "Change…"))
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.controller.send(C::ChooseDirectory(folder, 0));
                    })),
            )
    }
}
