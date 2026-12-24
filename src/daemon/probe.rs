//! Looks a link up before it is queued: its kind, size, and file names.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use reqwest::{
    StatusCode,
    header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE},
};

use crate::{
    api::{ApiError, FilenameCandidate, FilenameSource, LinkKind, ResolvedUrl},
    links::{self, Scheme},
    qbt::MAX_TORRENT_BYTES,
};

/// A preview followed by an add should not probe the server twice.
const CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Prober {
    client: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, (Instant, ResolvedUrl)>>>,
}

impl Prober {
    pub fn new(timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .timeout(timeout)
            .build()
            .expect("an HTTP client with default TLS settings always builds");
        Self {
            client,
            cache: Arc::default(),
        }
    }

    /// Fails only for links that cannot be downloaded at all. An unreachable
    /// server is reported as a warning, since aria2 retries what a probe
    /// cannot reach.
    pub async fn resolve(&self, url: &str) -> Result<ResolvedUrl, ApiError> {
        let url = url.trim();
        let scheme = links::classify(url).map_err(|error| ApiError::from_report(&error))?;
        if scheme == Scheme::Magnet {
            return Ok(ResolvedUrl {
                url: url.into(),
                kind: LinkKind::Magnet,
                final_url: None,
                supports_ranges: false,
                total_bytes: None,
                content_type: None,
                candidates: vec![FilenameCandidate {
                    name: links::magnet_name(url).unwrap_or_else(|| "torrent".into()),
                    source: FilenameSource::Magnet,
                }],
                warning: None,
            });
        }
        if let Some(hit) = self.cached(url) {
            return Ok(hit);
        }
        let resolved = if links::is_http(url) {
            self.probe_http(url).await
        } else {
            offline(url, None)
        };
        let mut cache = self.cache.lock().expect("probe cache poisoned");
        cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
        cache.insert(url.into(), (Instant::now(), resolved.clone()));
        Ok(resolved)
    }

    /// Fetch a `.torrent` file.
    pub async fn torrent(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        if !links::is_http(url) {
            return Err(ApiError::invalid("that isn't a link to a .torrent file"));
        }
        let failed = |error: reqwest::Error| {
            ApiError::unavailable(format!("could not fetch the torrent: {error}"))
        };
        let mut response = self
            .client
            .get(url.trim())
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(failed)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_TORRENT_BYTES {
                return Err(ApiError::invalid("that file is too big to be a torrent"));
            }
        }
        Ok(bytes)
    }

    fn cached(&self, url: &str) -> Option<ResolvedUrl> {
        let cache = self.cache.lock().expect("probe cache poisoned");
        cache
            .get(url)
            .filter(|(at, _)| at.elapsed() < CACHE_TTL)
            .map(|(_, resolved)| resolved.clone())
    }

    async fn probe_http(&self, url: &str) -> ResolvedUrl {
        // Some servers reject HEAD; a one-byte range GET tells us the same.
        let response = match self.client.head(url).send().await {
            Ok(response)
                if !matches!(
                    response.status(),
                    StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
                ) && !response.status().is_client_error() =>
            {
                Ok(response)
            }
            _ => self.client.get(url).header(RANGE, "bytes=0-0").send().await,
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                return offline(url, Some(format!("could not reach the server: {error}")));
            }
        };
        let warning = (!response.status().is_success())
            .then(|| format!("the server answered {}", response.status()));
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value: &reqwest::header::HeaderValue| value.to_str().ok())
                .map(str::to_string)
        };
        let content_type = header(CONTENT_TYPE);
        let final_url = response.url().to_string();
        let total_bytes = if response.status() == StatusCode::PARTIAL_CONTENT {
            header(CONTENT_RANGE).and_then(|range| range.rsplit('/').next()?.trim().parse().ok())
        } else {
            header(CONTENT_LENGTH)
                .and_then(|length| length.trim().parse().ok())
                .filter(|bytes| *bytes > 0)
        };

        let mut candidates: Vec<FilenameCandidate> = Vec::new();
        let guesses = [
            (
                header(CONTENT_DISPOSITION)
                    .and_then(|value| links::content_disposition_filename(&value)),
                FilenameSource::Server,
            ),
            (
                links::url_filename(&final_url).filter(|_| final_url != url),
                FilenameSource::Redirect,
            ),
            (links::url_filename(url), FilenameSource::Url),
            (Some("download".into()), FilenameSource::Url),
        ];
        for (name, source) in guesses {
            if let Some(name) = name
                && !candidates.iter().any(|known| known.name == name)
                && (candidates.is_empty() || source != FilenameSource::Url || name != "download")
            {
                candidates.push(FilenameCandidate { name, source });
            }
        }

        let torrent = content_type
            .as_deref()
            .is_some_and(links::is_torrent_content_type)
            || links::is_torrent_name(&final_url)
            || candidates
                .iter()
                .any(|candidate| links::is_torrent_name(&candidate.name));
        ResolvedUrl {
            url: url.into(),
            kind: if torrent {
                LinkKind::Torrent
            } else {
                LinkKind::File
            },
            final_url: (final_url != url).then_some(final_url),
            supports_ranges: warning.is_none()
                && (response.status() == StatusCode::PARTIAL_CONTENT
                    || header(reqwest::header::ACCEPT_RANGES)
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bytes"))),
            total_bytes,
            content_type,
            candidates,
            warning,
        }
    }
}

/// What can be said about a link without contacting its server.
fn offline(url: &str, warning: Option<String>) -> ResolvedUrl {
    ResolvedUrl {
        url: url.into(),
        kind: if links::is_torrent_name(url) {
            LinkKind::Torrent
        } else {
            LinkKind::File
        },
        final_url: None,
        supports_ranges: false,
        total_bytes: None,
        content_type: None,
        candidates: vec![FilenameCandidate {
            name: links::fallback_name(url),
            source: FilenameSource::Url,
        }],
        warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn magnets_and_bad_links_resolve_without_network() {
        let prober = Prober::new(Duration::from_secs(1));
        let magnet = prober
            .resolve("magnet:?xt=urn:btih:abc&dn=Big.Show.mkv")
            .await
            .unwrap();
        assert_eq!(magnet.kind, LinkKind::Magnet);
        assert_eq!(magnet.suggested_name(), "Big.Show.mkv");
        assert!(prober.resolve("javascript:alert(1)").await.is_err());
        let ftp = prober
            .resolve("ftp://example.com/pub/file.iso")
            .await
            .unwrap();
        assert_eq!(ftp.suggested_name(), "file.iso");
    }

    #[tokio::test]
    async fn unreachable_servers_are_a_warning_not_an_error() {
        let prober = Prober::new(Duration::from_millis(300));
        let resolved = prober
            .resolve("http://127.0.0.1:9/thing.torrent")
            .await
            .unwrap();
        assert!(resolved.warning.is_some());
        assert_eq!(resolved.kind, LinkKind::Torrent);
        assert_eq!(resolved.suggested_name(), "thing.torrent");
    }
}
