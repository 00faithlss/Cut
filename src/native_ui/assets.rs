//! Embedded SVG icons (assets/icons/*.svg) served to GPUI's `svg()` element.
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &str)] = &[
            $((concat!("icons/", $name, ".svg"), include_str!(concat!("../../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons!(
    "add_audio",
    "add_video",
    "ahead5",
    "alert",
    "arrow",
    "back5",
    "bulb",
    "camera",
    "chart",
    "check",
    "chev",
    "chevl",
    "chevr",
    "clock",
    "close_gap",
    "copy",
    "cursor",
    "cut_after",
    "cut_before",
    "discord",
    "dots",
    "expand",
    "external",
    "film",
    "fit",
    "flag",
    "folder",
    "frame_next",
    "frame_prev",
    "freeze",
    "full_off",
    "full_on",
    "game",
    "github",
    "globe",
    "grid",
    "info",
    "key",
    "keyboard",
    "library",
    "license",
    "list",
    "loop",
    "magnet",
    "mark_accent",
    "mark_body",
    "mark_eye",
    "mark_fin",
    "mark_shade",
    "mic",
    "minus",
    "monitor",
    "moon",
    "mute",
    "pause",
    "plus",
    "pencil",
    "play",
    "pointer",
    "redo",
    "refresh",
    "reset",
    "save",
    "scissors",
    "search",
    "shrink",
    "sliders",
    "sound",
    "spark",
    "split",
    "spotify",
    "square",
    "star",
    "star_on",
    "sun",
    "swap",
    "text",
    "to_in",
    "to_out",
    "trash",
    "undo",
    "upload",
    "wave",
    "window",
    "x",
    "zoom_in",
    "zoom_out",
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}
