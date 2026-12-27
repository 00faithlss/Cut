#![allow(non_snake_case)] // the binary is called "Cut"
// Never open a console behind the window, in debug builds either.
#![cfg_attr(windows, windows_subsystem = "windows")]

// Primero, porque los demás módulos usan `tr!` y `trf!`.
#[cfg(windows)]
#[macro_use]
mod lang;

#[cfg(windows)]
mod aac;
#[cfg(windows)]
mod annex_b;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture_gpu;
#[cfg(windows)]
mod clip_folder;
#[cfg(windows)]
mod clip_name;
#[cfg(windows)]
mod clip_space;
#[cfg(windows)]
mod codec;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod compat;
#[cfg(windows)]
mod controller;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod discord;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod export_folder;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod instance;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod link;
#[cfg(windows)]
mod log_reader;
#[cfg(windows)]
mod logs;
#[cfg(windows)]
mod mic_preview;
#[cfg(windows)]
mod microphone;
#[cfg(windows)]
mod mix;
#[cfg(windows)]
mod mixer_cache;
#[cfg(windows)]
mod mp4;
#[cfg(windows)]
mod native_ui;
#[cfg(windows)]
mod nvenc;
#[cfg(windows)]
mod photo;
#[cfg(windows)]
mod priority;
#[cfg(windows)]
mod recording;
#[cfg(windows)]
mod replay;
#[cfg(windows)]
mod scale;
#[cfg(windows)]
mod screenshot;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod telemetry;
#[cfg(windows)]
mod updates;
mod wave;

#[cfg(windows)]
fn main() {
    lang::init();
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some(std::ffi::OsStr::new(native_ui::editor::ARG)) {
        logs::init("editor");
        let light = args.next().is_some_and(|value| value == "light");
        let directory = args
            .next()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| export_folder::load(export_folder::Folder::Clips));
        if let Err(error) = native_ui::editor::run(light, directory, args.next().map(Into::into)) {
            log_error!("Cut Editor terminó con un error: {error}");
            logs::flush();
            editor::shell::error(None, &error.to_string());
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some(std::ffi::OsStr::new(editor::helper::ARG)) {
        logs::init("video");
        if let Err(error) = editor::helper::run() {
            log_warn!("El proceso de video terminó con un error: {error}");
            logs::flush();
            std::process::exit(1);
        }
        logs::flush();
        return;
    }
    if command.as_deref() == Some(std::ffi::OsStr::new(export_folder::PICKER_ARG)) {
        let owner = args.next().and_then(|value| value.to_str()?.parse().ok());
        let Some((owner, path)) = owner.zip(args.next()) else {
            std::process::exit(2);
        };
        let title = args
            .next()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| export_folder::Folder::Clips.title().to_string());
        if let Err(error) = export_folder::run_picker(owner, std::path::Path::new(&path), &title) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some(std::ffi::OsStr::new(link::WINDOW)) {
        logs::init("ventana");
        editor::helper::enable();
        let returning = args.next().is_some_and(|value| value == "1");
        let has_tray = args.next().is_some_and(|value| value == "1");
        if let Err(error) = native_ui::run(returning, has_tray, false) {
            log_error!("La ventana de Cut terminó con un error: {error}");
        }
        logs::flush();
        return;
    }
    if command.as_deref() == Some(std::ffi::OsStr::new(link::LIBRARY)) {
        logs::init("biblioteca");
        editor::helper::enable();
        let returning = args.next().is_some_and(|value| value == "1");
        let has_tray = args.next().is_some_and(|value| value == "1");
        if let Err(error) = native_ui::run(returning, has_tray, true) {
            log_error!("La Biblioteca terminó con un error: {error}");
        }
        logs::flush();
        return;
    }
    if command.as_deref() == Some(std::ffi::OsStr::new(native_ui::recorder::INDICATOR)) {
        let profile = args.next().unwrap_or_default();
        if native_ui::recorder::run_indicator(&profile.to_string_lossy()).is_err() {
            std::process::exit(1);
        }
        return;
    }
    logs::init("cut");
    let background = command.as_deref() == Some(std::ffi::OsStr::new(service::BACKGROUND));
    if let Err(error) = service::run(background) {
        log_error!("Cut terminó con un error: {error}");
        eprintln!("Cut: {error}");
    }
    logs::flush();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Cut requiere Windows.");
}
