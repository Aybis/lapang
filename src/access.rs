//! Full Disk Access. macOS has no API to request it: the user turns it on in System
//! Settings, so the app can only detect it and lead them there.

use std::fs::File;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Command;

const SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

/// Paths that only open with Full Disk Access. Nothing is read from them. The system
/// privacy database is the reliable one: the per-user copy is absent on some Macs.
fn probes() -> [PathBuf; 3] {
    let home = crate::scan::home();
    [
        PathBuf::from("/Library/Application Support/com.apple.TCC/TCC.db"),
        home.join("Library/Safari"),
        home.join("Library/Mail"),
    ]
}

pub fn report() -> Vec<(PathBuf, String)> {
    probes()
        .into_iter()
        .map(|p| {
            let result = match File::open(&p) {
                Ok(_) => "terbuka".to_owned(),
                Err(e) => e.to_string(),
            };
            (p, result)
        })
        .collect()
}

/// A probe that does not exist proves nothing, so only a refusal counts.
pub fn has_full_disk_access() -> bool {
    probes()
        .iter()
        .all(|p| !matches!(File::open(p), Err(e) if e.kind() == ErrorKind::PermissionDenied))
}

pub fn open_settings() -> std::io::Result<()> {
    Command::new("open").arg(SETTINGS).spawn().map(drop)
}

/// The `.app` this binary runs from, if it was bundled.
pub fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(PathBuf::from)
}

pub fn reveal_app() -> std::io::Result<()> {
    let app = bundle().ok_or_else(|| std::io::Error::other("tidak dijalankan dari Lapang.app"))?;
    Command::new("open").arg("-R").arg(app).spawn().map(drop)
}

/// A new permission only applies to a fresh process.
pub fn relaunch() -> std::io::Result<()> {
    let app =
        bundle().ok_or_else(|| std::io::Error::other("tutup lalu buka lagi secara manual"))?;
    Command::new("open").arg("-n").arg(app).spawn()?;
    std::process::exit(0);
}
