pub mod decode;
pub mod download;
pub mod youtube;
pub use decode::stream::SongDecoder;
#[cfg(feature = "mp3")]
pub mod mp3;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("red: {0}")]
    Http(String),
    #[error("decodificación: {0}")]
    Decode(String),
    /// Insistir no sirve: hace falta otro enlace.
    #[error("enlace rechazado")]
    Rejected,
}
