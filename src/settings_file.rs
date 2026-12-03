//! Runtime settings shared by chat commands and the HTTP/WebSocket controls.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{NavigationSettings, SextantConfig};

// Serialize save, reload, and read-modify-write commands without holding the
// live settings lock over filesystem I/O on the render and player tick paths.
pub(super) static EDITS: Mutex<()> = Mutex::new(());
static FILE: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn bind(host: &dyn mod_api::Host) {
    FILE.get_or_init(|| {
        let path = std::env::var_os("SEXTANT_SETTINGS_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| host.instance_dir().join("config/sextant/settings.json"));
        let _edit = EDITS.lock().expect("Sextant settings writer poisoned");
        match read(&path) {
            Ok(settings) => crate::install_loaded_settings(settings),
            Err(err) => eprintln!("Sextant settings ({}): {err}", path.display()),
        }
        path
    });
}

fn path() -> Option<PathBuf> {
    FILE.get()
        .cloned()
        .or_else(|| std::env::var_os("SEXTANT_SETTINGS_FILE").map(PathBuf::from))
}

pub(super) fn load() -> io::Result<NavigationSettings> {
    match path() {
        Some(path) => read(&path),
        None => Ok(SextantConfig::from_env().navigation),
    }
}

fn read(path: &Path) -> io::Result<NavigationSettings> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(SextantConfig::from_env().navigation);
        }
        Err(err) => return Err(err),
    };
    let settings: NavigationSettings = serde_json::from_slice(&bytes)?;
    settings
        .validate()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid navigation settings"))?;
    Ok(settings)
}

pub(super) fn save(settings: &NavigationSettings) -> io::Result<()> {
    let Some(path) = path() else {
        return Ok(());
    };
    write(&path, settings)
}

fn write(path: &Path, settings: &NavigationSettings) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (pending, mut file) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let pending = path.with_added_extension(format!("{}.{}.tmp", std::process::id(), sequence));
        match fs::File::create_new(&pending) {
            Ok(file) => break (pending, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };
    let result = (|| {
        file.write_all(&serde_json::to_vec_pretty(settings)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    result
}

pub(super) fn report(error: &io::Error) {
    eprintln!(
        "Sextant settings ({}): {error}",
        path()
            .as_deref()
            .unwrap_or_else(|| Path::new("memory"))
            .display()
    );
}
