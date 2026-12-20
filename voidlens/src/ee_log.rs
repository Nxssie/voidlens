//! Where Warframe's `EE.log` is: `VOIDLENS_EE_LOG` for one launch, the path saved in Ajustes, or the
//! usual Steam prefixes. The log follower reads it once when it starts, so a change in Ajustes
//! takes effect on the next launch.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// The saved path as it stood when this launch began.
static CONFIGURED: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Fix the saved path for this launch. Later calls change nothing.
pub fn configure(saved: Option<&Path>) {
    let _ = CONFIGURED.set(saved.map(Path::to_path_buf));
}

/// The saved path the log follower should use in place of detection, if any.
pub fn configured() -> Option<PathBuf> {
    CONFIGURED.get().cloned().flatten()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Environment,
    Setting,
    Detected,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Environment => tr!(
                "variable VOIDLENS_EE_LOG",
                "VOIDLENS_EE_LOG environment variable"
            ),
            Self::Setting => tr!("ruta de Ajustes", "Settings path"),
            Self::Detected => tr!("detección automática", "automatic detection"),
        }
    }
}

/// The path this launch follows, and why. Same order as the follower: environment, then the saved
/// path, then the Steam prefixes.
pub fn resolved() -> (PathBuf, Source) {
    if let Some(path) = std::env::var_os("VOIDLENS_EE_LOG") {
        return (path.into(), Source::Environment);
    }
    if let Some(path) = configured() {
        return (path, Source::Setting);
    }
    (detected(), Source::Detected)
}

/// The first Steam prefix that holds an `EE.log`, else where the default library would hold it.
pub fn detected() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let suffix =
        "steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log";
    [
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ]
    .iter()
    .map(|base| home.join(base).join(suffix))
    .find(|path| path.is_file())
    .unwrap_or_else(|| home.join(".local/share/Steam").join(suffix))
}
