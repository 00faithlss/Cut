//! Lee los registros que escribe `logs` para mostrarlos en Ajustes: junta los de todos los
//! procesos de Cut en una sola lista, por hora.
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::lang::{Label, text};
use crate::logs::{self, Level};

/// Los procesos que escriben registros, por el nombre de su archivo.
const NAMES: [&str; 5] = ["cut", "ventana", "biblioteca", "editor", "video"];
/// Largo de "2026-12-24 15:38:18.704".
const STAMP: usize = 23;

/// Un suceso, con todas sus líneas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub stamp: String,
    pub level: Level,
    /// La parte de Cut de la que habla.
    pub area: String,
    pub text: String,
}

impl Record {
    /// "15:38:18".
    pub fn time(&self) -> &str {
        self.stamp.get(11..19).unwrap_or_default()
    }

    /// El comienzo de una sesión de Cut o de una de sus ventanas.
    pub fn start(&self) -> bool {
        self.text.starts_with("Cut ") && self.text.contains(" iniciado (")
    }

    /// Como en el archivo, para pegarla en un reporte.
    pub fn line(&self) -> String {
        format!(
            "{} {} [{}] {}",
            self.stamp,
            self.level.tag(),
            self.area,
            self.text
        )
    }
}

/// Qué sucesos se muestran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    /// Todo menos las mediciones periódicas.
    #[default]
    Events,
    /// Avisos y errores.
    Problems,
    Errors,
    All,
}

impl Show {
    pub const ALL: [(Self, Label); 4] = [
        (Self::Events, text("Sucesos", "Events")),
        (Self::Problems, text("Avisos", "Warnings")),
        (Self::Errors, text("Errores", "Errors")),
        (Self::All, text("Todo", "All")),
    ];

    pub fn has(self, level: Level) -> bool {
        match self {
            Self::Events => level != Level::Detail,
            Self::Problems => matches!(level, Level::Warn | Level::Error),
            Self::Errors => level == Level::Error,
            Self::All => true,
        }
    }
}

fn is_stamp(text: &str) -> bool {
    text.len() == STAMP
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b' ',
            13 | 16 => b == b':',
            19 => b == b'.',
            _ => b.is_ascii_digit(),
        })
}

/// `source` nombra la parte en las líneas anteriores a la 1.0.1, que no la llevaban.
fn parse(text: &str, source: &str) -> Vec<Record> {
    let mut records: Vec<Record> = Vec::new();
    for line in text.lines() {
        let head = line
            .get(..STAMP)
            .filter(|stamp| is_stamp(stamp))
            .and_then(|stamp| {
                let rest = line.get(STAMP + 1..)?;
                let level = Level::ALL
                    .into_iter()
                    .find(|level| rest.starts_with(level.tag()))?;
                Some((stamp, level, rest.get(level.tag().len() + 1..)?))
            });
        let Some((stamp, level, rest)) = head else {
            // Sigue el mensaje anterior.
            if let Some(record) = records.last_mut().filter(|_| !line.trim().is_empty()) {
                record.text.push('\n');
                record
                    .text
                    .push_str(line.strip_prefix(logs::INDENT).unwrap_or(line));
            }
            continue;
        };
        let (area, text) = rest
            .strip_prefix('[')
            .and_then(|rest| rest.split_once("] "))
            .filter(|(area, _)| area.chars().all(char::is_alphabetic))
            .unwrap_or((source, rest));
        records.push(Record {
            stamp: stamp.to_owned(),
            level,
            area: area.to_owned(),
            text: text.to_owned(),
        });
    }
    records
}

/// Los archivos con fecha de los procesos de Cut: su día, el proceso y la ruta.
fn files(dir: &Path) -> Vec<(String, &'static str, PathBuf)> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let (day, name) = NAMES
                .into_iter()
                .find_map(|name| Some((logs::file_day(&file, name)?, name)))?;
            Some((day.to_owned(), name, entry.path()))
        })
        .collect()
}

/// Un día de registros.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Day {
    /// "2026-12-24"; vacío si no hay registros.
    pub date: String,
    /// Los días que se pueden abrir, del más reciente al más antiguo.
    pub days: Vec<String>,
    /// Lo que ocupan sus archivos: si no cambia, no hay nada nuevo que leer.
    pub bytes: u64,
    /// Del más reciente al más antiguo.
    pub records: Vec<Record>,
}

