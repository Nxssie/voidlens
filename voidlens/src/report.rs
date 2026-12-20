//! The fault report of the Diagnóstico page: what each subsystem says, the stages of the last
//! acquisition and the display facts a capture bug is read from. Assembled as plain text, then
//! scrubbed with the same rules as TennoScope's `report.rs` (home folder, user name, IP and email
//! addresses) plus the two secrets a Full sync handles, the account ID and the nonce. Never carries
//! `EE.log` content.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use regex::Regex;

/// The state a subsystem row is struck with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Enabled, unimpaired and with nothing to do yet.
    Idle,
    /// Turned off by the access level or a setting. Not a fault.
    Off,
    Degraded,
    Failed,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            Self::Ready => tr!("LISTO", "READY"),
            Self::Idle => tr!("EN ESPERA", "IDLE"),
            Self::Off => tr!("APAGADO", "OFF"),
            Self::Degraded => tr!("DEGRADADO", "DEGRADED"),
            Self::Failed => tr!("FALLO", "FAILED"),
        }
    }

    /// The states app-core serialises its health rows with.
    pub fn from_core(state: &str) -> Self {
        match state {
            "ready" => Self::Ready,
            "idle" => Self::Idle,
            "degraded" => Self::Degraded,
            "failed" => Self::Failed,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub state: State,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    pub state: State,
    pub message: String,
}

/// The acquisition stages in app-core's order, under the names this page shows.
pub fn stage_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "game_discovery" => tr!("Localizar el juego", "Locate the game"),
        "memory_permission" => tr!("Permiso de memoria", "Memory permission"),
        "authorization_discovery" => tr!("Credenciales de sesión", "Session credentials"),
        "endpoint_fetch" => tr!("Descarga del inventario", "Inventory download"),
        "schema_validation" => tr!("Validación del inventario", "Inventory validation"),
        _ => return None,
    })
}

