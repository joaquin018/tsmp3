#![windows_subsystem = "windows"]

mod gui;

use std::{
    fs::{self, File},
    io::BufWriter,
    path::{Path, PathBuf},
};
use tsmp3_engine::{
    CoreError, mp3,
    youtube::{video_id, youtube_audio, youtube_forget},
};

fn filename(title: &str, id: &str) -> String {
    let name: String = title
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(100)
        .collect();
    let name = name.trim_matches([' ', '.']);
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return id.into();
    }
    name.into()
}

fn download(input: &str, dir: &Path) -> Result<PathBuf, CoreError> {
    let id = video_id(input)
        .ok_or_else(|| CoreError::Http("Pega un enlace válido de YouTube".into()))?;
    fs::create_dir_all(dir)?;
    for attempt in 0..2 {
        let audio = youtube_audio(id.into())?;
        let name = filename(&audio.title, id);
        let part = dir.join(format!(".tsmp3-{id}-{}.part", std::process::id()));
        let file = File::create_new(&part)?;
        let result = mp3::from_youtube(&audio, BufWriter::new(file));
        if let Err(e) = result {
            let _ = fs::remove_file(&part);
            if matches!(e, CoreError::Rejected) && attempt == 0 {
                youtube_forget(id.into());
                continue;
            }
            return Err(e);
        }
        // En Windows, publicar solo cuando el MP3 esté completo y sin reemplazar otro archivo.
        for n in 0..10000 {
            let dest = dir.join(if n == 0 {
                format!("{name}.mp3")
            } else {
                format!("{name} ({n}).mp3")
            });
            if dest.exists() {
                continue;
            }
            let src = gui::wide(part.as_os_str());
            let dst = gui::wide(dest.as_os_str());
            if unsafe {
                windows_sys::Win32::Storage::FileSystem::MoveFileW(src.as_ptr(), dst.as_ptr())
            } != 0
            {
                return Ok(dest);
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = fs::remove_file(&part);
                return Err(err.into());
            }
        }
        let _ = fs::remove_file(&part);
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
    }
    Err(CoreError::Rejected)
}

fn main() {
    gui::run()
}