/// Lee el día pedido o, sin él, el último. `None` si es lo mismo que ya se leyó en `known`.
pub fn read(dir: &Path, wanted: Option<&str>, known: Option<(&str, u64)>) -> Option<Day> {
    let files = files(dir);
    let mut days: Vec<String> = files.iter().map(|(day, ..)| day.clone()).collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();
    let date = wanted
        .filter(|day| days.iter().any(|other| other == day))
        .or(days.first().map(String::as_str))
        .unwrap_or_default()
        .to_owned();
    let mut paths: Vec<(&'static str, PathBuf, u64)> = files
        .into_iter()
        .filter(|(day, ..)| *day == date)
        .map(|(_, name, path)| {
            let bytes = fs::metadata(&path).map_or(0, |meta| meta.len());
            (name, path, bytes)
        })
        .collect();
    let bytes = paths.iter().map(|(.., bytes)| bytes).sum();
    if known == Some((date.as_str(), bytes)) {
        return None;
    }
    // `read_dir` no promete un orden y a la misma hora manda el de los archivos.
    paths.sort_by(|a, b| a.1.cmp(&b.1));
    let mut records: Vec<Record> = paths
        .iter()
        .filter_map(|(name, path, _)| Some((name, fs::read(path).ok()?)))
        .flat_map(|(name, bytes)| parse(&String::from_utf8_lossy(&bytes), name))
        .collect();
    records.sort_by(|a, b| a.stamp.cmp(&b.stamp));
    records.reverse();
    Some(Day {
        date,
        days,
        bytes,
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_lineas_nuevas_antiguas_y_de_varias_lineas() {
        let text = "2026-12-24 15:38:18.704 INFO  [captura] La captura está recibiendo video.\r\n\
            2026-12-24 15:38:19.000 ERROR [clips] No se pudo guardar el clip: sin espacio\r\n    os error 112\r\n\
            2026-12-23 10:00:00.000 AVISO La captura dejó de recibir video ([x] y).\r\n\
            basura\r\n";
        let records = parse(text, "cut");
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].area, "captura");
        assert_eq!(records[0].time(), "15:38:18");
        assert_eq!(records[0].line(), text.lines().next().unwrap());
        assert_eq!(records[1].level, Level::Error);
        assert_eq!(
            records[1].text,
            "No se pudo guardar el clip: sin espacio\nos error 112"
        );
        // Sin parte: la del proceso que la escribió.
        assert_eq!(records[2].area, "cut");
        assert_eq!(records[2].level, Level::Warn);
        assert!(records[2].text.starts_with("La captura dejó"));
        assert!(parse("sin fecha\r\n", "cut").is_empty());
    }

    #[test]
    fn junta_los_procesos_de_un_dia_por_hora() {
        let dir = std::env::temp_dir().join(format!("cut-registros-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let line = |time: &str, text: &str| format!("2026-12-24 {time}.000 INFO  [cut] {text}\r\n");
        for (file, text) in [
            ("cut-2026-12-24.1.log", line("10:00:00", "a")),
            (
                "cut-2026-12-24.log",
                [line("11:00:00", "b"), line("13:00:00", "d")].concat(),
            ),
            ("editor-2026-12-24.log", line("12:00:00", "c")),
            ("cut-2026-12-23.log", line("09:00:00", "ayer")),
            ("actualizacion.log", "otra cosa".into()),
        ] {
            fs::write(dir.join(file), text).unwrap();
        }
        let day = read(&dir, None, None).unwrap();
        assert_eq!(day.date, "2026-12-24");
        assert_eq!(day.days, ["2026-12-24", "2026-12-23"]);
        let texts: Vec<_> = day.records.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["d", "c", "b", "a"]);
        assert_eq!(read(&dir, None, Some((&day.date, day.bytes))), None);
        let other = read(&dir, Some("2026-12-23"), Some((&day.date, day.bytes))).unwrap();
        assert_eq!(other.records.len(), 1);
        // Un día que ya se borró lleva al último.
        assert_eq!(read(&dir, Some("2026-01-01"), None).unwrap().date, day.date);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(read(&dir, None, None), Some(Day::default()));
    }

    #[test]
    fn cada_filtro_muestra_lo_suyo() {
        let shown = |show: Show| Level::ALL.into_iter().filter(|l| show.has(*l)).count();
        assert_eq!(Show::ALL.map(|(show, _)| shown(show)), [3, 2, 1, 4]);
        assert!(!Show::default().has(Level::Detail));
    }
}
