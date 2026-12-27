use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Threading::CreateMutexW,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, DROPFILES, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, w},
};

use crate::replay::Result;

pub struct Presence(HANDLE);

impl Presence {
    pub fn open() -> Result<Self> {
        Ok(Self(unsafe {
            CreateMutexW(None, false, crate::instance::EDITOR_MUTEX)?
        }))
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn error(owner: Option<HWND>, detail: &str) {
    unsafe {
        MessageBoxW(
            owner,
            &HSTRING::from(detail),
            w!("Cut Editor"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn choose(owner: HWND, folder: &Path, audio: bool) -> Result<Option<PathBuf>> {
    let kind = if audio {
        (
            tr!(w!("Agregar audio"), w!("Add audio")),
            tr!(w!("Archivos de audio"), w!("Audio files")),
            w!("*.mp3;*.wav;*.m4a;*.aac;*.wma"),
        )
    } else {
        (
            tr!(w!("Abrir un clip"), w!("Open a clip")),
            tr!(w!("Clips MP4"), w!("MP4 clips")),
            w!("*.mp4"),
        )
    };
    pick_file(owner, Some(folder), kind)
}

/// Pide el ejecutable de un juego. Llamar desde un hilo propio.
pub fn choose_program(owner: isize) -> Result<Option<PathBuf>> {
    let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = pick_file(
        HWND(owner as *mut _),
        None,
        (
            tr!(w!("Añadir juego"), w!("Add game")),
            tr!(w!("Programas"), w!("Programs")),
            w!("*.exe"),
        ),
    );
    if ready {
        unsafe { CoUninitialize() };
    }
    result
}

fn pick_file(
    owner: HWND,
    folder: Option<&Path>,
    (title, name, extensions): (PCWSTR, PCWSTR, PCWSTR),
) -> Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(title)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: name,
            pszSpec: extensions,
        }])?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
        if let Some(folder) = folder
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                &HSTRING::from(folder.as_os_str()),
                None,
            )
        {
            dialog.SetFolder(&item)?;
        }
        if let Err(error) = dialog.Show(Some(owner)) {
            return if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                Ok(None)
            } else {
                Err(error.into())
            };
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(path.into()))
    }
}

pub fn reveal(path: &Path) -> Result<()> {
    crate::library::reveal(&[path.to_path_buf()])
}

pub fn copy(owner: HWND, path: &Path) -> Result<()> {
    copy_many(owner, &[path.to_path_buf()])
}

/// Varios archivos a la vez: la lista CF_HDROP lleva cada ruta terminada en cero y
/// un cero más al final.
pub fn copy_many(owner: HWND, paths: &[PathBuf]) -> Result<()> {
    let mut filename: Vec<u16> = Vec::new();
    for path in paths {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        filename.extend(absolute.as_os_str().encode_wide());
        filename.push(0);
    }
    filename.push(0);
    let header = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        fWide: true.into(),
        ..Default::default()
    };
    // CF_HDROP passes an absolute file path so Explorer and other applications
    // receive a file from the clipboard, with no copy of the video in memory.
    let mut data = vec![0u8; size_of::<DROPFILES>()];
    // SAFETY: `data` mide lo mismo que la cabecera, que no guarda punteros.
    unsafe {
        data.as_mut_ptr()
            .cast::<DROPFILES>()
            .write_unaligned(header)
    };
    data.extend(filename.iter().flat_map(|unit| unit.to_le_bytes()));
    fill_clipboard(owner, &[(CF_HDROP, &data)])
}

/// Una imagen, en PNG para los programas que lo leen y como mapa de bits para el resto.
pub fn copy_image(owner: HWND, image: &crate::photo::Copied) -> Result<()> {
    let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let formats = [(png, &*image.png), (CF_DIB, &*image.dib)];
    // Sin el formato registrado queda el mapa de bits.
    fill_clipboard(owner, &formats[usize::from(png == 0)..])
}

const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;

/// Reemplaza el contenido del portapapeles por estos formatos.
fn fill_clipboard(owner: HWND, formats: &[(u32, &[u8])]) -> Result<()> {
    unsafe {
        OpenClipboard(Some(owner))?;
        let result = EmptyClipboard().map_err(Into::into).and_then(|()| {
            formats
                .iter()
                .try_for_each(|(format, data)| put(*format, data))
        });
        let _ = CloseClipboard();
        result
    }
}

/// Llamar con el portapapeles abierto: Windows se queda con la memoria.
unsafe fn put(format: u32, bytes: &[u8]) -> Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let data = GlobalLock(memory);
        if data.is_null() {
            let error = windows::core::Error::from_thread();
            let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
            return Err(error.into());
        }
        data.cast::<u8>()
            .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(memory);
        let result = SetClipboardData(format, Some(HANDLE(memory.0)));
        if result.is_err() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
        }
        Ok(result.map(|_| ())?)
    }
}
