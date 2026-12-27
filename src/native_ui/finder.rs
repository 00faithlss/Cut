//! Las secciones de Ajustes y su buscador, que lleva hasta la opción y la señala.
use super::theme::px;
use super::{
    Studio, Tab,
    editor::field::Field,
    motion,
    theme::Theme,
    widgets::{card, icon},
};
use crate::controller::Command as C;
use crate::lang::{Label, same, text};
use gpui::{prelude::*, *};
use std::{rc::Rc, sync::LazyLock, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Shortcuts,
    Recording,
    Mic,
    Space,
    General,
    Usage,
    Records,
    About,
}

pub(super) const SECTIONS: [(Section, Label); 8] = [
    (Section::Shortcuts, text("Atajos", "Shortcuts")),
    (Section::Recording, text("Grabación", "Recording")),
    (Section::Mic, text("Micrófono", "Microphone")),
    (Section::Space, text("Espacio", "Storage")),
    (Section::General, same("General")),
    (Section::Usage, text("Telemetría", "Usage")),
    (Section::Records, text("Registros", "Logs")),
    (Section::About, text("Acerca de", "About")),
];

/// Dónde está una opción: en una sección de Ajustes o en la pestaña Clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    In(Section),
    Clips,
}

impl Place {
    fn name(self) -> Label {
        match self {
            Place::In(section) => SECTIONS[section as usize].1,
            Place::Clips => text("Pestaña Clips", "Clips tab"),
        }
    }
}

use Place::{Clips, In};
use Section::{About, General, Mic, Recording, Records, Shortcuts, Space, Usage};

