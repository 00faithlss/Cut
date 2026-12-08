//! Codificador AAC de Windows.
//!
//! Cada uno ocupa unos 7 MB y hay uno por pista: se crea directamente, sin la lista de
//! codificadores de Media Foundation, para que Windows lo libere al soltarlo.
use std::{mem::ManuallyDrop, sync::OnceLock, time::Duration};

use win_native_media::audio::EncodedAudio;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage},
    },
    core::{GUID, Result},
};

/// CLSID_AACMFTEncoder, declarado por el SDK en wmcodecdsp.h.
const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

pub struct Encoder {
    transform: IMFTransform,
    rate: u32,
    channels: u16,
}

impl Encoder {
    /// PCM de 16 bits entrelazado a AAC-LC; `bitrate` en bits por segundo.
    pub fn new(rate: u32, channels: u16, bitrate: u32) -> Result<Self> {
        static COM: OnceLock<bool> = OnceLock::new();
        unsafe {
            // Quien llama puede no haber iniciado COM en su hilo.
            COM.get_or_init(|| CoIncrementMTAUsage().is_ok());
            crate::editor::clip::start()?;
            let transform: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let format = |subtype: &GUID, bytes: u32| {
                let format = MFCreateMediaType()?;
                format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                format.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                format.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                format.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
                format.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(channels))?;
                format.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Result::Ok(format)
            };
            let frame = 2 * u32::from(channels);
            let input = format(&MFAudioFormat_PCM, rate * frame)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, frame)?;
            transform.SetInputType(0, &input, 0)?;
            let output = format(&MFAudioFormat_AAC, bitrate / 8)?;
            // 0x29: AAC-LC.
            output.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
            transform.SetOutputType(0, &output, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                transform,
                rate,
                channels,
            })
        }
    }

    pub fn encode(&self, pcm: &[u8], at: Duration, out: &mut Vec<EncodedAudio>) -> Result<()> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), data, pcm.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(pcm.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((at.as_nanos() / 100) as i64)?;
            let frames = (pcm.len() / (2 * usize::from(self.channels))) as i64;
            sample.SetSampleDuration(frames * 10_000_000 / i64::from(self.rate))?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.pull(out)
    }

    /// Lo que quedaba dentro del codificador.
    pub fn drain(&self, out: &mut Vec<EncodedAudio>) -> Result<()> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?
        };
        self.pull(out)
    }

    fn pull(&self, out: &mut Vec<EncodedAudio>) -> Result<()> {
        loop {
            unsafe {
                let info = self.transform.GetOutputStreamInfo(0)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1))?)?;
                let mut output = MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(sample)),
                    ..Default::default()
                };
                let result =
                    self.transform
                        .ProcessOutput(0, std::slice::from_mut(&mut output), &mut 0);
                let sample = ManuallyDrop::take(&mut output.pSample);
                ManuallyDrop::drop(&mut output.pEvents);
                match result {
                    Ok(()) => {}
                    Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(error) => return Err(error),
                }
                let Some(sample) = sample else {
                    continue;
                };
                let at = sample.GetSampleTime().unwrap_or(0).max(0) as u64;
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let bytes = std::slice::from_raw_parts(data, length as usize).to_vec();
                buffer.Unlock()?;
                out.push(EncodedAudio {
                    data: bytes,
                    timestamp: Duration::from_nanos(at * 100),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };

    fn private_bytes() -> usize {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                std::ptr::from_mut(&mut counters).cast(),
                std::mem::size_of_val(&counters) as u32,
            )
            .unwrap();
        }
        counters.PrivateUsage
    }

    #[test]
    fn el_codificador_devuelve_su_memoria() -> Result<()> {
        let run = || -> Result<()> {
            let mut out = Vec::new();
            let encoder = Encoder::new(48_000, 2, 128_000)?;
            for block in 0..8 {
                let at = Duration::from_millis(block * 21);
                encoder.encode(&[0; 4096], at, &mut out)?;
            }
            encoder.drain(&mut out)?;
            assert!(out.len() >= 8);
            Ok(())
        };
        run()?;
        let before = private_bytes();
        for _ in 0..40 {
            run()?;
        }
        // Las demás pruebas corren a la vez; 40 codificadores retenidos serían 280 MB.
        let grown = private_bytes().saturating_sub(before);
        assert!(grown < 200 << 20, "{} MB retenidos", grown >> 20);
        Ok(())
    }
}
