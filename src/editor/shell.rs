use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Threading::CreateMutexW,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, DROPFILES, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                SHOpenFolderAndSelectItems, SHParseDisplayName, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        },
    },
    core::{HRESULT, HSTRING, w},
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
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let (title, name, extensions) = if audio {
            (
                w!("Agregar audio"),
                w!("Archivos de audio"),
                w!("*.mp3;*.wav;*.m4a;*.aac;*.wma"),
            )
        } else {
            (w!("Abrir un clip"), w!("Clips MP4"), w!("*.mp4"))
        };
        dialog.SetTitle(title)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: name,
            pszSpec: extensions,
        }])?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(
            &HSTRING::from(folder.as_os_str()),
            None,
        ) {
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
    unsafe {
        let mut item = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut item, 0, None)?;
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        CoTaskMemFree(Some(item.cast()));
        Ok(result?)
    }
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
    unsafe {
        OpenClipboard(Some(owner))?;
        let result = (|| {
            EmptyClipboard()?;
            let memory = GlobalAlloc(
                GMEM_MOVEABLE,
                size_of::<DROPFILES>() + filename.len() * size_of::<u16>(),
            )?;
            let data = GlobalLock(memory);
            if data.is_null() {
                let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
                return Err(windows::core::Error::from_thread().into());
            }
            data.cast::<DROPFILES>().write(header);
            data.cast::<u8>()
                .add(size_of::<DROPFILES>())
                .cast::<u16>()
                .copy_from_nonoverlapping(filename.as_ptr(), filename.len());
            let _ = GlobalUnlock(memory);
            let result = SetClipboardData(15, Some(HANDLE(memory.0)));
            if result.is_err() {
                let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
            }
            Ok(result.map(|_| ())?)
        })();
        let _ = CloseClipboard();
        result
    }
}
