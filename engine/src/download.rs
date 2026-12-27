//! Descarga completa de un archivo, pensada para conexiones inestables:
//! pide trozos pequeños con timeout, reintenta y retoma donde quedó (.part).

use crate::CoreError;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

/// Primer trozo pequeño: llega rápido y basta para empezar a sonar (~10 s de audio).
const FIRST_CHUNK: u64 = 256 * 1024;
const CHUNK: u64 = 8 * 1024 * 1024;
const MAX_FAILS_IN_A_ROW: u32 = 10;
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0";

/// Descarga `url` en `dest`. Devuelve el tamaño final.
pub fn download(
    url: &str,
    dest: &Path,
    progress: Option<&dyn Fn(u64, u64)>,
) -> Result<u64, CoreError> {
    let part = dest.with_added_extension("part");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .into();

    let mut done = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let mut total: Option<u64> = None;
    let mut fails = 0;

    while total.is_none_or(|t| done < t) {
        let size = if done < FIRST_CHUNK {
            FIRST_CHUNK - done
        } else {
            CHUNK
        };
        let mut file = OpenOptions::new().create(true).append(true).open(&part)?;
        match fetch_chunk(&agent, url, &mut file, done, size) {
            Ok((written, t)) => {
                fails = 0;
                done += written;
                total = Some(t);
                if let Some(p) = progress {
                    p(done, t);
                }
            }
            Err(CoreError::Rejected) => return Err(CoreError::Rejected),
            Err(e) => {
                fails += 1;
                if fails >= MAX_FAILS_IN_A_ROW {
                    return Err(e);
                }
                // 0.5s, 1s, 2s, 4s, 8s, 8s...
                sleep(Duration::from_millis(500 << (fails - 1).min(4)));
            }
        }
    }
    fs::rename(&part, dest)?;
    Ok(done)
}

/// Pide un trozo desde `start` y lo añade al .part. Devuelve (bytes escritos, tamaño total).
fn fetch_chunk(
    agent: &ureq::Agent,
    url: &str,
    file: &mut dyn Write,
    start: u64,
    size: u64,
) -> Result<(u64, u64), CoreError> {
    let end = start + size - 1;
    let mut resp = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Range", format!("bytes={start}-{end}"))
        .call()
        .map_err(|e| CoreError::Http(e.to_string()))?;

    let status = resp.status().as_u16();
    if status == 416 {
        let size = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_total);
        return if start > 0 && size == Some(start) {
            Ok((0, start))
        } else {
            Err(CoreError::Rejected)
        };
    }
    if matches!(status, 401 | 403 | 410) {
        return Err(CoreError::Rejected);
    }
    if status != 206 {
        return Err(CoreError::Http(format!("HTTP {status}")));
    }
    let total = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_total)
        .ok_or_else(|| CoreError::Http("sin Content-Range".into()))?;

    let range = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !range.starts_with(&format!("bytes {start}-")) || total <= start {
        return Err(CoreError::Http("Rango de audio inválido".into()));
    }
    let mut reader = resp.body_mut().as_reader().take(size.min(total - start));
    let mut buf = [0u8; 64 * 1024];
    let mut written = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                // Guardamos lo recibido; el siguiente intento sigue desde aquí.
                file.flush()?;
                if written > 0 {
                    return Ok((written, total));
                }
                return Err(e.into());
            }
        };
        file.write_all(&buf[..n])?;
        written += n as u64;
    }
    file.flush()?;
    if written == 0 {
        return Err(CoreError::Http("Fragmento de audio vacío".into()));
    }
    Ok((written, total))
}

/// "bytes 0-1023/4567" -> 4567
fn parse_total(content_range: &str) -> Option<u64> {
    content_range.rsplit('/').next()?.trim().parse().ok()
}

pub mod mp4edit {
    //! Lee la lista de edición de un MP4 (cajas `mvhd`, `mdhd`, `elst`): cuántos frames del principio
    //! son retardo del codificador AAC y cuántos son reproducibles. Symphonia 0.6 aún no la aplica.

    /// Frames a saltar al principio y, si el archivo lo indica, frames reproducibles en total.
    #[derive(Debug, PartialEq)]
    pub struct Edit {
        pub delay_frames: u64,
        pub playable_frames: Option<u64>,
    }

