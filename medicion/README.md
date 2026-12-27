# Recorder measurements · Mediciones de grabadores

Cut, OBS and Medal while recording a League of Legends match: 1080p, 120 FPS, 2-minute replay, Ryzen 5 5600X, RTX 3050, 16 GB, 27 December 2026. Averages over 120 s.

| | Cut 2.0.0 | OBS 33.0.3 | Medal |
| --- | --- | --- | --- |
| CPU | 0.6% | 3.0% | 2.7% |
| Private memory | 383 MB | 401 MB | 974 MB |
| Video encoder | 38% | 72% | 51% |
| Video memory | 54 MB | 179 MB | 376 MB |
| Codec and bitrate | H.264, 20 Mb/s | H.264, 20 Mb/s | HEVC, 29 Mb/s |

Read them as a first reference, not a general result:

- One run per program, at different moments of play. The FPS the game loses was not measured.
- **Medal is not directly comparable:** a clip saved after the run came out as HEVC at 29 Mb/s.
- OBS used NVENC preset `p5`, which affects encoder usage. No OBS clip was saved to check picture and bitrate.
- Run by the developer of Cut.

## En español

Una sola pasada por programa, en momentos distintos de una partida, sin medir los FPS que pierde el juego. La cifra de Medal no es directamente comparable porque su clip salió en HEVC a 29 Mb/s. OBS usó el preset `p5` y no se guardó un clip suyo. La prueba la hizo quien desarrolla Cut.

## Script

`medir-grabador.ps1` suma el consumo de los procesos de un grabador durante 120 s y añade una fila a `mediciones.csv`. It needs Windows and an NVIDIA GPU (`nvidia-smi`).

```powershell
.\medir-grabador.ps1 -Nombre Cut -Patron '^Cut$'
```

The rows behind the table are the ones at 19:57 (Cut), 20:02 (OBS) and 20:08 (Medal). Earlier rows are trial runs with other settings.
