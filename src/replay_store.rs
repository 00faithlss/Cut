use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::{File, OpenOptions},
    io,
    os::windows::fs::{FileExt, OpenOptionsExt},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use win_native_media::encoder::EncodedSample;
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

use crate::codec::Parameters;

/// Tamaño de cada archivo del historial en disco. Un archivo se borra cuando ya no
/// queda en él ningún fotograma del historial ni de un clip que se esté guardando.
const CHUNK_BYTES: u64 = 16 * 1024 * 1024;
static CHUNK_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
enum Data {
    // Arc<Vec> adopta la asignación del encoder sin copiar el payload H.264.
    // Los snapshots comparten estos bytes aunque el historial expulse el GOP.
    Memory(Arc<Vec<u8>>),
    /// En un archivo temporal: Windows decide cuánto queda en caché y lo libera
    /// cuando otro programa necesita la memoria.
    Disk {
        file: Arc<File>,
        offset: u64,
        length: usize,
    },
}

#[derive(Clone)]
pub(crate) struct Frame {
    data: Data,
    pub timestamp: Duration,
    pub is_keyframe: bool,
}

impl Frame {
    /// Cuando viene del disco, el paquete ya es nuestro y se puede convertir
    /// en el mismo búfer sin tocar los fotogramas compartidos del replay.
    pub fn sample(&self, parameters: &Parameters) -> crate::replay::Result<Vec<u8>> {
        match self.bytes()? {
            Cow::Borrowed(bytes) => parameters.sample(bytes),
            Cow::Owned(bytes) => parameters.own_sample(bytes),
        }
    }

    pub fn bytes(&self) -> io::Result<Cow<'_, [u8]>> {
        match &self.data {
            Data::Memory(data) => Ok(Cow::Borrowed(data.as_slice())),
            Data::Disk {
                file,
                offset,
                length,
            } => {
                let mut data = vec![0; *length];
                let mut read = 0;
                while read < data.len() {
                    let count = file.seek_read(&mut data[read..], offset + read as u64)?;
                    if count == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    read += count;
                }
                Ok(Cow::Owned(data))
            }
        }
    }

    pub fn len(&self) -> usize {
        match &self.data {
            Data::Memory(data) => data.len(),
            Data::Disk { length, .. } => *length,
        }
    }

    #[cfg(test)]
    pub fn read_into(&self, data: &mut Vec<u8>) -> io::Result<()> {
        data.clear();
        data.extend_from_slice(&self.bytes()?);
        Ok(())
    }
}

/// Recibe lo que entrega el codificador. En memoria por defecto; en disco si se
/// eligió así, y de vuelta en memoria si el disco falla.
#[derive(Default)]
pub(crate) struct Writer {
    disk: bool,
    chunk: Option<Arc<File>>,
    offset: u64,
    #[cfg(test)]
    created: Vec<std::path::PathBuf>,
}

impl Writer {
    pub fn new(disk: bool) -> Self {
        Self {
            disk,
            ..Self::default()
        }
    }

    pub fn append(&mut self, packet: EncodedSample) -> io::Result<Frame> {
        let data = if self.disk {
            match self.write(&packet.data) {
                Ok(data) => data,
                Err(error) => {
                    crate::log_warn!(
                        "No se pudo escribir el historial en el disco; sigue en memoria: {error}"
                    );
                    self.disk = false;
                    self.chunk = None;
                    Data::Memory(Arc::new(packet.data))
                }
            }
        } else {
            Data::Memory(Arc::new(packet.data))
        };
        Ok(Frame {
            data,
            timestamp: packet.timestamp,
            is_keyframe: packet.is_keyframe,
        })
    }

    fn write(&mut self, data: &[u8]) -> io::Result<Data> {
        if self.chunk.is_none() || self.offset >= CHUNK_BYTES {
            let (file, _path) = open_chunk()?;
            #[cfg(test)]
            self.created.push(_path);
            self.chunk = Some(Arc::new(file));
            self.offset = 0;
        }
        let file = self.chunk.as_ref().unwrap();
        let mut written = 0;
        while written < data.len() {
            let count = file.seek_write(&data[written..], self.offset + written as u64)?;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            written += count;
        }
        let frame = Data::Disk {
            file: Arc::clone(file),
            offset: self.offset,
            length: written,
        };
        self.offset += written as u64;
        Ok(frame)
    }
}

