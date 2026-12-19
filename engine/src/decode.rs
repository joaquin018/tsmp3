use crate::CoreError;
use matroska_demuxer::{TrackEntry, TrackType};
pub const OPUS_RATE: u32 = 48_000;
/// Máximo de un paquete Opus: 120 ms a 48 kHz.
pub const MAX_FRAME: usize = 5760;

pub fn err(msg: impl ToString) -> CoreError {
    CoreError::Decode(msg.to_string())
}

/// La pista Opus de un WebM y lo que dice su cabecera.
pub struct OpusTrack {
    pub number: u64,
    pub channels: u32,
    pub pre_skip: usize,
    pub gain: f32,
}

pub fn opus_track(tracks: &[TrackEntry]) -> Result<OpusTrack, CoreError> {
    let track = tracks
        .iter()
        .find(|t| t.track_type() == TrackType::Audio && t.codec_id().starts_with("A_OPUS")) // incluye "A_OPUS/EXPERIMENTAL" de muxers antiguos
        .ok_or_else(|| err("sin pista Opus"))?;
    let head = track.codec_private().ok_or_else(|| err("sin OpusHead"))?;
    if head.len() < 19 || &head[..8] != b"OpusHead" {
        return Err(err("OpusHead inválido"));
    }
    let channels = head[9] as u32;
    if !(1..=2).contains(&channels) {
        return Err(err(format!("{channels} canales no soportados")));
    }
    let output_gain_db = i16::from_le_bytes([head[16], head[17]]) as f32 / 256.0;
    Ok(OpusTrack {
        number: track.track_number().get(),
        channels,
        pre_skip: u16::from_le_bytes([head[10], head[11]]) as usize,
        gain: 10f32.powf(output_gain_db / 20.0),
    })
}

pub mod stream {
    //! Decodificador para reproducir en PC (en Android lo hace Media3): a trozos, con salto exacto
    //! y pudiendo leer una canción que aún se está descargando.

    use std::io::BufReader;

    use matroska_demuxer::{Frame, MatroskaFile};
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
    use symphonia::core::io::{MediaSource, MediaSourceStream};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::units::Timestamp;

    use crate::CoreError;
    use crate::decode::{MAX_FRAME, OPUS_RATE, err, opus_track};

    /// Lo que hay que decodificar antes del punto de salto para que el códec llegue estable.
    const OPUS_PREROLL: u64 = 80 * OPUS_RATE as u64 / 1000;
    const AAC_PREROLL: u64 = 2048;

    pub struct SongDecoder {
        pub duration_ms: Option<u64>,
        pub rate: u32,
        pub channels: usize,
        codec: Codec,
        /// Fotograma de la canción que viene a continuación; negativo en el retardo inicial del códec.
        pos: i64,
        /// Lo anterior a este fotograma se descarta.
        from: i64,
    }

    enum Codec {
        Opus {
            mkv: MatroskaFile<BufReader<Box<dyn MediaSource>>>,
            decoder: opus::Decoder,
            track: u64,
            pre_skip: i64,
            gain: f32,
            ns_per_tick: u64,
            resync: bool,
        },
        Symphonia {
            format: Box<dyn FormatReader>,
            decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
            track: u32,
            delay: i64,
            end: i64,
            resync: bool,
        },
    }

    impl SongDecoder {
        pub fn open(source: Box<dyn MediaSource>, extension: &str) -> Result<Self, CoreError> {
            if extension == "webm" {
                Self::open_webm(source)
            } else {
                Self::open_audio(source, extension)
            }
        }

        fn open_webm(source: Box<dyn MediaSource>) -> Result<Self, CoreError> {
            let mkv = MatroskaFile::open(BufReader::with_capacity(1 << 16, source)).map_err(err)?;
            let t = opus_track(mkv.tracks())?;
            let layout = if t.channels == 1 {
                opus::Channels::Mono
            } else {
                opus::Channels::Stereo
            };
            Ok(Self {
                duration_ms: None,
                rate: OPUS_RATE,
                channels: t.channels as usize,
                pos: -(t.pre_skip as i64),
                from: 0,
                codec: Codec::Opus {
                    decoder: opus::Decoder::new(OPUS_RATE, layout).map_err(err)?,
                    track: t.number,
                    pre_skip: t.pre_skip as i64,
                    gain: t.gain,
                    ns_per_tick: mkv.info().timestamp_scale().get(),
                    resync: false,
                    mkv,
                },
            })
        }

        pub fn open_file(path: &std::path::Path) -> Result<Self, CoreError> {
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default();
            Self::open(
                Box::new(std::fs::File::open(path)?),
                &extension.to_ascii_lowercase(),
            )
        }