/// Cada opción: su identificador, dónde está, su nombre y otras formas de buscarla.
const OPTIONS: [(&str, Place, Label, Label); 45] = [
    (
        "cap-save",
        In(Shortcuts),
        text("Guardar clip", "Save clip"),
        text(
            "atajo tecla f9 replay duracion segundos minutos",
            "shortcut hotkey key f9 replay length duration seconds minutes",
        ),
    ),
    (
        "cap-short",
        In(Shortcuts),
        text("Guardar clip corto", "Save short clip"),
        text(
            "atajo tecla f10 duracion segundos",
            "shortcut hotkey key f10 length duration seconds",
        ),
    ),
    (
        "cap-record",
        In(Shortcuts),
        text("Grabación manual", "Manual recording"),
        text(
            "atajo tecla f8 grabar empezar parar",
            "shortcut hotkey key f8 record start stop",
        ),
    ),
    (
        "cap-shot",
        In(Shortcuts),
        text("Sacar pantallazo", "Take screenshot"),
        text(
            "atajo tecla f7 captura imagen foto png screenshot",
            "shortcut hotkey key f7 capture image photo png picture",
        ),
    ),
    (
        "cap-talk",
        In(Shortcuts),
        text("Pulsar para hablar", "Push to talk"),
        text(
            "atajo tecla voz microfono ptt push to talk",
            "shortcut hotkey key voice microphone mic ptt",
        ),
    ),
    (
        "set-game-only",
        In(Recording),
        text(
            "Grabar solo con un juego abierto",
            "Record only with a game open",
        ),
        text(
            "replay automatico juegos reconocidos anadir juego",
            "replay automatic recognized games add game",
        ),
    ),
    (
        "set-pause-away",
        In(Recording),
        text("Pausar si no usas el PC", "Pause when you're away"),
        text(
            "replay descansar inactivo ausente espera consumo apagar solo",
            "replay rest idle inactive standby usage turn off automatically",
        ),
    ),
    (
        "set-cursor",
        In(Recording),
        text("Capturar cursor", "Capture cursor"),
        text("puntero mouse raton flecha", "pointer mouse arrow"),
    ),
    (
        "set-keys",
        In(Recording),
        text("Mostrar teclado y mouse", "Show keyboard and mouse"),
        text(
            "overlay teclas clics raton pulsaciones tamano posicion lugar esquina arriba abajo izquierda derecha vista previa quitar",
            "overlay keys clicks keystrokes input size position place corner top bottom left right preview remove",
        ),
    ),
    (
        "set-sound",
        In(Recording),
        text("Sonido al guardar", "Sound when saving"),
        text(
            "tono aviso notificacion alerta clip corto pantallazo captura",
            "tone notification alert chime short clip screenshot",
        ),
    ),
    (
        "set-record-overlay",
        In(Recording),
        text("Indicador de grabación", "Recording indicator"),
        text(
            "punto rojo tiempo overlay esquina",
            "red dot timer overlay corner",
        ),
    ),
    (
        "mic-device",
        In(Mic),
        text("Dispositivo", "Device"),
        text(
            "entrada audio microfono auriculares",
            "input audio microphone headset",
        ),
    ),
    (
        "mic-volume",
        In(Mic),
        text("Volumen de grabación", "Recording volume"),
        text(
            "voz ganancia nivel microfono",
            "voice gain level microphone",
        ),
    ),
    (
        "mic-mono",
        In(Mic),
        same("Mono"),
        text("voz centrada estereo audio", "centered voice stereo audio"),
    ),
    (
        "mic-mute",
        In(Mic),
        text("Silenciar", "Mute"),
        text(
            "mutear apagar voz microfono",
            "turn off silence voice microphone",
        ),
    ),
    (
        "mic-noise",
        In(Mic),
        text("Supresión", "Suppression"),
        text(
            "reducir ruido fondo voz microfono",
            "reduce background noise voice microphone",
        ),
    ),
    (
        "mic-preview",
        In(Mic),
        text("Prueba de sonido", "Sound test"),
        text(
            "escucharme probar voz microfono",
            "hear myself listen voice microphone mic",
        ),
    ),
    (
        "set-limit",
        In(Space),
        text("Limitar el espacio de los clips", "Limit clip storage"),
        text(
            "limite almacenamiento disco gb papelera borrar antiguos",
            "space disk gb recycle bin delete old",
        ),
    ),
    (
        "space-used",
        In(Space),
        text("Espacio usado", "Space used"),
        text(
            "almacenamiento disco libre peso tamano",
            "storage disk free size",
        ),
    ),
    (
        "set-startup",
        In(General),
        text("Iniciar con Windows", "Start with Windows"),
        text(
            "arranque automatico inicio encender",
            "startup boot automatic launch",
        ),
    ),
    (
        "set-minimize",
        In(General),
        text("Minimizar al cerrar", "Minimize on close"),
        text(
            "bandeja segundo plano ventana x salir",
            "tray background window x exit quit",
        ),
    ),
    (
        "set-hover-preview",
        In(General),
        text("Vista previa al pasar el mouse", "Preview on hover"),
        text("biblioteca miniatura raton", "library thumbnail mouse skim"),
    ),
    (
        "set-language",
        In(General),
        text("Idioma", "Language"),
        text(
            "espanol ingles english spanish traducir language",
            "english spanish espanol ingles translate idioma",
        ),
    ),
    (
        "set-theme",
        In(General),
        text("Tema", "Theme"),
        text(
            "apariencia oscuro claro sistema color modo",
            "appearance dark light system color mode",
        ),
    ),
    (
        "set-sharks",
        In(General),
        text("Tiburones animados", "Animated sharks"),
        text(
            "apariencia fondo animacion rendimiento",
            "appearance background animation performance",
        ),
    ),
    (
        "set-telemetry",
        In(Usage),
        text("Medir el consumo", "Measure usage"),
        text(
            "uso recursos rendimiento estadisticas cpu gpu ram",
            "resources performance statistics telemetry cpu gpu ram",
        ),
    ),
    (
        "usage-tiles",
        In(Usage),
        text("Promedio y pico", "Average and peak"),
        text(
            "uso consumo procesador grafica memoria maximo cpu gpu ram",
            "usage processor graphics memory maximum cpu gpu ram",
        ),
    ),
    (
        "usage-programs",
        In(Usage),
        text("Con qué consume más", "What uses the most"),
        text(
            "uso consumo juego programa app aplicacion",
            "usage game program app application",
        ),
    ),
    (
        "records-list",
        In(Records),
        text("Registros de Cut", "Cut logs"),
        text(
            "logs error fallo aviso diagnostico historial sucesos",
            "error failure warning diagnostics history events",
        ),
    ),
    (
        "open-logs",
        In(Records),
        text("Abrir la carpeta de registros", "Open logs folder"),
        text("logs archivos diagnostico", "files diagnostics"),
    ),
    (
        "check-updates",
        In(About),
        text("Buscar actualizaciones", "Check for updates"),
        text(
            "version nueva descargar instalar update",
            "new version download install upgrade",
        ),
    ),
    (
        "set-auto-update",
        In(About),
        text("Actualización automática", "Automatic updates"),
        text(
            "version nueva descargar instalar update",
            "new version download install upgrade",
        ),
    ),
    (
        "open-news",
        In(About),
        text("Novedades", "What's new"),
        text(
            "cambios version presentacion",
            "changes changelog version release notes",
        ),
    ),
    (
        "open-tutorial",
        In(About),
        same("Tutorial"),
        text(
            "ayuda recorrido guia primeros pasos bienvenida aprender",
            "help tour guide getting started welcome learn",
        ),
    ),
    (
        "open-website",
        In(About),
        text("Página web", "Website"),
        text("sitio ayuda", "site help"),
    ),
    (
        "open-repository",
        In(About),
        text("Repositorio", "Repository"),
        text("github codigo fuente", "github source code"),
    ),
    (
        "open-license",
        In(About),
        text("Licencia", "License"),
        same("gpl legal"),
    ),
    (
        "seg-res",
        Clips,
        text("Resolución", "Resolution"),
        text(
            "calidad video 720p 1080p 1440p 4k",
            "quality video 720p 1080p 1440p 4k",
        ),
    ),
    (
        "seg-fps",
        Clips,
        text("Fotogramas", "Frame rate"),
        text(
            "calidad video fps fluidez 60 120",
            "quality video fps smoothness 60 120",
        ),
    ),
    (
        "seg-codec",
        Clips,
        text("Códec", "Codec"),
        text("calidad video h264 hevc av1", "quality video h264 hevc av1"),
    ),
    (
        "seg-br",
        Clips,
        same("Bitrate"),
        text(
            "calidad video peso tamano mbps",
            "quality video file size mbps",
        ),
    ),
    (
        "seg-audio",
        Clips,
        text("Pistas de audio", "Audio tracks"),
        text("mezcla separadas sonido", "mix separate sound"),
    ),
    (
        "folder-clips",
        Clips,
        text("Carpeta de clips", "Clips folder"),
        text(
            "ubicacion ruta guardar directorio",
            "location path save directory",
        ),
    ),
    (
        "folder-photos",
        Clips,
        text("Carpeta de pantallazos", "Screenshots folder"),
        text(
            "ubicacion ruta guardar directorio imagenes",
            "location path save directory images",
        ),
    ),
    (
        "game-folders",
        Clips,
        text("Organizar por juego", "Organize by game"),
        text("carpetas subcarpetas ordenar", "folders subfolders sort"),
    ),
];

