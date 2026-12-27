//! Idioma de la interfaz. Cada texto lleva sus dos versiones en el mismo lugar donde se
//! usa: `tr!` para uno fijo, `trf!` para uno con datos y [`Label`] para las constantes.
//! Los registros quedan siempre en español.
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// Lo que se elige en Ajustes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Español si Windows está en español; inglés en cualquier otro caso.
    #[default]
    System,
    Spanish,
    English,
}

impl Language {
    pub fn is_english(self) -> bool {
        match self {
            Self::System => !spanish(windows_language()),
            Self::Spanish => false,
            Self::English => true,
        }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Este proceso muestra la interfaz en inglés.
pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Cambia el idioma de este proceso. Devuelve `true` si era otro.
pub fn apply(language: Language) -> bool {
    let english = language.is_english();
    ENGLISH.swap(english, Ordering::Relaxed) != english
}

/// Toma el idioma guardado. Cada proceso de Cut lo llama al empezar.
pub fn init() {
    apply(crate::native_ui::preferences::Preferences::load().language);
}

/// Para los registros.
pub fn name() -> &'static str {
    if english() { "inglés" } else { "español" }
}

fn windows_language() -> u16 {
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() }
}

/// Los 10 bits bajos son el idioma y el resto, el país: vale el español de cualquiera.
fn spanish(language: u16) -> bool {
    const LANG_SPANISH: u16 = 0x0a;
    language & 0x3ff == LANG_SPANISH
}

/// Un texto fijo en los dos idiomas, para constantes y tablas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
    es: &'static str,
    en: &'static str,
}

pub const fn text(es: &'static str, en: &'static str) -> Label {
    Label { es, en }
}

/// Un texto que se escribe igual en los dos idiomas.
pub const fn same(text: &'static str) -> Label {
    Label { es: text, en: text }
}

impl Label {
    pub fn get(self) -> &'static str {
        if english() { self.en } else { self.es }
    }

    /// Lo reconoce en cualquiera de los dos idiomas: hay archivos y avisos escritos
    /// antes de cambiarlo.
    pub fn is(self, text: &str) -> bool {
        text == self.es || text == self.en
    }

    pub fn starts(self, text: &str) -> bool {
        text.starts_with(self.es) || text.starts_with(self.en)
    }

    pub fn both(self) -> [&'static str; 2] {
        [self.es, self.en]
    }
}

/// Un número con la coma o el punto decimal del idioma.
pub fn decimal(number: String) -> String {
    if english() {
        number
    } else {
        number.replace('.', ",")
    }
}

/// `tr!("Guardar", "Save")`: el texto en el idioma elegido.
macro_rules! tr {
    ($es:expr, $en:expr $(,)?) => {
        if $crate::lang::english() { $en } else { $es }
    };
}

/// Como `format!`, con el mensaje en los dos idiomas y los mismos datos.
macro_rules! trf {
    ($es:literal, $en:literal $(, $($args:tt)*)?) => {
        if $crate::lang::english() {
            format!($en $(, $($args)*)?)
        } else {
            format!($es $(, $($args)*)?)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_espanol_de_cualquier_pais_abre_en_espanol() {
        // España, México, Chile y español latinoamericano.
        for language in [0x0c0a, 0x080a, 0x340a, 0x580a] {
            assert!(spanish(language), "{language:#x}");
        }
        // Inglés de Estados Unidos, portugués de Brasil y catalán.
        for language in [0x0409, 0x0416, 0x0403] {
            assert!(!spanish(language), "{language:#x}");
        }
    }

    #[test]
    fn un_texto_se_reconoce_en_los_dos_idiomas() {
        let name = text("Escritorio", "Desktop");
        assert!(name.is("Escritorio") && name.is("Desktop"));
        assert!(!name.is("FiveM"));
        assert!(name.starts("Desktop 2"));
    }

    #[test]
    fn el_idioma_elegido_se_guarda_y_lo_anterior_queda_en_automatico() {
        use crate::native_ui::preferences::Preferences;
        let old: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.language, Language::System);
        let saved = serde_json::to_string(&Preferences {
            language: Language::English,
            ..old
        })
        .unwrap();
        assert!(saved.contains(r#""language":"english""#), "{saved}");
        let restored: Preferences = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.language, Language::English);
    }
}
