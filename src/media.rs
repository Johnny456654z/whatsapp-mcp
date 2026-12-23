//! Media upload (for send_file) and download (for download_media).

use std::path::Path;

use whatsapp_rust::download::DownloadLimits;
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message,
    image_message, video_message,
};
use whatsapp_rust::prelude::*;
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::download::MediaType;

/// 200 MB: the largest media WhatsApp itself allows for documents is about 2 GB,
/// but anything this big is better saved from the phone.
const MAX_BYTES: u64 = 200 * 1024 * 1024;

pub async fn build(
    client: &Client,
    data: Vec<u8>,
    kind: &str,
    mime: &str,
    path: &Path,
    caption: Option<String>,
) -> Result<wa::Message, String> {
    let media_type = match kind {
        "image" => MediaType::Image,
        "video" => MediaType::Video,
        "audio" | "voice" => MediaType::Audio,
        "document" => MediaType::Document,
        other => return Err(format!("Unknown send_as '{other}'. Use image, video, audio, voice or document.")),
    };
    let upload = client
        .upload(data, media_type, UploadOptions::new())
        .await
        .map_err(|e| format!("Upload failed: {e}"))?;
    let msg = match kind {
        "image" => {
            let mut o = ImageOptions::default().with_mimetype(mime);
            if let Some(c) = caption {
                o = o.with_caption(c);
            }
            image_message(upload, o)
        }
        "video" => {
            let mut o = VideoOptions::default().with_mimetype(mime);
            if let Some(c) = caption {
                o = o.with_caption(c);
            }
            video_message(upload, o)
        }
        "audio" => audio_message(upload, AudioOptions::default().with_mimetype(mime)),
        "voice" => audio_message(
            upload,
            AudioOptions::default()
                .with_mimetype("audio/ogg; codecs=opus")
                .with_ptt(true),
        ),
        _ => {
            let name = crate::mcp::file_name(path);
            let mut o = DocumentOptions::default()
                .with_mimetype(mime)
                .with_file_name(name.clone())
                .with_title(name);
            if let Some(c) = caption {
                o = o.with_caption(c);
            }
            document_message(upload, o)
        }
    };
    Ok(msg)
}

fn ext_from_mime(mime: Option<&str>, fallback: &str) -> String {
    let m = mime.unwrap_or("");
    let ext = match m.split(';').next().unwrap_or("").trim() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/3gpp" => "3gp",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "application/pdf" => "pdf",
        _ => fallback,
    };
    ext.to_string()
}

/// Bytes and a file extension for the media in a stored message.
pub async fn download(client: &Client, msg: &wa::Message) -> Result<(Vec<u8>, String), String> {
    let m = msg.get_base_message();
    let limits = DownloadLimits::new(MAX_BYTES, MAX_BYTES);
    let fail = |e: whatsapp_rust::download::ClientDownloadError| format!("Download failed: {e}");
    if let Some(x) = m.image_message.as_option() {
        let b = client.download(x, limits).await.map_err(fail)?;
        return Ok((b, ext_from_mime(x.mimetype.as_deref(), "jpg")));
    }
    if let Some(x) = m.video_message.as_option() {
        let b = client.download(x, limits).await.map_err(fail)?;
        return Ok((b, ext_from_mime(x.mimetype.as_deref(), "mp4")));
    }
    if let Some(x) = m.audio_message.as_option() {
        let b = client.download(x, limits).await.map_err(fail)?;
        return Ok((b, ext_from_mime(x.mimetype.as_deref(), "ogg")));
    }
    if let Some(x) = m.document_message.as_option() {
        let b = client.download(x, limits).await.map_err(fail)?;
        let ext = x
            .file_name
            .as_deref()
            .and_then(|n| Path::new(n).extension())
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| ext_from_mime(x.mimetype.as_deref(), "bin"));
        return Ok((b, ext));
    }
    if let Some(x) = m.sticker_message.as_option() {
        let b = client.download(x, limits).await.map_err(fail)?;
        return Ok((b, "webp".into()));
    }
    Err("That message has no downloadable media.".into())
}
