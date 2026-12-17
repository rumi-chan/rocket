//! Shared MP4 validation and downloads. Only Windows has inline playback.
mod mp4;
pub(crate) use mp4::is_mp4_video;
use std::time::Duration;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Control, Stream};

fn valid_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.has_host())
}

pub(crate) async fn download_original(url: &str) -> std::result::Result<Vec<u8>, &'static str> {
    const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;
    download(url, MAX_EXPORT_BYTES, Duration::from_secs(60)).await
}

async fn download(
    url: &str,
    limit: usize,
    timeout: Duration,
) -> std::result::Result<Vec<u8>, &'static str> {
    let failed = tr!("Could not download video");
    let too_large = tr!("Video exceeds the download limit");
    if !valid_url(url) {
        return Err(failed);
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(timeout)
        .build()
        .map_err(|_| failed)?;
    let mut response = client.get(url).send().await.map_err(|_| failed)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(failed);
    }
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(too_large);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failed)? {
        if chunk.len() > limit - data.len() {
            return Err(too_large);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