/// En minúsculas y sin tildes: «microfono» encuentra «Micrófono».
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

type Index = Vec<(String, String)>;

/// Los nombres y las demás palabras, ya sin tildes, en español y en inglés. Se preparan
/// con la primera búsqueda.
static INDEX: LazyLock<[Index; 2]> = LazyLock::new(|| {
    [0, 1].map(|language| {
        OPTIONS
            .iter()
            .map(|(_, place, label, words)| {
                let [label, words, place] =
                    [*label, *words, place.name()].map(|name| plain(name.both()[language]));
                let all = format!("{label} {words} {place}");
                (label, all)
            })
            .collect()
    })
});

/// Las opciones que tienen el comienzo de todas las palabras buscadas: primero las que lo
/// llevan en el nombre, luego las de la sección que se llama así.
fn matches(query: &str) -> Vec<usize> {
    let query = plain(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let index = &INDEX[usize::from(crate::lang::english())];
    let has = |text: &str| {
        words
            .iter()
            .all(|word| text.split_whitespace().any(|other| other.starts_with(word)))
    };
    let mut found: Vec<usize> = (0..OPTIONS.len()).filter(|i| has(&index[*i].1)).collect();
    found.sort_by_key(|i| {
        let place = || has(&plain(OPTIONS[*i].1.name().get()));
        if has(&index[*i].0) {
            0
        } else if place() {
            1
        } else {
            2
        }
    });
    found
}

/// La opción que se acaba de abrir desde el buscador.
#[derive(Clone)]
pub(super) struct Found {
    id: &'static str,
    generation: usize,
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

pub(super) struct Finder {
    pub(super) section: Section,
    /// El paso de una sección a otra.
    pub(super) turn: motion::Turn<Section>,
    /// Se eligió una sección: el buscador se vacía al dibujar.
    pub(super) leave: bool,
    pub(super) field: Entity<Field>,
    pub(super) focused: bool,
    pub(super) found: Option<Found>,
    generation: usize,
}

impl Finder {
    pub(super) fn new(light: bool, cx: &mut Context<Studio>) -> Self {
        let field = cx.new(|cx| {
            let mut field = Field::new(String::new(), cx);
            field.light = light;
            field.limit = 40;
            field
        });
        cx.observe(&field, |this, field, cx| {
            // Con los resultados a la vista ya no se ve lo que estaba en marcha.
            if !field.read(cx).text().is_empty() {
                this.leave_section();
            }
            cx.notify();
        })
        .detach();
        Self {
            section: Section::default(),
            turn: motion::Turn::settled(),
            leave: false,
            field,
            focused: false,
            found: None,
            generation: 0,
        }
    }
}

/// Señala la opción si es la que se buscaba y anota dónde quedó.
pub(super) fn lit<E: Styled + ParentElement>(
    found: Option<&Found>,
    th: &Theme,
    id: &str,
    el: E,
) -> E {
    let Some(found) = found.filter(|found| found.id == id) else {
        return el;
    };
    let slot = found.bounds.clone();
    el.relative()
        .child(
            canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .child(
            div()
                .absolute()
                .top(px(2.))
                .bottom(px(2.))
                .left(px(-12.))
                .right(px(-12.))
                .rounded(px(14.))
                .border_1()
                .border_color(th.accent_edge)
                .bg(th.accent_soft)
                .with_animation(
                    ("found", found.generation),
                    Animation::new(SHOWN),
                    |el, t| el.opacity(((1. - t) * 3.).min(1.)),
                ),
        )
}

/// Cuánto se ve la señal.
const SHOWN: Duration = Duration::from_millis(1800);

impl Studio {
    pub(super) fn lit<E: Styled + ParentElement>(&self, th: &Theme, id: &str, el: E) -> E {
        lit(self.finder.found.as_ref(), th, id, el)
    }

    /// Deja lo que solo se puede detener desde la sección que se va a ocultar.
    pub(super) fn leave_section(&mut self) {
        if self.editing.is_some() {
            self.cancel_edit("");
        }
        if self.state.mic_preview {
            self.controller.send(C::MicPreview(false));
        }
    }

    pub(super) fn open_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let searching = !self.finder.field.read(cx).text().is_empty();
        let shown = self.tab == Tab::Settings && self.finder.section == section && !searching;
        self.set_tab(Tab::Settings, cx);
        self.pick_section(section);
        if self.turn.leaving().is_some() {
            // Llega junto con la pestaña.
            self.finder.turn = motion::Turn::settled();
        } else if !shown {
            // Desde el buscador no hay una sección que despedir.
            self.finder.turn = motion::Turn::entering();
        }
        cx.notify();
    }

    pub(super) fn pick_section(&mut self, section: Section) {
        self.finder.leave = true;
        self.finder.found = None;
        let old = self.finder.section;
        if old != section {
            self.leave_section();
            self.finder.section = section;
            self.finder.turn.go(old, section as usize > old as usize);
        }
        self.scroll_target = None;
        self.scroll.set_offset(Point::default());
    }

    /// Vacía el buscador. Dice si había algo que cerrar.
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for field in [self.finder.field.clone(), self.records.field.clone()] {
            let open = !field.read(cx).text().is_empty() || field.read(cx).focused(window);
            if open {
                field.update(cx, |field, cx| field.set(String::new(), cx));
                window.focus(&self.focus);
                return true;
            }
        }
        false
    }

    pub(super) fn settings_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = self.finder.field.clone();
        let key = event.keystroke.key.as_str();
        if key == "f" && event.keystroke.modifiers.control {
            self.scroll_to(0., cx);
            field.update(cx, |field, cx| field.focus_all(window, cx));
        } else if key == "enter" && field.read(cx).focused(window) {
            let first = matches(field.read(cx).text()).first().copied();
            if let Some(first) = first {
                window.focus(&self.focus);
                self.show_option(OPTIONS[first].0, cx);
            }
        }
    }

    /// Abre la sección de una opción, baja hasta ella si no se ve y la señala un momento.
    pub(super) fn show_option(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((id, place, ..)) = OPTIONS.iter().find(|option| option.0 == id) else {
            return;
        };
        match place {
            Place::In(section) => self.open_section(*section, cx),
            Place::Clips => {
                self.finder.leave = true;
                self.set_tab(Tab::Clips, cx);
            }
        }
        self.finder.generation += 1;
        let found = Found {
            id,
            generation: self.finder.generation,
            bounds: Rc::default(),
        };
        self.finder.found = Some(found.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            // La página tiene que medirse antes de saber si la opción quedó a la vista, y
            // para eso espera a que se vaya la anterior.
            for _ in 0..12 {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if found.bounds.get().is_some() {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let Some(item) = found.bounds.get() else {
                    return;
                };
                let page = this.scroll.bounds();
                let hidden = f32::from(item.bottom() + px(40.) - page.bottom());
                if hidden > 0. {
                    let from = f32::from(this.scroll.offset().y);
                    this.scroll_to(from - hidden, cx);
                }
            });
            cx.background_executor().timer(SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                let shown = this.finder.found.as_ref();
                if shown.is_some_and(|shown| shown.generation == found.generation) {
                    this.finder.found = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Campo de búsqueda con su lupa y el botón de vaciarlo.
    pub(super) fn search_box(
        &self,
        th: &Theme,
        id: &'static str,
        field: &Entity<Field>,
        focused: bool,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let empty = field.read(cx).text().is_empty();
        let accent = th.accent;
        let hover = th.ink(0.06);
        let (cleared, clicked) = (field.clone(), field.clone());
        div()
            .id(id)
            .flex()
            .flex_shrink()
            .items_center()
            .gap(px(10.))
            .h(px(44.))
            .pl(px(14.))
            .pr(px(8.))
            .rounded(px(14.))
            .bg(th.card)
            .border_1()
            .border_color(th.ghost_border)
            .when(focused, move |d| d.border_color(accent))
            .child(icon("search", 17., th.muted))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(20.))
                    .text_size(px(13.))
                    .when(empty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .text_color(th.muted)
                                .child(hint),
                        )
                    })
                    .child(field.clone()),
            )
            .when(!empty, |d| {
                d.child(
                    div()
                        .id((id, 1usize))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(px(9.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(icon("x", 14., th.muted))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cleared.update(cx, |f, cx| f.set(String::new(), cx));
                            cx.notify();
                        })),
                )
            })
            .on_click(cx.listener(move |_, _, window, cx| {
                clicked.update(cx, |f, cx| f.focus_all(window, cx));
            }))
    }

    /// Lo que encontró el buscador, si se escribió algo.
    pub(super) fn results(&self, th: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let query = self.finder.field.read(cx).text().trim().to_string();
        if query.is_empty() {
            return None;
        }
        let found = matches(&query);
        let list = card(th).p(px(12.));
        if found.is_empty() {
            return Some(
                list.child(
                    div()
                        .p(px(16.))
                        .text_size(px(13.))
                        .text_color(th.muted)
                        .child(trf!(
                            "Ningún ajuste coincide con «{query}».",
                            "No settings match “{query}”."
                        )),
                ),
            );
        }
        let hover = th.hover;
        Some(
            list.children(found.into_iter().enumerate().map(|(row, at)| {
                let (id, place, label, _) = OPTIONS[at];
                div()
                    .id(("option", at))
                    .tab_stop(true)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(46.))
                    .px(px(16.))
                    .rounded(px(14.))
                    .cursor_pointer()
                    // Enter abre la primera.
                    .when(row == 0, |d| d.bg(th.nav_on))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.get()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(th.muted)
                            .child(place.name().get()),
                    )
                    .child(icon("chevr", 13., th.muted))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.show_option(id, cx);
                    }))
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{OPTIONS, SECTIONS, matches, plain};

    fn names(query: &str) -> Vec<&'static str> {
        matches(query)
            .into_iter()
            .map(|i| OPTIONS[i].2.get())
            .collect()
    }

    #[test]
    fn busca_sin_tildes_por_nombre_y_por_otras_palabras() {
        assert_eq!(names("TECLADO")[0], "Mostrar teclado y mouse");
        assert_eq!(names("códec"), names("codec"));
        assert_eq!(names("microfono")[0], "Dispositivo");
        assert_eq!(names("lim esp"), ["Limitar el espacio de los clips"]);
        // Primero las que lo llevan en el nombre.
        assert_eq!(names("pantallazo")[0], "Sacar pantallazo");
        assert!(names("fps").contains(&"Fotogramas"));
        assert!(names("   ").is_empty());
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn cada_opcion_existe_en_la_pagina_con_ese_nombre() {
        let pages = [
            include_str!("settings.rs"),
            include_str!("space.rs"),
            include_str!("telemetry.rs"),
            include_str!("records.rs"),
            include_str!("clips.rs"),
            include_str!("../export_folder.rs"),
        ]
        .concat();
        for (i, (section, _)) in SECTIONS.iter().enumerate() {
            assert_eq!(*section as usize, i);
        }
        for (at, (id, _, label, words)) in OPTIONS.iter().enumerate() {
            assert!(pages.contains(&format!("\"{id}\"")), "{id}");
            for name in label.both() {
                assert!(pages.contains(&format!("\"{name}\"")), "{name}");
            }
            for words in words.both() {
                assert_eq!(plain(words), words);
            }
            assert!(OPTIONS[..at].iter().all(|other| other.0 != *id), "{id}");
        }
    }
}