        fn open_audio(
            mut source: Box<dyn MediaSource>,
            extension: &str,
        ) -> Result<Self, CoreError> {
            let mut head = Vec::new();
            if matches!(extension, "m4a" | "mp4") {
                std::io::Read::read_to_end(
                    &mut std::io::Read::take(&mut source, 256 * 1024),
                    &mut head,
                )?;
                std::io::Seek::rewind(&mut source)?;
            }
            let mut hint = Hint::new();
            hint.with_extension(extension);
            let format = symphonia::default::get_probe()
                .probe(
                    &hint,
                    MediaSourceStream::new(source, Default::default()),
                    FormatOptions::default(),
                    MetadataOptions::default(),
                )
                .map_err(err)?;
            let track = format
                .default_track(TrackType::Audio)
                .ok_or_else(|| err("sin pista de audio"))?;
            let params = track
                .codec_params
                .as_ref()
                .and_then(|p| p.audio())
                .ok_or_else(|| err("sin parámetros de audio"))?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &AudioDecoderOptions::default())
                .map_err(err)?;
            let rate = params.sample_rate.unwrap_or(44_100);
            let edit = (!head.is_empty())
                .then(|| crate::download::mp4edit::parse(&head, rate as u64))
                .flatten();
            let delay = track
                .delay
                .map(u64::from)
                .or(edit.as_ref().map(|e| e.delay_frames))
                .unwrap_or(0) as i64;
            let end = edit
                .as_ref()
                .and_then(|e| e.playable_frames)
                .map_or(i64::MAX, |n| n as i64);
            Ok(Self {
                duration_ms: track
                    .num_frames
                    .or_else(|| track.duration.map(|d| d.get()))
                    .map(|frames| frames.saturating_mul(1000) / u64::from(rate.max(1))),
                rate,
                channels: params.channels.as_ref().map_or(2, |c| c.count()),
                pos: -delay,
                from: 0,
                codec: Codec::Symphonia {
                    track: track.id,
                    decoder,
                    delay,
                    end,
                    resync: false,
                    format,
                },
            })
        }

        /// El siguiente `next` empezará justo en este fotograma. Tras llegar al final hay que abrir la
        /// canción de nuevo: Symphonia ya no sabe volver atrás.
        pub fn seek(&mut self, frame: u64) -> Result<(), CoreError> {
            self.from = frame as i64;
            match &mut self.codec {
                Codec::Opus {
                    mkv,
                    decoder,
                    ns_per_tick,
                    resync,
                    ..
                } => {
                    let start = frame.saturating_sub(OPUS_PREROLL) as u128;
                    mkv.seek(
                        (start * 1_000_000_000 / OPUS_RATE as u128 / *ns_per_tick as u128) as u64,
                    )
                    .map_err(err)?;
                    decoder.reset_state().map_err(err)?;
                    *resync = true;
                }
                Codec::Symphonia {
                    format,
                    decoder,
                    track,
                    delay,
                    resync,
                    ..
                } => {
                    let ts = (frame + *delay as u64).saturating_sub(AAC_PREROLL);
                    let to = SeekTo::Timestamp {
                        ts: Timestamp::new(ts as i64),
                        track_id: *track,
                    };
                    format.seek(SeekMode::Accurate, to).map_err(err)?;
                    decoder.reset();
                    *resync = true;
                }
            }
            Ok(())
        }

        /// Siguiente trozo de audio (intercalado) en `out`. `None` al acabar la canción; si no, el
        /// fotograma de la canción en que empieza.
        pub fn next(&mut self, out: &mut Vec<f32>) -> Result<Option<u64>, CoreError> {
            loop {
                let mut limit = i64::MAX;
                match &mut self.codec {
                    Codec::Opus {
                        mkv,
                        decoder,
                        track,
                        pre_skip,
                        gain,
                        ns_per_tick,
                        resync,
                    } => {
                        let mut frame = Frame::default();
                        if !mkv.next_frame(&mut frame).map_err(err)? {
                            return Ok(None);
                        }
                        if frame.track != *track {
                            continue;
                        }
                        let resynced = std::mem::take(resync);
                        if resynced {
                            let samples =
                                frame.timestamp as u128 * *ns_per_tick as u128 * OPUS_RATE as u128
                                    / 1_000_000_000;
                            self.pos = samples as i64;
                        }
                        out.resize(MAX_FRAME * self.channels, 0.);
                        let n = decoder.decode_float(&frame.data, out, false).map_err(err)?;
                        out.truncate(n * self.channels);
                        if resynced {
                            // La marca viene redondeada a ms: el paquete empieza en un múltiplo de su tamaño.
                            let n = n.max(1) as i64;
                            self.pos = (self.pos + n / 2) / n * n - *pre_skip;
                        }
                        if *gain != 1.0 {
                            out.iter_mut().for_each(|s| *s *= *gain);
                        }
                    }
                    Codec::Symphonia {
                        format,
                        decoder,
                        track,
                        delay,
                        end,
                        resync,
                    } => {
                        let Some(packet) = format.next_packet().map_err(err)? else {
                            return Ok(None);
                        };
                        if packet.track_id != *track {
                            continue;
                        }
                        if std::mem::take(resync) {
                            self.pos = packet.pts.get() - *delay;
                        }
                        let buf = match decoder.decode(&packet) {
                            Ok(b) => b,
                            Err(Error::DecodeError(_)) => continue, // paquete dañado: se salta
                            Err(e) => return Err(err(e)),
                        };
                        self.channels = buf.spec().channels().count();
                        self.rate = buf.spec().rate();
                        out.resize(buf.samples_interleaved(), 0.);
                        buf.copy_to_slice_interleaved(&mut *out);
                        limit = *end;
                    }
                }
                let start = self.pos;
                let frames = (out.len() / self.channels) as i64;
                self.pos += frames;
                if start >= limit {
                    return Ok(None);
                }
                out.truncate((frames.min(limit.saturating_sub(start)) as usize) * self.channels);
                let skip = (self.from - start).clamp(0, frames) as usize * self.channels;
                if skip >= out.len() {
                    continue;
                }
                out.drain(..skip);
                return Ok(Some((start + (skip / self.channels) as i64) as u64));
            }
        }
    }
}
