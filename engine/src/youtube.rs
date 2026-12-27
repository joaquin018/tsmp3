//! Búsquedas y audio para los clientes nativos.
use crate::CoreError;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

pub const MUSIC: &str = "https://music.youtube.com";
pub const WEB: &str = "https://www.youtube.com";
static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent()
});

pub fn post(host: &str, method: &str, body: Value) -> Result<Value, CoreError> {
    let payload = body.to_string();
    for attempt in 0..=1 {
        let result = HTTP
            .post(format!("{host}/youtubei/v1/{method}"))
            .header("Content-Type", "application/json")
            .header("Origin", host)
            .send(&payload[..])
            .and_then(|mut res| res.body_mut().read_to_vec());
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                let transient = matches!(
                    e,
                    ureq::Error::StatusCode(500..=599)
                        | ureq::Error::Io(_)
                        | ureq::Error::Timeout(_)
                );
                if transient && attempt == 0 {
                    diagnostic(format_args!("{method}: reintento de red"));
                    std::thread::sleep(Duration::from_millis(300));
                    continue;
                }
                return Err(CoreError::Http(match e {
                    ureq::Error::StatusCode(429) => {
                        "YouTube limitó las solicitudes. Inténtalo más tarde".into()
                    }
                    ureq::Error::StatusCode(500..=599) => {
                        "YouTube temporalmente fuera de servicio".into()
                    }
                    ureq::Error::Timeout(_) => "Tiempo de espera agotado".into(),
                    _ => e.to_string(),
                }));
            }
        };
        return serde_json::from_slice(&bytes)
            .map_err(|_| CoreError::Http(format!("Respuesta de YouTube inválida ({method})")));
    }
    unreachable!()
}

#[derive(Clone)]
pub struct AudioStream {
    pub url: String,
    pub ext: String,
    pub title: String,
    pub artist: String,
}

// Nunca registrar URLs de reproducción, datos de sesión ni términos de búsqueda.
fn diagnostic(message: std::fmt::Arguments<'_>) {
    #[cfg(target_os = "android")]
    log::info!("YouTube: {message}");
    #[cfg(not(target_os = "android"))]
    {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "YouTube: {message}");
    }
}

#[derive(Debug, PartialEq)]
enum Failure {
    Private,
    Removed,
    Region,
    Premium,
    Age,
    Login,
    Expired,
    Temporary,
    Unavailable,
    Format,
    Invalid,
}

impl Failure {
    fn message(&self) -> &'static str {
        match self {
            Self::Private => "Vídeo privado",
            Self::Removed => "Vídeo retirado",
            Self::Region => "Contenido no disponible en tu región",
            Self::Premium => "Contenido exclusivo para suscriptores",
            Self::Age => "YouTube requiere verificar la edad",
            Self::Login => "YouTube requiere iniciar sesión",
            Self::Expired => "Sesión de YouTube caducada",
            Self::Temporary => "Fallo temporal de YouTube",
            Self::Unavailable => "Contenido no disponible",
            Self::Format => "Sin formato de audio compatible con enlace directo",
            Self::Invalid => "Respuesta de reproducción incompleta",
        }
    }
}

fn check_status(status: &Value) -> Result<(), Failure> {
    let code = status["status"].as_str().ok_or(Failure::Invalid)?;
    if code == "OK" {
        return Ok(());
    }
    let detail = &status["errorScreen"]["playerErrorMessageRenderer"];
    let reason = format!(
        "{} {} {} {}",
        status["reason"], status["messages"], detail["reason"], detail["subreason"]
    )
    .to_lowercase();
    let has = |terms: &[&str]| terms.iter().any(|term| reason.contains(term));
    Err(if has(&["privado", "private video", "video is private"]) {
        Failure::Private
    } else if has(&["retirado", "eliminado", "suprimido", "removed", "deleted"]) {
        Failure::Removed
    } else if has(&["tu país", "tu región", "your country", "your region"]) {
        Failure::Region
    } else if has(&[
        "premium",
        "solo para miembros",
        "members-only",
        "join this channel",
    ]) {
        Failure::Premium
    } else if code == "AGE_CHECK_REQUIRED" || has(&["tu edad", "your age", "restricción de edad"])
    {
        Failure::Age
    } else if has(&[
        "sesión ha caducado",
        "sesión caducada",
        "session expired",
        "session has expired",
        "visitor_data_invalid",
    ]) {
        Failure::Expired
    } else if code == "LOGIN_REQUIRED" {
        Failure::Login
    } else if has(&[
        "try again later",
        "inténtalo más tarde",
        "temporarily unavailable",
        "temporalmente",
    ]) {
        Failure::Temporary
    } else {
        Failure::Unavailable
    })
}

