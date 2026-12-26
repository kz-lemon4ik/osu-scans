use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, ensure};

pub fn choose() -> Result<Option<PathBuf>> {
    let picker = rfd::FileDialog::new().set_title("Choose the osu!lazer application");
    #[cfg(windows)]
    let picker = picker.add_filter("osu!lazer", &["exe"]);
    let Some(exe) = picker.pick_file() else {
        return Ok(None);
    };
    let name = exe
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        exe.is_absolute()
            && (matches!(
                name.as_str(),
                "osu!" | "osu" | "osu!.exe" | "osu!.app" | "osu!lazer" | "osu!lazer.exe"
            ) || (name.starts_with("osu") && name.ends_with(".appimage")))
            && !exe
                .parent()
                .is_some_and(|p| p.join("osu!.db").exists() || p.join("Songs").is_dir()),
        "Choose osu!lazer, not osu!stable"
    );
    Ok(Some(exe))
}

pub fn send(exe: &Path, files: &[PathBuf]) -> Result<String> {
    ensure!(!files.is_empty(), "No files to import");
    let limit = if cfg!(windows) { 27000 } else { 450000 };
    let size = files.iter().map(|p| p.as_os_str().len() + 3).sum::<usize>();
    if size > limit {
        open::that(files[0].parent().unwrap())?;
        return Ok(format!(
            "Drag all {} files from the opened folder into lazer",
            files.len()
        ));
    }
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(exe);
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = Command::new("open");
        cmd.arg("-a").arg(exe);
        cmd
    };
    let mut process = command.args(files).spawn()?;
    std::thread::spawn(move || {
        let _ = process.wait();
    });
    Ok(format!(
        "Sent {} to lazer · Recheck folder after import",
        files.len()
    ))
}