    fn u32_at(b: &[u8], i: usize) -> Option<u64> {
        Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as u64)
    }
    fn u64_at(b: &[u8], i: usize) -> Option<u64> {
        Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
    }

    /// Posición justo después del nombre de la primera caja `name`.
    fn find(b: &[u8], name: &[u8; 4]) -> Option<usize> {
        b.windows(4).position(|w| w == name).map(|p| p + 4)
    }

    /// Timescale de una caja `mvhd`/`mdhd` (misma estructura al principio).
    fn timescale(b: &[u8], name: &[u8; 4]) -> Option<u64> {
        let p = find(b, name)?;
        if b[p] == 1 {
            u32_at(b, p + 4 + 16)
        } else {
            u32_at(b, p + 4 + 8)
        }
    }

    /// `head` son los primeros bytes del archivo (la caja `moov` va al principio en los M4A de YouTube).
    pub fn parse(head: &[u8], sample_rate: u64) -> Option<Edit> {
        let movie_ts = timescale(head, b"mvhd")?;
        let media_ts = timescale(head, b"mdhd")?;
        let p = find(head, b"elst")?;
        let version = head[p];
        let entries = u32_at(head, p + 4)?;
        if entries == 0 {
            return None;
        }
        let e = p + 8;
        let (segment, media_time) = if version == 1 {
            (u64_at(head, e)?, u64_at(head, e + 8)? as i64)
        } else {
            (u32_at(head, e)?, u32_at(head, e + 4)? as u32 as i32 as i64)
        };
        if media_time < 0 {
            return None; // edición vacía: no la usan los M4A de música
        }
        Some(Edit {
            delay_frames: media_time as u64 * sample_rate / media_ts,
            playable_frames: (segment > 0).then(|| segment * sample_rate / movie_ts),
        })
    }
}

#[cfg(feature = "mp3")]
pub(crate) mod remote {
    use super::*;
    use std::io::{self, Seek, SeekFrom};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use symphonia::core::io::MediaSource;

    // El demuxer puede consultar índices al final del archivo y regresar al inicio.
    pub struct Remote {
        pub(crate) rejected: Arc<AtomicBool>,
        agent: ureq::Agent,
        url: String,
        data: Vec<u8>,
        start: u64,
        pos: u64,
        total: u64,
    }

    impl Remote {
        pub fn open(url: String) -> Result<Self, CoreError> {
            let mut source = Self {
                rejected: Arc::default(),
                agent: ureq::Agent::config_builder()
                    .timeout_global(Some(Duration::from_secs(20)))
                    .http_status_as_error(false)
                    .build()
                    .new_agent(),
                url,
                data: Vec::new(),
                start: 0,
                pos: 0,
                total: 0,
            };
            source.fill()?;
            Ok(source)
        }

        fn fill(&mut self) -> Result<(), CoreError> {
            self.start = self.pos;
            for attempt in 0..3 {
                self.data.clear();
                let size = if self.pos == 0 {
                    FIRST_CHUNK
                } else {
                    1024 * 1024
                };
                match fetch_chunk(&self.agent, &self.url, &mut self.data, self.pos, size) {
                    Ok((n, total)) if n > 0 && (self.total == 0 || self.total == total) => {
                        self.total = total;
                        return Ok(());
                    }
                    Ok(_) | Err(CoreError::Rejected) => return Err(CoreError::Rejected),
                    Err(e) if attempt == 2 => return Err(e),
                    Err(_) => sleep(Duration::from_millis(400 << attempt)),
                }
            }
            unreachable!()
        }
    }
    impl Read for Remote {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.total || buf.is_empty() {
                return Ok(0);
            }
            if self.pos < self.start || self.pos - self.start >= self.data.len() as u64 {
                self.fill().map_err(|e| {
                    if matches!(e, CoreError::Rejected) {
                        self.rejected.store(true, Ordering::Relaxed);
                    }
                    io::Error::other(e)
                })?;
            }
            let n = (&self.data[(self.pos - self.start) as usize..]).read(buf)?;
            self.pos += n as u64;
            Ok(n)
        }
    }
    impl Seek for Remote {
        fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
            self.pos = match from {
                SeekFrom::Start(p) => Some(p),
                SeekFrom::End(d) => self.total.checked_add_signed(d),
                SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            }
            .ok_or(io::ErrorKind::InvalidInput)?;
            Ok(self.pos)
        }
    }
    impl MediaSource for Remote {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.total)
        }
    }
}
