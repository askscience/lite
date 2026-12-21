//! Radio Browser API client for the Music plugin's Radio section.
//!
//! Radio Browser (https://www.radio-browser.info) is a community-driven
//! directory of internet radio stations. The JSON API is public; the docs ask
//! clients to send a descriptive User-Agent and to register station clicks via
//! `/json/url/{uuid}` so station popularity stats stay accurate.

use serde::{Deserialize, Serialize};
use lite_compat::errors::AppError;

/// Mirrors the public API host list (DNS round-robin for api.radio-browser.info).
/// Tried in order — the first host that answers is used for the request.
const API_HOSTS: &[&str] = &[
    "https://all.api.radio-browser.info",
    "https://de1.api.radio-browser.info",
    "https://de2.api.radio-browser.info",
];

#[derive(Clone)]
pub struct RadioBrowserClient {
    client: reqwest::Client,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Station {
    pub stationuuid: String,
    pub name: String,
    /// Resolved stream URL the player should open.
    pub url_resolved: String,
    #[serde(default)]
    pub favicon: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub countrycode: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub bitrate: u32,
    #[serde(default)]
    pub votes: u32,
    #[serde(default)]
    pub clickcount: u32,
}

#[derive(Debug, Deserialize)]
struct ClickResponse {
    url: String,
}

#[derive(Debug, Default)]
pub struct StationQuery<'a> {
    pub name: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub country: Option<&'a str>,
    /// ISO 3166-1 alpha-2 code (`IT`, `GB`): an exact country match.
    pub countrycode: Option<&'a str>,
    pub language: Option<&'a str>,
    pub limit: u32,
    /// Skip this many results (the window's "load more").
    pub offset: u32,
}

impl Default for RadioBrowserClient {
    fn default() -> Self {
        Self::new()
    }
}

impl RadioBrowserClient {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .user_agent(crate::artwork::USER_AGENT)
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
        }
    }

    /// GET `path` against the API hosts in order; first success wins.
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, AppError> {
        let mut last_err: Option<AppError> = None;
        for host in API_HOSTS {
            let url = format!("{}/json/{}", host, path);
            match self.client.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    return resp.json::<T>().await.map_err(|e| {
                        AppError::Internal(format!("Failed to parse Radio Browser response: {}", e))
                    });
                }
                Ok(resp) => {
                    last_err = Some(AppError::Internal(format!(
                        "Radio Browser error: {}",
                        resp.status()
                    )));
                }
                Err(e) => {
                    last_err = Some(AppError::Http(e));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| AppError::Internal("Radio Browser unreachable".into())))
    }

    /// Search stations by name/tag/country/language, ranked by votes.
    pub async fn search(&self, q: &StationQuery<'_>) -> Result<Vec<Station>, AppError> {
        let limit = q.limit.clamp(1, 100);
        let mut path = format!(
            "stations/search?hidebroken=true&order=votes&reverse=true&limit={}",
            limit
        );
        if let Some(name) = q.name.filter(|s| !s.trim().is_empty()) {
            path.push_str(&format!("&name={}", lite_compat::services::percent_encode(name.trim())));
        }
        if let Some(tag) = q.tag.filter(|s| !s.trim().is_empty()) {
            path.push_str(&format!("&tag={}", lite_compat::services::percent_encode(tag.trim())));
        }
        if let Some(country) = q.country.filter(|s| !s.trim().is_empty()) {
            path.push_str(&format!("&country={}", lite_compat::services::percent_encode(country.trim())));
        }
        if let Some(code) = q.countrycode.map(str::trim).filter(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic())) {
            path.push_str(&format!("&countrycode={}", code.to_ascii_uppercase()));
        }
        if q.offset > 0 {
            path.push_str(&format!("&offset={}", q.offset.min(5000)));
        }
        if let Some(language) = q.language.filter(|s| !s.trim().is_empty()) {
            path.push_str(&format!("&language={}", lite_compat::services::percent_encode(language.trim())));
        }
        let mut stations: Vec<Station> = self.get(&path).await?;
        if lite_compat::services::is_family_child() {
            stations.retain(|s| !is_adult(s));
        }
        Ok(stations)
    }

    /// Fetch a single station by its UUID (none for a child when it is adult).
    pub async fn by_uuid(&self, uuid: &str) -> Result<Option<Station>, AppError> {
        let stations: Vec<Station> = self
            .get(&format!("stations/byuuid/{}", lite_compat::services::percent_encode(uuid)))
            .await?;
        let child = lite_compat::services::is_family_child();
        Ok(stations.into_iter().next().filter(|s| !(child && is_adult(s))))
    }

    /// Register a click for the station and get the playable stream URL.
    /// (This is the endpoint Radio Browser asks players to hit on play.)
    pub async fn register_click(&self, uuid: &str) -> Result<String, AppError> {
        let resp: ClickResponse = self
            .get(&format!("url/{}", lite_compat::services::percent_encode(uuid)))
            .await?;
        Ok(resp.url)
    }
}

/// Tags (whole, as Radio Browser's users write them) and name words that
/// mark a station adult; such stations are hidden on a child's account
/// (family settings). Radio Browser has no rating, only these tags.
/// "adult contemporary" is a music genre, so only the bare tag counts.
const ADULT_TAGS: &[&str] = &["adult", "adults only", "erotic", "erotica", "sex", "sexy", "xxx", "porn", "nsfw", "18+", "explicit"];
const ADULT_NAME_WORDS: &[&str] = &["erotic", "erotica", "sex", "sexy", "xxx", "porn", "nsfw", "18+"];

pub fn is_adult(s: &Station) -> bool {
    s.tags.split(',').any(|t| ADULT_TAGS.contains(&t.trim().to_ascii_lowercase().as_str()))
        || s.name.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric() && c != '+').any(|w| ADULT_NAME_WORDS.contains(&w))
}

#[cfg(test)]
mod family_tests {
    use super::*;

    #[test]
    fn adult_stations_are_found_by_their_tags() {
        let st = |name: &str, tags: &str| Station { name: name.into(), tags: tags.into(), ..Default::default() };
        assert!(is_adult(&st("Night", "pop,Adult,talk")));
        assert!(is_adult(&st("XXX Radio", "")));
        assert!(!is_adult(&st("Hits", "adult contemporary,pop")), "a music genre");
        assert!(!is_adult(&st("Classic FM", "classical,news")));
        assert!(!is_adult(&st("Sussex Radio", "local")), "whole words only");
    }
}
