//! Self-update from the fork's GitHub releases.
//!
//! The contract with the packaging work: a release tagged `voidlens-v<semver>` carries
//! `voidlens-x86_64-linux.tar.gz` with the `voidlens` binary inside, and `voidlens-x86_64-linux.tar.gz.sha256`
//! with its SHA-256. A newer release is offered, downloaded only when asked, checked against that
//! sum and swapped over the running binary with one rename in its own folder.

use anyhow::{Context as _, Result, bail, ensure};
use flate2::read::GzDecoder;
use gpui::{AppContext, Context, EventEmitter};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const REPOSITORY: &str = "Nxssie/voidlens";
pub const TAG_PREFIX: &str = "voidlens-v";
pub const ASSET: &str = "voidlens-x86_64-linux.tar.gz";
pub const RELEASES_PAGE: &str = "https://github.com/Nxssie/voidlens/releases";

/// A dotted version with an optional pre-release, as semver orders them: `1.2.0-rc.1 < 1.2.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('v');
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_owned())),
            Some(_) => return None,
            None => (text, None),
        };
        let mut numbers = core.split('.').map(|n| n.parse::<u64>().ok());
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];
        if numbers.next().is_some() {
            return None;
        }
        Some(Self { core: version, pre })
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::parse(tag.strip_prefix(TAG_PREFIX)?)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.core;
        write!(f, "{a}.{b}.{c}")?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_pre(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Dot-separated identifiers: numbers numerically and below words, words in ASCII order.
fn compare_pre(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
pub struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub page: String,
    pub published: Option<String>,
    pub archive: String,
    pub checksum: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The repository has no `voidlens-v*` release at all.
    NoReleases,
    /// The newest release is not newer than this build.
    UpToDate(Version),
    /// A newer release exists but lacks the archive or its checksum: nothing safe to install.
    Incomplete(Version, String),
    Newer(Offer),
}

/// Pick what to offer from the releases the API listed. Drafts and other tags are ignored.
pub fn verdict(releases: &[GithubRelease], current: &Version) -> Verdict {
    let Some((version, release)) = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| Some((Version::from_tag(&release.tag_name)?, release)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
    else {
        return Verdict::NoReleases;
    };
    if version <= *current {
        return Verdict::UpToDate(version);
    }
    let asset = |name: &str| release.assets.iter().find(|asset| asset.name == name);
    match (asset(ASSET), asset(&format!("{ASSET}.sha256"))) {
        (Some(archive), Some(checksum)) => Verdict::Newer(Offer {
            version,
            page: release.html_url.clone(),
            published: release.published_at.clone(),
            archive: archive.browser_download_url.clone(),
            checksum: checksum.browser_download_url.clone(),
            size: archive.size,
        }),
        _ => Verdict::Incomplete(version, release.html_url.clone()),
    }
}

/// The hex digest from a `.sha256` file: `sha256sum` output (`<hex>  <name>`) or a bare hex line.
/// A line that names a different file is not this archive's sum.
pub fn parse_checksum(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let hex = fields.next()?;
        let named = fields.next().map(|name| name.trim_start_matches('*'));
        let valid = hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit());
        (valid && named.is_none_or(|name| name == file)).then(|| hex.to_ascii_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn verify(bytes: &[u8], expected: &str) -> Result<()> {
    let actual = sha256_hex(bytes);
    ensure!(
        actual.eq_ignore_ascii_case(expected.trim()),
        trf!(
            "La suma SHA-256 no coincide (esperada {expected}, obtenida {actual})",
            "SHA-256 sum does not match (expected {expected}, got {actual})"
        )
    );
    Ok(())
}

/// The `voidlens` executable out of the release archive, wherever in it the packaging put it.
pub fn extract_binary(archive: &[u8]) -> Result<Vec<u8>> {
    let mut tar = tar::Archive::new(GzDecoder::new(archive));
    for entry in tar.entries().context(tr!(
        "Archivo de la versión dañado",
        "Damaged release archive"
    ))? {
        let mut entry = entry.context(tr!(
            "Archivo de la versión dañado",
            "Damaged release archive"
        ))?;
        let is_binary = entry.header().entry_type().is_file()
            && entry
                .path()
                .ok()
                .and_then(|path| path.file_name().map(|name| name == "voidlens"))
                .unwrap_or(false);
        if is_binary {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            ensure!(
                bytes.starts_with(b"\x7fELF"),
                tr!(
                    "El archivo `voidlens` de la versión no es un ejecutable",
                    "The release's `voidlens` file is not an executable"
                )
            );
            return Ok(bytes);
        }
    }
    bail!(tr!(
        "La versión no contiene el ejecutable `voidlens`",
        "The release does not contain the `voidlens` executable"
    ))
}

/// Swap `target` for `bytes` with one rename in the same folder, so the binary on disk is always
/// either the old one or the new one. The running process keeps its own copy until it restarts.
pub fn replace(target: &Path, bytes: &[u8]) -> Result<()> {
    let folder = target.parent().context(tr!(
        "El ejecutable no tiene carpeta",
        "The executable has no folder"
    ))?;
    let staged = folder.join(format!(".voidlens-update-{}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&staged)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
        file.sync_all()?;
        fs::rename(&staged, target)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&staged);
        return Err(error).with_context(|| {
            trf!(
                "No se pudo sustituir {} (¿instalado por el sistema?)",
                "Could not replace {} (installed by the system?)",
                target.display()
            )
        });
    }
    Ok(())
}

fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens-updater/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?)
}

pub fn check() -> Result<Verdict> {
    let current =
        Version::parse(CURRENT).context(tr!("Versión propia no válida", "Invalid own version"))?;
    let releases: Vec<GithubRelease> = client()?
        .get(format!(
            "https://api.github.com/repos/{REPOSITORY}/releases?per_page=50"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .context(tr!("GitHub no responde", "GitHub is not responding"))?
        .error_for_status()
        .context(tr!(
            "GitHub rechazó la consulta",
            "GitHub rejected the request"
        ))?
        .bytes()
        .context(tr!("GitHub no responde", "GitHub is not responding"))
        .and_then(|bytes| {
            serde_json::from_slice(&bytes).context(tr!(
                "Respuesta de GitHub no válida",
                "Invalid GitHub response"
            ))
        })?;
    Ok(verdict(&releases, &current))
}

/// Download, verify and install `offer` over `target`.
pub fn install(offer: &Offer, target: &Path) -> Result<()> {
    let client = client()?;
    let fetch = |url: &str| -> Result<Vec<u8>> {
        Ok(client
            .get(url)
            .send()?
            .error_for_status()?
            .bytes()?
            .to_vec())
    };
    let sums = fetch(&offer.checksum).context(tr!(
        "No se pudo descargar la suma SHA-256",
        "Could not download the SHA-256 sum"
    ))?;
    let expected = parse_checksum(&String::from_utf8_lossy(&sums), ASSET).context(tr!(
        "El archivo .sha256 no contiene una suma válida",
        "The .sha256 file does not contain a valid sum"
    ))?;
    let archive = fetch(&offer.archive).context(tr!(
        "No se pudo descargar la versión",
        "Could not download the release"
    ))?;
    verify(&archive, &expected)?;
    let binary = extract_binary(&archive)?;
    replace(target, &binary)
}

#[derive(Clone, Debug)]
pub enum Phase {
    Idle,
    Checking,
    NoReleases,
    UpToDate(Version),
    Incomplete(Version, String),
    Offered(Offer),
    Installing(Offer),
    Installed(Version),
    Failed(String),
}

pub struct UpdateChanged;

/// The update state the Ajustes page and the tab marker share.
pub struct Updater {
    pub phase: Phase,
    /// Where the running binary was at launch: after a swap `current_exe` names a deleted file.
    exe: Option<PathBuf>,
}

impl EventEmitter<UpdateChanged> for Updater {}

impl Updater {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            exe: std::env::current_exe().ok(),
        }
    }

    /// A newer version ready to download or install, for the tab marker.
    pub fn pending(&self) -> Option<&Version> {
        match &self.phase {
            Phase::Offered(offer) => Some(&offer.version),
            Phase::Installed(version) => Some(version),
            _ => None,
        }
    }

    fn set(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.emit(UpdateChanged);
        cx.notify();
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Checking | Phase::Installing(_)) {
            return;
        }
        self.set(Phase::Checking, cx);
        let task = cx.background_spawn(async move { check() });
        cx.spawn(async move |this, cx| {
            let phase = match task.await {
                Ok(Verdict::NoReleases) => Phase::NoReleases,
                Ok(Verdict::UpToDate(version)) => Phase::UpToDate(version),
                Ok(Verdict::Incomplete(version, page)) => Phase::Incomplete(version, page),
                Ok(Verdict::Newer(offer)) => Phase::Offered(offer),
                Err(error) => Phase::Failed(format!("{error:#}")),
            };
            let _ = this.update(cx, |this, cx| this.set(phase, cx));
        })
        .detach();
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        let Phase::Offered(offer) = &self.phase else {
            return;
        };
        let offer = offer.clone();
        let Some(target) = self.exe.clone() else {
            self.set(
                Phase::Failed(
                    tr!(
                        "No se encuentra el ejecutable en uso",
                        "The running executable cannot be found"
                    )
                    .into(),
                ),
                cx,
            );
            return;
        };
        self.set(Phase::Installing(offer.clone()), cx);
        let task = cx.background_spawn(async move { install(&offer, &target).map(|()| offer) });
        cx.spawn(async move |this, cx| {
            let phase = match task.await {
                Ok(offer) => Phase::Installed(offer.version),
                Err(error) => Phase::Failed(format!("{error:#}")),
            };
            let _ = this.update(cx, |this, cx| this.set(phase, cx));
        })
        .detach();
    }

    /// Start the installed binary and close this one.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let Some(exe) = self.exe.clone() else {
            return;
        };
        match std::process::Command::new(&exe).spawn() {
            Ok(_) => cx.quit(),
            Err(error) => self.set(
                Phase::Failed(trf!(
                    "No se pudo reiniciar Void Lens: {error}",
                    "Could not restart Void Lens: {error}"
                )),
                cx,
            ),
        }
    }
}

