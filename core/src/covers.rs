//! Cover art for an album: what the music stores suggest, and turning any picture into the
//! JPEG the server wants. The change itself is a write on the server (`api::Api::set_cover`),
//! so every client sees the new cover.

use crate::models::AlbumItem;
use std::sync::OnceLock;
use std::time::Duration;

/// A cover the user can pick: the full-size image, a small one for the grid, and where it
/// came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverCandidate {
    /// Full-size image, the one that gets uploaded.
    pub url: String,
    /// Small version for the grid.
    pub thumbnail: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// "iTunes", "Deezer", "TheAudioDB"…
    pub source: String,
    /// "Artist — Album" as the store calls it, when known.
    pub title: Option<String>,
}

impl CoverCandidate {
    pub fn size_label(&self) -> Option<String> {
        let (width, height) = (self.width?, self.height?);
        (width > 0).then(|| format!("{width}×{height}"))
    }

    /// "iTunes · 1500×1500": the line under a picture in the grid.
    pub fn line(&self) -> String {
        match self.size_label() {
            Some(size) => format!("{} · {size}", self.source),
            None => self.source.clone(),
        }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Ampfin/0.1")
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

/// "Artist Album" without the "(Deluxe Edition)", "[EP]"… that confuse store searches.
pub fn search_term(album: &AlbumItem) -> String {
    let name = without_brackets(&album.name);
    let name = if name.is_empty() { album.name.clone() } else { name };
    match album.album_artist.as_deref().filter(|a| !a.is_empty()) {
        Some(artist) => format!("{artist} {name}"),
        None => name,
    }
}

fn without_brackets(name: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\s*[\(\[][^\)\]]*[\)\]]").expect("regex"));
    re.replace_all(name, "").trim().to_string()
}

/// Covers from the public stores (no key needed), iTunes first.
pub async fn search(term: &str) -> Vec<CoverCandidate> {
    let term = term.trim();
    if term.is_empty() {
        return Vec::new();
    }
    let (mut itunes, deezer) = tokio::join!(itunes(term), deezer(term));
    itunes.extend(deezer);
    itunes
}

async fn itunes(term: &str) -> Vec<CoverCandidate> {
    let mut url = reqwest::Url::parse("https://itunes.apple.com/search").expect("url");
    url.query_pairs_mut().append_pair("term", term).append_pair("entity", "album").append_pair("limit", "12");
    let response = match client().get(url).send().await {
        Ok(response) if response.status().is_success() => response,
        _ => return Vec::new(),
    };
    let Ok(json) = response.json::<serde_json::Value>().await else { return Vec::new() };
    let Some(results) = json["results"].as_array() else { return Vec::new() };
    results
        .iter()
        .filter_map(|result| {
            // The artwork URL carries its size: swapping it gives up to 1500 px.
            let small = result["artworkUrl100"].as_str()?;
            let big = small.replace("100x100bb", "1500x1500bb");
            let thumb = small.replace("100x100bb", "300x300bb");
            let title = [result["artistName"].as_str(), result["collectionName"].as_str()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" — ");
            Some(CoverCandidate {
                url: big,
                thumbnail: thumb,
                width: Some(1500),
                height: Some(1500),
                source: "iTunes".into(),
                title: (!title.is_empty()).then_some(title),
            })
        })
        .collect()
}

async fn deezer(term: &str) -> Vec<CoverCandidate> {
    let mut url = reqwest::Url::parse("https://api.deezer.com/search/album").expect("url");
    url.query_pairs_mut().append_pair("q", term).append_pair("limit", "12");
    let response = match client().get(url).send().await {
        Ok(response) if response.status().is_success() => response,
        _ => return Vec::new(),
    };
    let Ok(json) = response.json::<serde_json::Value>().await else { return Vec::new() };
    let Some(results) = json["data"].as_array() else { return Vec::new() };
    results
        .iter()
        .filter_map(|result| {
            let big = result["cover_xl"].as_str()?;
            let thumb = result["cover_medium"].as_str().unwrap_or(big);
            let title = [result["artist"]["name"].as_str(), result["title"].as_str()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" — ");
            Some(CoverCandidate {
                url: big.to_string(),
                thumbnail: thumb.to_string(),
                width: Some(1000),
                height: Some(1000),
                source: "Deezer".into(),
                title: (!title.is_empty()).then_some(title),
            })
        })
        .collect()
}

/// The picture at the other end of a URL (a store, or a provider the server suggested).
pub async fn fetch_image(url: &str) -> Result<Vec<u8>, String> {
    let response = client().get(url).send().await.map_err(|e| format!("immagine non scaricata: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("l'immagine ha risposto {}", response.status().as_u16()));
    }
    Ok(response.bytes().await.map_err(|e| format!("immagine non letta: {e}"))?.to_vec())
}

/// Any picture (JPEG, PNG, WebP) as a JPEG whose longest side is at most `max` pixels.
/// The server's covers are shown on every client, so they are made a sane size here.
pub fn to_jpeg(data: &[u8], max: u32) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory(data).map_err(|e| format!("immagine non leggibile: {e}"))?;
    let image = if image.width().max(image.height()) > max {
        image.resize(max, max, image::imageops::FilterType::Lanczos3)
    } else {
        image
    };
    // JPEG has no transparency: an RGBA PNG must be flattened first.
    let rgb = image.to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&rgb)
        .map_err(|e| format!("immagine non convertita: {e}"))?;
    Ok(out)
}

/// Extracts a pleasant dominant RGB tint (0.0..=1.0) from a cached cover image for
/// `AlbumColorBackground`-style subtle page tinting.
pub fn dominant_rgb(path: &std::path::Path) -> Option<(f32, f32, f32)> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let small = img.resize_exact(12, 12, image::imageops::FilterType::Triangle).to_rgb8();
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut weight_sum = 0.0f64;
    for px in small.pixels() {
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Weight colorful mid-tone pixels higher, still keeping a small base weight for monochrome covers.
        let w = 0.1 + sat * sat * (1.0 - (lum - 0.5).abs() * 1.4).max(0.15);
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_sum += w;
    }
    if weight_sum <= 0.0 {
        return None;
    }
    let mut r = (sum_r / weight_sum) as f32;
    let mut g = (sum_g / weight_sum) as f32;
    let mut b = (sum_b / weight_sum) as f32;
    // Gentle 1.25x saturation boost like AlbumColorBackground.swift
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    r = (luma + (r - luma) * 1.25).clamp(0.0, 1.0);
    g = (luma + (g - luma) * 1.25).clamp(0.0, 1.0);
    b = (luma + (b - luma) * 1.25).clamp(0.0, 1.0);
    Some((r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_terms_drop_the_edition() {
        let album = AlbumItem {
            id: "x".into(),
            name: "10,000 Days (Deluxe Edition)".into(),
            album_artist: Some("Tool".into()),
            production_year: None,
            genres: None,
            date_created: None,
        };
        assert_eq!(search_term(&album), "Tool 10,000 Days");
        let untagged = AlbumItem { album_artist: None, ..album };
        assert_eq!(search_term(&untagged), "10,000 Days");
    }

    #[test]
    fn a_jpeg_comes_out_as_a_jpeg() {
        let source = image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 30, 30]));
        let png = {
            let mut out = Vec::new();
            image::DynamicImage::ImageRgb8(source)
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let jpeg = to_jpeg(&png, 600).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (600, 300));
    }
}