// Los nombres de pista dependen del idioma; los indicadores explícitos tienen prioridad.
fn preference(f: &Value) -> u8 {
    let track = &f["audioTrack"];
    let label = track["displayName"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    if label.contains("descrip") || label.contains("dubbed") || label.contains("doblad") {
        0
    } else if track["audioIsOriginal"] == true || label.contains("original") {
        3
    } else if track["audioIsDefault"] == true {
        2
    } else {
        1
    }
}

fn select(data: &Value) -> Result<AudioStream, Failure> {
    check_status(&data["playabilityStatus"])?;
    let streams = &data["streamingData"];
    if !streams.is_object() {
        return Err(Failure::Invalid);
    }
    let (rank, stream) = ["adaptiveFormats", "formats"]
        .into_iter()
        .flat_map(|key| streams[key].as_array().into_iter().flatten())
        .filter_map(|f| {
            if f.get("drmFamilies").is_some() || f.get("licenseInfos").is_some() {
                return None;
            }
            let mime = f["mimeType"].as_str()?.to_ascii_lowercase();
            let ext = match mime.split(';').next()?.trim() {
                "audio/webm" if mime.contains("opus") => "webm",
                "audio/mp4" | "audio/x-m4a"
                    if mime.contains("mp4a") || !mime.contains("codecs") =>
                {
                    "m4a"
                }
                "video/mp4" if mime.contains("mp4a") => "mp4",
                #[cfg(feature = "local-audio")]
                "audio/mpeg" | "audio/mp3" => "mp3",
                #[cfg(feature = "local-audio")]
                "audio/flac" | "audio/x-flac" => "flac",
                #[cfg(feature = "local-audio")]
                "audio/ogg" if mime.contains("vorbis") => "ogg",
                _ => return None,
            };
            let url = f["url"]
                .as_str()?
                .strip_prefix("https://")
                .filter(|s| !s.is_empty())?;
            let bitrate = f["averageBitrate"]
                .as_u64()
                .or_else(|| f["bitrate"].as_u64())
                .unwrap_or(0);
            // Si solo hay MP4 combinado, minimizar los bytes dedicados al vídeo.
            let rank = (
                ext != "mp4",
                preference(f),
                f["isDrc"] != true,
                ext == "webm",
                if ext == "mp4" {
                    u64::MAX - bitrate
                } else {
                    bitrate
                },
            );
            Some((
                rank,
                AudioStream {
                    url: format!("https://{url}"),
                    ext: ext.into(),
                    title: data["videoDetails"]["title"]
                        .as_str()
                        .unwrap_or_default()
                        .into(),
                    artist: data["videoDetails"]["author"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_end_matches(" - Topic")
                        .into(),
                },
            ))
        })
        .max_by_key(|(rank, _)| *rank)
        .ok_or(Failure::Format)?;
    diagnostic(format_args!(
        "formato={}, prioridad de pista={}",
        stream.ext, rank.1
    ));
    Ok(stream)
}

// Una sola sesión compartida. Si dos consultas detectan la misma sesión caducada,
// la segunda reutiliza la renovación de la primera.
static VISITOR: Mutex<Option<(Instant, String)>> = Mutex::new(None);

fn visitor(context: &Value, expired: Option<&str>) -> Result<String, CoreError> {
    let mut session = VISITOR.lock().unwrap();
    if let Some((at, id)) = session.as_ref() {
        if at.elapsed() < Duration::from_secs(3600) && expired != Some(id.as_str()) {
            return Ok(id.clone());
        }
    }
    let init = post(WEB, "visitor_id", json!({"context":context}))?;
    let id = init["responseContext"]["visitorData"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| CoreError::Http("YouTube no inició la sesión anónima".into()))?;
    *session = Some((Instant::now(), id.into()));
    Ok(id.into())
}

fn resolve(id: &str) -> Result<(AudioStream, Instant), CoreError> {
    let base = json!({"client":{
        "clientName":"VISIONOS","clientVersion":"1.02","deviceMake":"Apple",
        "deviceModel":"RealityDevice17,1","osName":"visionOS","osVersion":"26.5.23O471","hl":"es"
    }});
    let mut context = base.clone();
    let mut host = WEB;
    let mut session = visitor(&base, None)?;
    let mut retried = false;
    loop {
        context["client"]["visitorData"] = json!(session);
        let data = post(host, "player", json!({"videoId":id,"context":context}))?;
        match select(&data) {
            Ok(stream) => {
                let ttl = &data["streamingData"]["expiresInSeconds"];
                let secs = ttl
                    .as_u64()
                    .or_else(|| ttl.as_str()?.parse().ok())
                    .unwrap_or(14400);
                return Ok((
                    stream,
                    Instant::now() + Duration::from_secs(secs.saturating_sub(60).min(14400)),
                ));
            }
            Err(e) => {
                diagnostic(format_args!("{}: {e:?}", context["client"]["clientName"]));
                match e {
                    Failure::Expired if !retried => {
                        retried = true;
                        session = visitor(&base, Some(&session))?;
                    }
                    Failure::Temporary if !retried => {
                        retried = true;
                        std::thread::sleep(Duration::from_millis(400));
                    }
                    Failure::Format | Failure::Invalid if host == WEB => {
                        host = MUSIC;
                        context = json!({"client":{"clientName":"WEB_REMIX","clientVersion":"1.20250101.01.00","hl":"es"}});
                    }
                    _ => return Err(CoreError::Http(e.message().into())),
                }
            }
        }
    }
}

// Las precargas y las descargas del mismo vídeo comparten la petición.
type Slot = Arc<Mutex<Option<(AudioStream, Instant)>>>;
static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Slot)>>> = LazyLock::new(Default::default);

pub fn video_id(input: &str) -> Option<&str> {
    let raw = input.trim().split('#').next()?;
    let id = if raw.contains('/') {
        let raw = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or(raw);
        let (host, path) = raw.split_once('/')?;
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        match host.trim_start_matches("www.") {
            "youtu.be" => path.trim_end_matches('/'),
            "youtube.com" | "music.youtube.com" | "m.youtube.com" => match path {
                "watch" => query.split('&').find_map(|p| p.strip_prefix("v="))?,
                _ => path
                    .strip_prefix("shorts/")
                    .or_else(|| path.strip_prefix("embed/"))
                    .or_else(|| path.strip_prefix("live/"))?
                    .trim_end_matches('/'),
            },
            _ => return None,
        }
    } else {
        raw
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

pub fn youtube_audio(url: String) -> Result<AudioStream, CoreError> {
    let id = video_id(&url).ok_or_else(|| CoreError::Http("Enlace de YouTube inválido".into()))?;
    let slot = {
        let mut cache = CACHE.lock().unwrap();
        cache.retain(|_, (start, _)| start.elapsed() < Duration::from_secs(4 * 3600));
        cache
            .entry(id.into())
            .or_insert_with(|| (Instant::now(), Slot::default()))
            .1
            .clone()
    };
    let mut hit = slot.lock().unwrap();
    if let Some((stream, expires)) = hit.as_ref()
        && Instant::now() < *expires
    {
        return Ok(stream.clone());
    }
    let start = Instant::now();
    let (stream, expires) = resolve(id).inspect_err(|_| {
        diagnostic(format_args!(
            "extracción fallida en {} ms",
            start.elapsed().as_millis()
        ))
    })?;
    diagnostic(format_args!(
        "extracción en {} ms",
        start.elapsed().as_millis()
    ));
    *hit = Some((stream.clone(), expires));
    Ok(stream)
}

pub fn youtube_forget(url: String) {
    if let Some(id) = video_id(&url) {
        CACHE.lock().unwrap().remove(id);
        // Un enlace nuevo con la misma sesión puede volver a fallar tras el primer bloque.
        VISITOR.lock().unwrap().take();
    }
}