/// The stages of the last acquisition, from app-core's serialised health.
pub fn stages(health: &serde_json::Value) -> Vec<Stage> {
    health
        .get("acquisition_stages")
        .and_then(serde_json::Value::as_array)
        .map(|stages| {
            stages
                .iter()
                .filter_map(|stage| {
                    let key = stage.get("stage")?.as_str()?;
                    let name = stage_name(key)?;
                    Some(Stage {
                        name,
                        state: State::from_core(stage.get("state")?.as_str()?),
                        message: stage
                            .get("message")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub struct Meta {
    pub version: String,
    pub timestamp: String,
    pub access: String,
    /// `clave: valor` lines for the settings that change what Void Lens reads.
    pub settings: Vec<String>,
    /// The last warnings and errors of Void Lens's own log, from `logging::error_tail`.
    pub log_tail: Vec<String>,
}

/// The report as it is copied or saved, already scrubbed.
pub fn assemble(meta: &Meta, rows: &[Row], stages: &[Stage]) -> String {
    let mut text = format!(
        "Void Lens {} ({}/{}), {}\n",
        meta.version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        meta.timestamp
    );
    let session =
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| tr!("desconocida", "unknown").into());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_else(|_| tr!("escritorio desconocido", "unknown desktop").into());
    let display = if std::env::var_os("DISPLAY").is_some() {
        tr!("presente", "present")
    } else {
        tr!("ausente", "absent")
    };
    text.push_str(&trf!(
        "Pantalla: sesión {}, {}, DISPLAY {}\n",
        "Display: session {}, {}, DISPLAY {}\n",
        session,
        desktop,
        display
    ));
    text.push_str(&trf!("Acceso: {}\n", "Access: {}\n", meta.access));
    for line in &meta.settings {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(tr!("\nSubsistemas\n", "\nSubsystems\n"));
    for row in rows {
        text.push_str(&format!(
            "{}: {}, {}\n",
            row.label,
            row.state.word(),
            row.message
        ));
    }
    text.push_str(tr!("\nÚltima adquisición\n", "\nLast acquisition\n"));
    if stages.is_empty() {
        text.push_str(tr!(
            "(sin adquisición en esta sesión)\n",
            "(no acquisition this session)\n"
        ));
    }
    for stage in stages {
        text.push_str(&format!(
            "{}: {}, {}\n",
            stage.name,
            stage.state.word(),
            stage.message
        ));
    }
    text.push_str(tr!(
        "\nRegistro: últimos avisos y errores\n",
        "\nLog: last warnings and errors\n"
    ));
    if meta.log_tail.is_empty() {
        text.push_str(tr!("(ninguno)\n", "(none)\n"));
    }
    for line in &meta.log_tail {
        text.push_str(line);
        text.push('\n');
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let user = std::env::var("USER").ok();
    sanitize(
        &text,
        home.as_deref().unwrap_or(Path::new("")),
        user.as_deref(),
    )
}

/// Write the report to `reports/<stamp>/informe.txt` under the data folder and keep the newest
/// few. Returns the file.
pub fn save(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    let reports = dir.join("reports");
    let folder = reports.join(utc_stamp(now()));
    fs::create_dir_all(&folder)?;
    let file = folder.join("informe.txt");
    fs::write(&file, text)?;
    prune(&reports, 5);
    Ok(file)
}

fn prune(reports: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(reports) else {
        return;
    };
    // `YYYY-MM-DD-HHMMSSmmm` sorts chronologically.
    let mut folders: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    for stale in folders.iter().rev().skip(keep) {
        let _ = fs::remove_dir_all(stale);
    }
}

static IPV4: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").expect("valid"));
static IPV6: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){7}\b").expect("valid"));
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[a-zA-Z0-9._%+\-]+@[a-zA-Z0-9.\-]+\.[a-zA-Z]{2,}").expect("valid")
});
/// A Warframe account ID is a 24-digit hex object ID.
static ACCOUNT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b[0-9a-f]{24}\b").expect("valid"));
/// Whatever follows a key that names a secret.
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(nonce|accountid|account_id|token|authorization|steamid)(\s*[=:]\s*)[^\s,;&]+",
    )
    .expect("valid")
});

/// Scrub personal data and secrets out of report text.
pub fn sanitize(text: &str, home: &Path, username: Option<&str>) -> String {
    // Addresses and secrets first: a user name scrubbed out of an email would hide it from the
    // email pattern and leave its domain behind.
    let hidden = tr!("[oculto]", "[hidden]");
    let hidden_id = tr!("[id-oculto]", "[hidden-id]");
    let hidden_email = tr!("[email-oculto]", "[hidden-email]");
    let hidden_ip = tr!("[ip-oculta]", "[hidden-ip]");
    let user_placeholder = tr!("<usuario>", "<user>");
    let out = SECRET.replace_all(text, format!("$1$2{hidden}"));
    let out = ACCOUNT_ID.replace_all(&out, hidden_id);
    let out = EMAIL.replace_all(&out, hidden_email);
    let out = IPV6.replace_all(&out, hidden_ip);
    let mut out = IPV4.replace_all(&out, hidden_ip).into_owned();
    if let Some(home) = home.to_str().filter(|home| !home.is_empty()) {
        out = replace_bounded(&out, home, "~");
    }
    if let Some(username) = username.filter(|username| !username.is_empty()) {
        out = replace_bounded(&out, username, user_placeholder);
    }
    out
}

/// Replace each occurrence of `needle` not glued to a word character, so "bob" leaves "builder"
/// and "/home/bob" leaves "/home/bobx" alone.
fn replace_bounded(text: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find(needle) {
        let before = rest[..position].chars().next_back();
        let after = rest[position + needle.len()..].chars().next();
        let free = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
        out.push_str(&rest[..position]);
        if free(before) && free(after) {
            out.push_str(replacement);
        } else {
            out.push_str(needle);
        }
        rest = &rest[position + needle.len()..];
    }
    out.push_str(rest);
    out
}

pub fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// `YYYY-MM-DD-HHMMSSmmm` in UTC, for report folder names.
pub fn utc_stamp(elapsed: Duration) -> String {
    let (y, mo, d, h, mi, s) = civil(elapsed);
    format!(
        "{y:04}-{mo:02}-{d:02}-{h:02}{mi:02}{s:02}{:03}",
        elapsed.subsec_millis()
    )
}

/// `YYYY-MM-DD HH:MM:SS UTC`, for the report header.
pub fn utc_civil(elapsed: Duration) -> String {
    let (y, mo, d, h, mi, s) = civil(elapsed);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

fn civil(elapsed: Duration) -> (i64, u32, u32, u64, u64, u64) {
    let seconds = elapsed.as_secs();
    let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
    let rest = seconds % 86_400;
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Days since 1970-01-01 to a civil date, Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = year_of_era as i64 + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_carries_no_home_user_address_or_secret() {
        let text = "EE.log: LISTO, /home/bob/.local/share/Steam/EE.log\n\
                    builder bob /home/bobx\n\
                    Sync: FALLO, 401 from 10.0.0.12 for bob@example.com\n\
                    url ?accountId=5f1c2d3e4a5b6c7d8e9f0a1b&nonce=123456789 token: abc.def\n\
                    id 5F1C2D3E4A5B6C7D8E9F0A1B fe80:0:0:0:0:0:0:1";
        let out = sanitize(text, Path::new("/home/bob"), Some("bob"));
        assert!(out.contains("EE.log: LISTO, ~/.local/share/Steam/EE.log"));
        assert!(
            out.contains("builder <usuario> /home/bobx"),
            "only free-standing matches go: {out}"
        );
        assert!(out.contains("401 from [ip-oculta] for [email-oculto]"));
        assert!(out.contains("accountId=[oculto]&nonce=[oculto]"), "{out}");
        assert!(out.contains("token: [oculto]"), "{out}");
        assert!(out.contains("id [id-oculto] [ip-oculta]"), "{out}");
        for secret in [
            "5f1c2d3e",
            "123456789",
            "abc.def",
            "10.0.0.12",
            "example.com",
        ] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
    }

    #[test]
    fn stages_read_from_core_health_in_spanish() {
        let health = serde_json::json!({
            "acquisition_stages": [
                {"stage": "game_discovery", "state": "ready", "message": "found"},
                {"stage": "memory_permission", "state": "failed", "message": "denied"},
                {"stage": "unheard_of", "state": "ready", "message": "?"},
            ]
        });
        assert_eq!(
            stages(&health),
            vec![
                Stage {
                    name: "Localizar el juego",
                    state: State::Ready,
                    message: "found".into()
                },
                Stage {
                    name: "Permiso de memoria",
                    state: State::Failed,
                    message: "denied".into()
                },
            ]
        );
        assert!(stages(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn the_assembled_report_lists_rows_and_stages() {
        let meta = Meta {
            version: "0.1.0".into(),
            timestamp: "2026-12-13 10:00:00 UTC".into(),
            access: "OVERLAY".into(),
            settings: vec!["Suelo de precio: 5 pl".into()],
            log_tail: vec!["T [WARN] voidlens::market: sin red".into()],
        };
        let rows = [Row {
            label: "Lector de EE.log",
            state: State::Ready,
            message: "Escuchando EE.log".into(),
        }];
        let text = assemble(&meta, &rows, &[]);
        assert!(text.starts_with("Void Lens 0.1.0 ("));
        assert!(text.contains("Acceso: OVERLAY\nSuelo de precio: 5 pl\n"));
        assert!(text.ends_with("avisos y errores\nT [WARN] voidlens::market: sin red\n"));
        assert!(text.contains("Lector de EE.log: LISTO, Escuchando EE.log\n"));
        assert!(text.contains("(sin adquisición en esta sesión)"));
    }

    #[test]
    fn stamps_and_civil_dates_are_exact() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(20_670), (2026, 8, 5));
        let at = Duration::new(1_785_939_153, 456_000_000);
        assert_eq!(utc_stamp(at), "2026-08-05-141233456");
        assert_eq!(utc_civil(at), "2026-08-05 14:12:33 UTC");
    }

    #[test]
    fn saving_keeps_the_newest_five() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..7 {
            fs::create_dir_all(
                dir.path()
                    .join("reports")
                    .join(format!("2026-01-0{n}-000000000")),
            )
            .unwrap();
        }
        let file = save(dir.path(), "informe").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "informe");
        assert_eq!(fs::read_dir(dir.path().join("reports")).unwrap().count(), 5);
        assert!(file.parent().unwrap().exists());
    }
}
