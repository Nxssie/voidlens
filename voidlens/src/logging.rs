//! Void Lens's own log: `logs/voidlens.log` under the data folder, one line per record, rotated to
//! `voidlens.log.1` past 1 MiB at startup. Warnings and errors also go to stderr. `VOIDLENS_LOG`
//! (`error`, `warn`, `info`, `debug`, `trace`) sets the level for Void Lens's crates; other crates,
//! gpui included, only log warnings and errors. The Diagnóstico report carries the last warnings
//! and errors, scrubbed with the rest of the report.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use log::{Level, LevelFilter, Log, Metadata, Record};

const FILE: &str = "voidlens.log";
const ROTATE_AT: u64 = 1024 * 1024;
/// The report reads at most this much of the end of the log.
const TAIL_WINDOW: usize = 256 * 1024;
/// And keeps at most this many warning and error lines.
const TAIL_LINES: usize = 20;
/// Crates whose info and debug records are Void Lens's own.
const OWN: [&str; 6] = [
    "voidlens",
    "app_core",
    "local_store",
    "warframe_acquisition",
    "warframe_market",
    "warframe_status",
];

pub fn dir(data: &Path) -> PathBuf {
    data.join("logs")
}

struct Logger {
    file: Mutex<File>,
    own: LevelFilter,
}

impl Logger {
    fn wanted(&self, metadata: &Metadata) -> bool {
        let crate_name = metadata.target().split("::").next().unwrap_or_default();
        let ceiling = if OWN.contains(&crate_name) {
            self.own
        } else {
            LevelFilter::Warn
        };
        metadata.level() <= ceiling
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.wanted(metadata)
    }

    fn log(&self, record: &Record) {
        if !self.wanted(record.metadata()) {
            return;
        }
        let line = line(
            &crate::report::utc_civil(crate::report::now()),
            record.level(),
            record.target(),
            &record.args().to_string(),
        );
        if record.level() <= Level::Warn {
            eprint!("{line}");
        }
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

/// `2026-12-13 10:00:00 UTC [WARN] voidlens::market: message`, newlines in the message folded so a
/// record stays one line.
fn line(stamp: &str, level: Level, target: &str, message: &str) -> String {
    format!(
        "{stamp} [{level}] {target}: {}\n",
        message.replace(['\r', '\n'], " ⏎ ")
    )
}

fn level_from(value: Option<&str>) -> LevelFilter {
    value
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(LevelFilter::Info)
}

/// Install the logger and a panic hook that records the panic before the default one prints it.
/// A second call, or a folder that cannot be written, leaves logging off rather than failing.
pub fn init(data: &Path) {
    let Ok(file) = open(&dir(data)) else {
        eprintln!(
            "Void Lens: no se pudo abrir el registro en {}",
            dir(data).display()
        );
        return;
    };
    let own = level_from(std::env::var("VOIDLENS_LOG").ok().as_deref());
    let logger = Logger {
        file: Mutex::new(file),
        own,
    };
    if log::set_boxed_logger(Box::new(logger)).is_err() {
        return;
    }
    log::set_max_level(own.max(LevelFilter::Warn));
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The stack names the caller: a panic inside GPUI says nothing about who reached it.
        let stack = std::backtrace::Backtrace::force_capture();
        log::error!(target: "voidlens::panic", "{info}\n{stack}");
        log::logger().flush();
        default(info);
    }));
    log::info!("Void Lens {} arrancado", crate::updater::CURRENT);
}

fn open(logs: &Path) -> std::io::Result<File> {
    fs::create_dir_all(logs)?;
    let path = logs.join(FILE);
    if fs::metadata(&path).is_ok_and(|m| m.len() > ROTATE_AT) {
        fs::rename(&path, logs.join(format!("{FILE}.1")))?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// The last warning and error lines of the log, oldest first, with repeats of the same message
/// in a row kept once. Empty when there is no log.
pub fn error_tail(data: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(dir(data).join(FILE)) else {
        return Vec::new();
    };
    let mut start = bytes.len().saturating_sub(TAIL_WINDOW);
    if start > 0 {
        start = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(start, |i| start + i + 1);
    }
    let kept = String::from_utf8_lossy(&bytes[start..])
        .lines()
        .filter(|line| message_of(line).is_some())
        .fold(Vec::<String>::new(), |mut out, line| {
            if out
                .last()
                .is_none_or(|last| message_of(last) != message_of(line))
            {
                out.push(line.to_owned());
            }
            out
        });
    kept[kept.len().saturating_sub(TAIL_LINES)..].to_vec()
}

/// Everything from the level token on: two lines that differ only in their time match.
fn message_of(line: &str) -> Option<&str> {
    line.find("[WARN]")
        .or_else(|| line.find("[ERROR]"))
        .map(|index| &line[index..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("voidlens-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[::core::prelude::v1::test]
    fn a_record_is_one_line() {
        assert_eq!(
            line("T", Level::Warn, "voidlens::market", "uno\ndos"),
            "T [WARN] voidlens::market: uno ⏎ dos\n"
        );
    }

    #[::core::prelude::v1::test]
    fn the_level_defaults_to_info() {
        assert_eq!(level_from(None), LevelFilter::Info);
        assert_eq!(level_from(Some("ruido")), LevelFilter::Info);
        assert_eq!(level_from(Some(" debug ")), LevelFilter::Debug);
    }

    #[::core::prelude::v1::test]
    fn other_crates_only_warn() {
        let data = scratch("filter");
        let logger = Logger {
            file: Mutex::new(open(&dir(&data)).unwrap()),
            own: LevelFilter::Debug,
        };
        let at =
            |level, target| logger.wanted(&Metadata::builder().level(level).target(target).build());
        assert!(at(Level::Debug, "voidlens::kiosk"));
        assert!(at(Level::Info, "warframe_market::client"));
        assert!(!at(Level::Info, "gpui::window"));
        assert!(at(Level::Warn, "gpui::window"));
        let _ = fs::remove_dir_all(data);
    }

    #[::core::prelude::v1::test]
    fn a_large_log_is_rotated() {
        let data = scratch("rotate");
        let logs = dir(&data);
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join(FILE), vec![b'x'; ROTATE_AT as usize + 1]).unwrap();
        drop(open(&logs).unwrap());
        assert_eq!(fs::metadata(logs.join(FILE)).unwrap().len(), 0);
        assert!(logs.join("voidlens.log.1").exists());
        let _ = fs::remove_dir_all(data);
    }

    #[::core::prelude::v1::test]
    fn the_tail_keeps_warnings_and_errors_once() {
        let data = scratch("tail");
        fs::create_dir_all(dir(&data)).unwrap();
        fs::write(
            dir(&data).join(FILE),
            "1 [INFO] voidlens: arrancado\n\
             2 [WARN] voidlens::market: sin red\n\
             3 [WARN] voidlens::market: sin red\n\
             4 [ERROR] voidlens::backend: fallo\n\
             5 [WARN] voidlens::market: sin red\n",
        )
        .unwrap();
        assert_eq!(
            error_tail(&data),
            [
                "2 [WARN] voidlens::market: sin red",
                "4 [ERROR] voidlens::backend: fallo",
                "5 [WARN] voidlens::market: sin red",
            ]
        );
        assert!(error_tail(&scratch("none")).is_empty());
        let _ = fs::remove_dir_all(data);
    }
}
