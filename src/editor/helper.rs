//! Proceso auxiliar que decodifica y exporta para la aplicación principal.
//!
//! Los decodificadores de Windows y el driver de la GPU retienen más de 100 MB aunque se
//! suelte todo lo que abrieron. Cut pasa horas en la bandeja, así que ese trabajo vive en
//! otro proceso que se cierra al terminar y devuelve toda su memoria.
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use super::{
    clip::Clip,
    export::{self, Exported, Request},
    player::{Image, Painter, Shot},
};
use crate::lang::{Label, text};
use crate::replay::Result;

pub const ARG: &str = "--media-helper";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// La aplicación principal lo pide al arrancar; el Editor ya es un proceso aparte.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Un pedido por línea, en JSON.
#[derive(serde::Deserialize, serde::Serialize)]
enum Order {
    Paint(Shot),
    Render {
        clip: PathBuf,
        request: Request,
        directory: PathBuf,
    },
}

/// Primer byte de cada respuesta.
const FAILED: u8 = 0;
const DONE: u8 = 1;
/// Avance de una exportación; el que pidió contesta con un byte: 1 para seguir.
const PROGRESS: u8 = 2;

const BROKEN: Label = text("El proceso de video se cerró.", "The video process closed.");

pub struct Helper {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Helper {
    pub fn start() -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg(ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BROKEN.get().into());
        };
        Ok(Self {
            child,
            input,
            output: BufReader::new(output),
        })
    }

    fn order(&mut self, order: &Order) -> Result<()> {
        let mut line = serde_json::to_vec(order)?;
        line.push(b'\n');
        self.input.write_all(&line).map_err(|_| BROKEN.get())?;
        Ok(())
    }

    /// El tipo de la próxima respuesta; un fallo ya llega como error.
    fn answer(&mut self) -> Result<u8> {
        let kind = read_array::<1>(&mut self.output).map_err(|_| BROKEN.get())?[0];
        if kind == FAILED {
            let text = read_block(&mut self.output).map_err(|_| BROKEN.get())?;
            return Err(String::from_utf8_lossy(&text).into_owned().into());
        }
        Ok(kind)
    }

    pub fn paint(&mut self, shot: &Shot) -> Result<Image> {
        self.order(&Order::Paint(shot.clone()))?;
        self.answer()?;
        Ok(read_image(&mut self.output)?)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `export::render`, en el proceso auxiliar si se pidió usarlo.
pub fn render(
    clip: &Clip,
    sources: &[Arc<Clip>],
    request: &Request,
    directory: &Path,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<Exported> {
    if !enabled() || !sources.is_empty() {
        return export::render(clip, sources, request, directory, progress);
    }
    let mut helper = Helper::start()?;
    helper.order(&Order::Render {
        clip: clip.path.clone(),
        request: Request {
            edit: request.edit.clone(),
            framing: request.framing,
            settings: request.settings,
            name: request.name.clone(),
        },
        directory: directory.to_path_buf(),
    })?;
    while helper.answer()? == PROGRESS {
        let value = f64::from_le_bytes(read_array(&mut helper.output)?);
        // Al cancelar, el auxiliar borra lo que llevaba y contesta con el error.
        let go = progress(value);
        helper.input.write_all(&[u8::from(go)])?;
    }
    Ok(serde_json::from_slice(&read_block(&mut helper.output)?)?)
}

/// El proceso auxiliar: atiende pedidos hasta que se cierre la entrada.
pub fn run() -> Result<()> {
    let _com = crate::com::Mta::enter()?;
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    let mut painter: Option<Painter> = None;
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 {
        let result = match serde_json::from_str(&line)? {
            Order::Paint(shot) => {
                let image = match &mut painter {
                    Some(painter) => painter.paint(&shot),
                    None => Painter::new().and_then(|new| painter.insert(new).paint(&shot)),
                };
                match image {
                    Ok(image) => {
                        output.write_all(&[DONE])?;
                        write_image(&mut output, &image)?;
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            Order::Render {
                clip,
                request,
                directory,
            } => {
                let mut last: Option<Instant> = None;
                let mut go = true;
                let mut report = |value: f64| {
                    let due = last.is_none_or(|at| at.elapsed() >= Duration::from_millis(90));
                    if go && due {
                        last = Some(Instant::now());
                        go = ask(&mut input, &mut output, value).unwrap_or(false);
                    }
                    go
                };
                let done = Clip::open(&clip)
                    .and_then(|clip| export::render(&clip, &[], &request, &directory, &mut report));
                match done {
                    Ok(done) => {
                        output.write_all(&[DONE])?;
                        write_block(&mut output, &serde_json::to_vec(&done)?)?;
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
        };
        if let Err(error) = result {
            output.write_all(&[FAILED])?;
            write_block(&mut output, error.to_string().as_bytes())?;
        }
        output.flush()?;
        line.clear();
    }
    Ok(())
}

/// Cuenta el avance y espera si hay que seguir.
fn ask(input: &mut impl Read, output: &mut impl Write, value: f64) -> io::Result<bool> {
    output.write_all(&[PROGRESS])?;
    output.write_all(&value.to_le_bytes())?;
    output.flush()?;
    Ok(read_array::<1>(input)?[0] == 1)
}

fn read_array<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_u32(input: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read_array(input)?))
}

fn read_block(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; read_u32(input)? as usize];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn write_block(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    output.write_all(&(bytes.len() as u32).to_le_bytes())?;
    output.write_all(bytes)
}

fn write_image(output: &mut impl Write, image: &Image) -> io::Result<()> {
    output.write_all(&image.width.to_le_bytes())?;
    output.write_all(&image.height.to_le_bytes())?;
    output.write_all(&(image.boxes.len() as u32).to_le_bytes())?;
    for (x, y, w, h) in &image.boxes {
        for value in [x, y, w, h] {
            output.write_all(&value.to_le_bytes())?;
        }
    }
    write_block(output, &image.data)
}

fn read_image(input: &mut impl Read) -> io::Result<Image> {
    let (width, height) = (read_u32(input)?, read_u32(input)?);
    let mut boxes = Vec::new();
    for _ in 0..read_u32(input)? {
        let mut value = || Ok::<_, io::Error>(f64::from_le_bytes(read_array(input)?));
        boxes.push((value()?, value()?, value()?, value()?));
    }
    Ok(Image {
        width,
        height,
        data: read_block(input)?,
        boxes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_imagen_llega_igual() -> io::Result<()> {
        let image = Image {
            width: 2,
            height: 1,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8],
            boxes: vec![(0.1, 0.2, 0.3, 0.4)],
        };
        let mut bytes = Vec::new();
        write_image(&mut bytes, &image)?;
        let back = read_image(&mut bytes.as_slice())?;
        assert_eq!((back.width, back.height), (2, 1));
        assert_eq!(back.data, image.data);
        assert_eq!(back.boxes, image.boxes);
        Ok(())
    }

    #[test]
    fn el_avance_espera_la_respuesta() -> io::Result<()> {
        for (reply, go) in [(1u8, true), (0, false)] {
            let mut sent = Vec::new();
            assert_eq!(ask(&mut [reply].as_slice(), &mut sent, 0.5)?, go);
            assert_eq!(sent[0], PROGRESS);
            assert_eq!(sent[1..], 0.5f64.to_le_bytes());
        }
        Ok(())
    }
}