/// Build the shared updater, checking once now when the player allows it.
pub fn start(auto_check: bool, cx: &mut gpui::App) -> gpui::Entity<Updater> {
    cx.new(|cx| {
        let mut updater = Updater::new();
        if auto_check {
            updater.check(cx);
        }
        updater
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn release(tag: &str, assets: &[&str]) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            draft: false,
            html_url: format!("https://example.invalid/{tag}"),
            published_at: None,
            assets: assets
                .iter()
                .map(|name| GithubAsset {
                    name: (*name).into(),
                    browser_download_url: format!("https://example.invalid/{tag}/{name}"),
                    size: 1,
                })
                .collect(),
        }
    }

    #[test]
    fn versions_order_as_semver() {
        assert!(v("0.1.0") < v("0.1.1"));
        assert!(v("0.9.9") < v("0.10.0"));
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha.2") < v("1.0.0-alpha.10"));
        assert!(v("1.0.0-1") < v("1.0.0-beta"));
        assert_eq!(v("v1.2.3+build.5"), v("1.2.3"));
        assert_eq!(v("1.2.3-rc.1").to_string(), "1.2.3-rc.1");
        assert_eq!(Version::from_tag("voidlens-v0.2.0"), Some(v("0.2.0")));
        for bad in ["1.2", "1.2.3.4", "x.1.2", "1.2.3-", ""] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version::from_tag("v0.2.0"), None, "TennoScope's own tags");
    }

    #[test]
    fn the_newest_voidlens_release_with_both_assets_is_offered() {
        let current = v("0.1.0");
        let both = [ASSET, "voidlens-x86_64-linux.tar.gz.sha256"];
        assert_eq!(verdict(&[], &current), Verdict::NoReleases);
        assert_eq!(
            verdict(&[release("v3.0.0", &both)], &current),
            Verdict::NoReleases,
            "upstream TennoScope tags are not Void Lens releases"
        );
        assert_eq!(
            verdict(&[release("voidlens-v0.1.0", &both)], &current),
            Verdict::UpToDate(v("0.1.0"))
        );
        let mut draft = release("voidlens-v9.0.0", &both);
        draft.draft = true;
        let Verdict::Newer(offer) = verdict(
            &[
                release("voidlens-v0.2.0", &both),
                release("voidlens-v0.3.0-rc.1", &both),
                draft,
            ],
            &current,
        ) else {
            panic!("a newer release should be offered");
        };
        assert_eq!(offer.version, v("0.3.0-rc.1"));
        assert!(offer.archive.ends_with("/voidlens-x86_64-linux.tar.gz"));
        assert!(offer.checksum.ends_with(".tar.gz.sha256"));
        assert!(matches!(
            verdict(&[release("voidlens-v0.2.0", &[ASSET])], &current),
            Verdict::Incomplete(..)
        ));
    }

    #[test]
    fn checksums_parse_and_verify() {
        let hex = sha256_hex(b"voidlens");
        assert_eq!(hex.len(), 64);
        let sums = format!("{}  {ASSET}\n", hex.to_uppercase());
        assert_eq!(parse_checksum(&sums, ASSET), Some(hex.clone()));
        assert_eq!(
            parse_checksum(&format!("{hex}\n"), ASSET),
            Some(hex.clone())
        );
        assert_eq!(
            parse_checksum(&format!("{hex} *{ASSET}"), ASSET),
            Some(hex.clone())
        );
        assert_eq!(parse_checksum(&format!("{hex}  other.tar.gz"), ASSET), None);
        assert_eq!(parse_checksum("not a sum", ASSET), None);
        assert!(verify(b"voidlens", &hex).is_ok());
        assert!(verify(b"voidlens!", &hex).is_err());
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, path, *bytes).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn the_binary_comes_out_of_the_archive_and_replaces_the_target() {
        let elf: &[u8] = b"\x7fELFnew voidlens";
        let bytes = archive(&[("voidlens/README.md", b"hola"), ("voidlens/voidlens", elf)]);
        assert_eq!(extract_binary(&bytes).unwrap(), elf);
        assert!(extract_binary(&archive(&[("voidlens", b"#!/bin/sh")])).is_err());
        assert!(extract_binary(&archive(&[("other", elf)])).is_err());
        assert!(extract_binary(b"not gzip").is_err());

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("voidlens");
        fs::write(&target, b"old").unwrap();
        replace(&target, elf).unwrap();
        assert_eq!(fs::read(&target).unwrap(), elf);
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no staged file left"
        );
        assert!(replace(&dir.path().join("missing/voidlens"), elf).is_err());
    }
}
