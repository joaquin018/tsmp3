//! Codificación por bloques. El destino permite volver a escribir la cabecera LAME.
use crate::{CoreError, SongDecoder, download::remote::Remote, youtube::AudioStream};
use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, MonoPcm, Quality};
use std::io::{self, Seek, SeekFrom, Write};
use symphonia::core::io::MediaSource;

pub fn from_youtube(stream: &AudioStream, output: impl Write + Seek) -> Result<(), CoreError> {
    let source = Remote::open(stream.url.clone())?;
    // El demultiplexor puede ocultar el error de red o interpretarlo como fin de archivo.
    let rejected = source.rejected.clone();
    let result = encode(
        Box::new(source),
        &stream.ext,
        output,
        &stream.title,
        &stream.artist,
    );
    if rejected.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(CoreError::Rejected);
    }
    result
}

fn syncsafe(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| ((n >> shift) & 127) as u8)
}

fn id3(out: &mut impl Write, title: &str, artist: &str) -> io::Result<()> {
    let mut tag = Vec::new();
    for (key, value) in [(b"TIT2", title), (b"TPE1", artist)] {
        if value.is_empty() {
            continue;
        }
        if value.len() > 1 << 20 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        tag.extend(key);
        tag.extend(syncsafe(value.len() + 1));
        tag.extend([0, 0, 3]); // Sin flags, texto UTF-8.
        tag.extend(value.as_bytes());
    }
    out.write_all(b"ID3\x04\0\0")?;
    out.write_all(&syncsafe(tag.len()))?;
    out.write_all(&tag)
}

/// Usar un destino vacío y descartarlo en caso de error.
pub fn encode(
    source: Box<dyn MediaSource>,
    ext: &str,
    mut out: impl Write + Seek,
    title: &str,
    artist: &str,
) -> Result<(), CoreError> {
    let mut decoder = SongDecoder::open(source, ext)?;
    let mut pcm = Vec::new();
    if decoder.next(&mut pcm)?.is_none() {
        return Err(CoreError::Decode("Audio vacío".into()));
    }
    let (rate, channels) = (decoder.rate, decoder.channels);
    if !(1..=2).contains(&channels) {
        return Err(CoreError::Decode("Se requiere audio mono o estéreo".into()));
    }
    let error = |e| CoreError::Decode(format!("MP3: {e}"));
    let mut encoder = Builder::new()
        .ok_or_else(|| CoreError::Decode("Error iniciando LAME".into()))?
        .with_num_channels(channels as u8)
        .and_then(|b| b.with_sample_rate(rate))
        .and_then(|b| b.with_brate(Bitrate::Kbps320))
        .and_then(|b| b.with_quality(Quality::NearBest))
        .and_then(|b| b.with_to_write_vbr_tag(true))
        .and_then(|b| b.build())
        .map_err(error)?;
    id3(&mut out, title, artist)?;
    let start = out.stream_position()?;
    let mut buf = Vec::with_capacity(16384);
    loop {
        if (rate, channels) != (decoder.rate, decoder.channels) {
            return Err(CoreError::Decode("El formato de audio cambió".into()));
        }
        buf.clear();
        buf.reserve(mp3lame_encoder::max_required_buffer_size(
            pcm.len() / channels,
        ));
        if channels == 1 {
            encoder.encode_to_vec(MonoPcm(&pcm), &mut buf)
        } else {
            encoder.encode_to_vec(InterleavedPcm(&pcm), &mut buf)
        }
        .map_err(|e| CoreError::Decode(e.to_string()))?;
        out.write_all(&buf)?;
        if decoder.next(&mut pcm)?.is_none() {
            break;
        }
    }
    buf.clear();
    encoder
        .flush_to_vec::<FlushGap>(&mut buf)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    out.write_all(&buf)?;
    buf.clear();
    if encoder.lame_tag_encode_to_vec(&mut buf).is_some() {
        out.seek(SeekFrom::Start(start))?;
        out.write_all(&buf)?;
        out.seek(SeekFrom::End(0))?;
    }
    out.flush()?;
    Ok(())
}
