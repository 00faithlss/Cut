//! Prioridad de los hilos y de la GPU de la captura.
//!
//! Con el juego ocupando la CPU y la GPU, la captura, el escalado y el codificador
//! quedan esperando turno y el replay rellena los huecos repitiendo imágenes.
//! Subir la prioridad no cambia la calidad: sólo evita esas esperas.

use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice},
        System::Threading::{
            AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
            SetThreadPriority, THREAD_PRIORITY,
        },
    },
    core::{HSTRING, Interface},
};

/// Registro del hilo en el programador multimedia de Windows (MMCSS); se revierte al soltarlo.
pub struct ThreadBoost(Option<HANDLE>);

impl Drop for ThreadBoost {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
    }
}

/// Registra el hilo actual en la tarea MMCSS `task` ("Capture", "Audio"…). Si Windows
/// no lo permite, sube su prioridad normal a `fallback`.
pub fn boost_thread(task: &str, fallback: THREAD_PRIORITY) -> ThreadBoost {
    let mut index = 0;
    match unsafe { AvSetMmThreadCharacteristicsW(&HSTRING::from(task), &mut index) } {
        Ok(handle) => ThreadBoost(Some(handle)),
        Err(error) => {
            crate::log_warn!("MMCSS «{task}» no disponible ({error}); se usa prioridad alta.");
            raise_thread(fallback);
            ThreadBoost(None)
        }
    }
}

/// Sube la prioridad del hilo actual sin MMCSS.
pub fn raise_thread(priority: THREAD_PRIORITY) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), priority);
    }
}

/// Pide a Windows que atienda antes el trabajo de GPU de este dispositivo
/// (escalado y codificación) cuando el juego la tiene ocupada.
pub fn boost_gpu(device: &ID3D11Device) {
    let Ok(dxgi) = device.cast::<IDXGIDevice>() else {
        return;
    };
    // Los valores más altos pueden requerir privilegios: se prueba de mayor a menor.
    for priority in [7, 5, 3, 1] {
        if unsafe { dxgi.SetGPUThreadPriority(priority) }.is_ok() {
            crate::log_info!("Prioridad de GPU de la captura: {priority}.");
            return;
        }
    }
    crate::log_warn!("Windows no permitió subir la prioridad de GPU de la captura.");
}