/// Un archivo temporal que Windows borra al cerrarlo, también si Cut se cierra mal.
fn open_chunk() -> io::Result<(File, std::path::PathBuf)> {
    let directory = std::env::temp_dir();
    loop {
        let id = CHUNK_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("cut-historial-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(&path)
        {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result.map(|file| (file, path)),
        }
    }
}

#[derive(Default)]
pub(super) struct Buffer {
    // Cada GOP empieza con un fotograma que puede decodificarse por sí solo.
    groups: VecDeque<Vec<Frame>>,
    bytes: usize,
    /// Imágenes recibidas de Windows por segundo, sin las repeticiones de Cut.
    pub fresh_fps: Option<u32>,
    pub parameters: Parameters,
    pub error: Option<String>,
    /// Grabación manual en marcha: recibe cada fotograma que entra al historial.
    pub sink: Option<std::sync::mpsc::Sender<Frame>>,
}

impl Buffer {
    pub fn push(&mut self, frame: Frame, retain: Duration) {
        if let Some(sink) = &self.sink
            && sink.send(frame.clone()).is_err()
        {
            self.sink = None;
        }
        let cutoff = frame.timestamp.saturating_sub(retain);
        if frame.is_keyframe {
            // Un GOP dura lo mismo que el anterior: se reserva su tamaño y se
            // ajusta el que se cierra. Sin esto, a 144 o 165 FPS cada GOP queda
            // en 256 entradas por duplicación. Solo se mueven los metadatos;
            // los payloads siguen compartidos.
            let hint = self.groups.back_mut().map_or(0, |group| {
                group.shrink_to_fit();
                group.len()
            });
            self.groups.push_back(Vec::with_capacity(hint));
        }
        if let Some(group) = self.groups.back_mut() {
            self.bytes += frame.len();
            group.push(frame);
        }
        while self
            .groups
            .get(1)
            .is_some_and(|group| group[0].timestamp <= cutoff)
        {
            // Conserva como máximo el GOP que contiene el inicio de la ventana.
            let expired = self.groups.pop_front().unwrap();
            self.bytes -= expired.iter().map(|frame| frame.len()).sum::<usize>();
        }
    }

    pub fn timestamps(&self) -> Option<(Duration, Duration)> {
        Some((
            self.groups.front()?.first()?.timestamp,
            self.groups.back()?.last()?.timestamp,
        ))
    }

    pub fn frames(&self) -> impl Iterator<Item = &Frame> {
        self.groups.iter().flatten()
    }

    /// Desde el último fotograma clave hasta ahora.
    pub fn current_group(&self) -> &[Frame] {
        self.groups.back().map_or(&[], Vec::as_slice)
    }

    /// Los fotogramas de los últimos segundos, desde el fotograma clave anterior.
    pub fn last_frames(&self, last: Option<Duration>) -> impl Iterator<Item = &Frame> {
        let start = last
            .zip(self.timestamps())
            .map(|(last, (_, latest))| latest.saturating_sub(last))
            .and_then(|cutoff| {
                self.groups
                    .iter()
                    .rposition(|group| group[0].timestamp <= cutoff)
            })
            .unwrap_or(0);
        self.groups.iter().skip(start).flatten()
    }

    /// Bytes H.264 del historial activo; los snapshots conservan sus propias referencias.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(frame: &Frame) -> &Arc<Vec<u8>> {
        match &frame.data {
            Data::Memory(data) => data,
            Data::Disk { .. } => panic!("El fotograma está en el disco"),
        }
    }

    #[test]
    fn el_historial_en_disco_lee_lo_escrito_y_borra_sus_archivos() -> io::Result<()> {
        let mut writer = Writer::new(true);
        let mut history = Buffer::default();
        let mut paths = Vec::new();
        // Más de un archivo: 40 fotogramas de 1 MB.
        for index in 0..40u8 {
            let frame = writer.append(EncodedSample {
                data: vec![index; 1024 * 1024],
                timestamp: Duration::from_secs(u64::from(index)),
                is_keyframe: true,
            })?;
            assert!(matches!(frame.data, Data::Disk { .. }));
            assert_eq!(&*frame.bytes()?, vec![index; 1024 * 1024].as_slice());
            history.push(frame, Duration::from_secs(10));
        }
        let snapshot: Vec<_> = history.frames().cloned().collect();
        assert_eq!(snapshot.first().unwrap().bytes()?[0], 29);
        assert_eq!(history.bytes(), 11 * 1024 * 1024);
        paths.extend(writer.created.iter().cloned());
        assert!(paths.len() >= 3);
        drop((writer, history, snapshot));
        // Un archivo pendiente de borrar no se puede abrir: se busca en la carpeta.
        let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| paths.contains(path))
            .collect();
        assert!(left.is_empty(), "Quedaron archivos del historial: {left:?}");
        Ok(())
    }

    #[test]
    fn guarda_y_lee_sin_directorio_temporal_disponible() -> io::Result<()> {
        const CHILD: &str = "CUT_REPLAY_STORE_SIN_TEMP";
        if std::env::var_os(CHILD).is_some() {
            let mut writer = Writer::default();
            let frame = writer.append(EncodedSample {
                data: vec![0, 0, 0, 1, 0x65, 0xab],
                timestamp: Duration::from_secs(17),
                is_keyframe: true,
            })?;
            let mut bytes = vec![0xff; 20];
            frame.read_into(&mut bytes)?;
            assert_eq!(bytes, [0, 0, 0, 1, 0x65, 0xab]);
            assert_eq!(frame.timestamp, Duration::from_secs(17));
            assert!(frame.is_keyframe);
            return Ok(());
        }

        // El entorno cambia solo en el subproceso, sin interferir con otras pruebas.
        let missing = std::env::current_exe()?
            .with_file_name(format!("cut-sin-temporales-{}", std::process::id()));
        assert!(!missing.exists());
        let output = std::process::Command::new(std::env::current_exe()?)
            .arg("guarda_y_lee_sin_directorio_temporal_disponible")
            .arg("--nocapture")
            .env(CHILD, "1")
            .env("TMP", &missing)
            .env("TEMP", &missing)
            .output()?;
        assert!(
            output.status.success(),
            "El replay debe funcionar sin temporales:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(!missing.exists());
        Ok(())
    }

    #[test]
    fn veinte_minutos_retienen_solo_los_ultimos_120_o_600_segundos() -> io::Result<()> {
        for (seconds, expected_first, expected_count) in [(120, 1080, 3631), (600, 600, 18031)] {
            let mut writer = Writer::default();
            let mut history = Buffer::default();
            let retain = Duration::from_secs(seconds);
            // Veinte minutos y un segundo, a 30 FPS y con un GOP cada dos segundos.
            for index in 0..=36_030_u64 {
                let timestamp = Duration::from_nanos(index * 1_000_000_000 / 30);
                history.push(
                    writer.append(EncodedSample {
                        data: vec![index as u8; 32],
                        timestamp,
                        is_keyframe: index % 60 == 0,
                    })?,
                    retain,
                );
                if index > seconds * 30 && index % 300 == 0 {
                    let (first, latest) = history.timestamps().unwrap();
                    assert!(latest - first >= retain);
                    assert!(latest - first < retain + Duration::from_secs(2));
                    assert!(history.frames().next().unwrap().is_keyframe);
                }
            }
            assert_eq!(
                history.timestamps(),
                Some((
                    Duration::from_secs(expected_first),
                    Duration::from_secs(1201)
                ))
            );
            assert_eq!(history.frames().count(), expected_count);
            assert_eq!(history.bytes(), expected_count * 32);
        }
        Ok(())
    }

    #[test]
    fn el_clip_corto_empieza_en_el_fotograma_clave_anterior() -> io::Result<()> {
        let mut writer = Writer::default();
        let mut history = Buffer::default();
        for index in 0..=20u8 {
            let frame = writer.append(EncodedSample {
                data: vec![index],
                timestamp: Duration::from_secs(index.into()),
                is_keyframe: index % 4 == 0,
            })?;
            history.push(frame, Duration::from_secs(60));
        }
        let start = |last: Option<u64>| {
            let mut frames = history.last_frames(last.map(Duration::from_secs));
            let first = frames.next().unwrap();
            assert!(first.is_keyframe);
            first.timestamp.as_secs()
        };
        assert_eq!(start(None), 0);
        assert_eq!(start(Some(5)), 12);
        assert_eq!(start(Some(4)), 16);
        // Más largo que lo disponible: todo el historial.
        assert_eq!(start(Some(600)), 0);
        Ok(())
    }

    #[test]
    fn snapshot_lee_bytes_originales_mientras_el_buffer_expulsa_y_recibe_frames() -> io::Result<()>
    {
        let mut writer = Writer::default();
        let mut history = Buffer::default();
        let mut saved = Vec::new();
        let retain = Duration::from_secs(2);
        for index in 0..=4u8 {
            let frame = writer.append(EncodedSample {
                data: vec![index; 4096],
                timestamp: Duration::from_secs(index.into()),
                is_keyframe: index % 2 == 0,
            })?;
            history.push(frame, retain);
            if index == 4 {
                saved = history.frames().cloned().collect();
            }
        }
        assert_eq!(saved.len(), 3);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| -> io::Result<()> {
            let exporter = scope.spawn({
                let barrier = Arc::clone(&barrier);
                move || -> io::Result<()> {
                    barrier.wait();
                    let mut bytes = Vec::new();
                    for _ in 0..32 {
                        for (index, frame) in saved.iter().enumerate() {
                            frame.read_into(&mut bytes)?;
                            assert_eq!(bytes.len(), 4096);
                            assert!(bytes.iter().all(|byte| *byte == index as u8 + 2));
                        }
                    }
                    Ok(())
                }
            });
            barrier.wait();
            for index in 5..=41u8 {
                history.push(
                    writer.append(EncodedSample {
                        data: vec![index; 4096],
                        timestamp: Duration::from_secs(index.into()),
                        is_keyframe: index % 2 == 0,
                    })?,
                    retain,
                );
            }
            assert_eq!(
                history.timestamps().unwrap(),
                (Duration::from_secs(38), Duration::from_secs(41))
            );
            drop((history, writer));
            exporter.join().unwrap()
        })?;
        Ok(())
    }

    #[test]
    fn adopta_el_vec_del_encoder_y_snapshot_comparte_sus_bytes() -> io::Result<()> {
        let mut data = Vec::with_capacity(4096);
        data.extend_from_slice(&[0, 0, 0, 1, 0x65, 0xab]);
        let original = data.as_ptr();
        let mut writer = Writer::default();
        let frame = writer.append(EncodedSample {
            data,
            timestamp: Duration::from_millis(1234),
            is_keyframe: true,
        })?;
        assert_eq!(memory(&frame).as_ptr(), original);
        let snapshot = frame.clone();
        assert!(Arc::ptr_eq(memory(&frame), memory(&snapshot)));
        let mut bytes = vec![0xff; 4096];
        snapshot.read_into(&mut bytes)?;
        assert_eq!(bytes, [0, 0, 0, 1, 0x65, 0xab]);
        assert_eq!(snapshot.timestamp, Duration::from_millis(1234));
        assert!(snapshot.is_keyframe);
        Ok(())
    }

    #[test]
    fn expulsion_libera_el_payload_al_salir_el_ultimo_snapshot() -> io::Result<()> {
        let mut writer = Writer::default();
        let mut history = Buffer::default();
        let frame = writer.append(EncodedSample {
            data: vec![0xab; 4096],
            timestamp: Duration::ZERO,
            is_keyframe: true,
        })?;
        let payload = Arc::downgrade(memory(&frame));
        history.push(frame, Duration::from_secs(2));
        let snapshot: Vec<_> = history.frames().cloned().collect();
        for second in [2, 4] {
            history.push(
                writer.append(EncodedSample {
                    data: vec![second as u8; 32],
                    timestamp: Duration::from_secs(second),
                    is_keyframe: true,
                })?,
                Duration::from_secs(2),
            );
        }
        assert_eq!(history.frames().count(), 2);
        assert_eq!(history.bytes(), 64);
        assert_eq!(payload.strong_count(), 1);
        drop((history, writer));
        assert_eq!(payload.strong_count(), 1);
        let mut bytes = Vec::new();
        snapshot[0].read_into(&mut bytes)?;
        assert_eq!(bytes, vec![0xab; 4096]);
        drop(snapshot);
        assert!(payload.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn bytes_cuenta_solo_payload_activo_y_descarta_frames_sin_keyframe() -> io::Result<()> {
        let mut writer = Writer::default();
        let mut history = Buffer::default();
        let retain = Duration::from_secs(2);
        assert_eq!(history.bytes(), 0);
        assert_eq!(history.timestamps(), None);
        for (second, keyframe, length, expected_bytes) in [
            (0, false, 2000, 0),
            (1, true, 3, 3),
            (2, false, 7, 10),
            (3, true, 11, 21),
            (5, true, 13, 24),
        ] {
            history.push(
                writer.append(EncodedSample {
                    data: vec![second as u8; length],
                    timestamp: Duration::from_secs(second),
                    is_keyframe: keyframe,
                })?,
                retain,
            );
            assert_eq!(history.bytes(), expected_bytes);
        }
        assert_eq!(
            history.timestamps(),
            Some((Duration::from_secs(3), Duration::from_secs(5)))
        );
        Ok(())
    }
}
