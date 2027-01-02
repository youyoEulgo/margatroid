//! Shared admission checks for inline message data. Check the encoded size before allocating.
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;

pub const MAX_MEDIA_BASE64_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_MEDIA_PER_MESSAGE: usize = 8;
pub const MAX_MESSAGE_MEDIA_BYTES: usize = 20 * 1024 * 1024;

/// This is a signature check, not a decoder. Container formats can carry multiple codecs.
pub fn validate_item(mime: &str, data: &str) -> Result<usize, &'static str> {
    if data.is_empty() || data.len() > MAX_MEDIA_BASE64_BYTES {
        return Err("empty media or media exceeds 10 MiB Base64 limit");
    }
    let bytes = STANDARD.decode(data).map_err(|_| "invalid media Base64")?;
    let valid = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "audio/wav" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        "audio/mpeg" => {
            bytes.starts_with(b"ID3") || matches!(bytes.as_slice(), [0xff, 0xe0..=0xff, ..])
        }
        "audio/ogg" => bytes.starts_with(b"OggS"),
        "audio/flac" => bytes.starts_with(b"fLaC"),
        "audio/mp4" | "video/mp4" => bytes.get(4..8) == Some(b"ftyp"),
        "video/quicktime" => matches!(
            bytes.get(4..8),
            Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free")
        ),
        "video/webm" => bytes.starts_with(b"\x1a\x45\xdf\xa3"),
        "application/pdf" => bytes.starts_with(b"%PDF-"),
        _ => return Err("unsupported media type"),
    };
    valid
        .then_some(bytes.len())
        .ok_or("media signature does not match MIME type")
}
