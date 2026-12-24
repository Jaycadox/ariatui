//! Pure helpers for download links: which kind a link is, and what file
//! name it implies.

use color_eyre::eyre::{Result, bail};
use reqwest::Url;

use crate::api::ApiError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// HTTP(S), FTP, or SFTP: something aria2 fetches.
    Remote,
    Magnet,
}

pub fn classify(input: &str) -> Result<Scheme> {
    let input = input.trim();
    if input.is_empty() {
        bail!(ApiError::invalid("link cannot be empty"));
    }
    let parsed =
        Url::parse(input).map_err(|_| ApiError::invalid("that does not look like a link"))?;
    match parsed.scheme() {
        "http" | "https" | "ftp" | "sftp" => Ok(Scheme::Remote),
        "magnet" => Ok(Scheme::Magnet),
        other => bail!(ApiError::invalid(format!(
            "unsupported link type '{other}' (use http, https, ftp, sftp, or magnet)"
        ))),
    }
}

pub fn is_http(input: &str) -> bool {
    Url::parse(input.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// A magnet link's `dn` display name.
pub fn magnet_name(input: &str) -> Option<String> {
    let parsed = Url::parse(input.trim()).ok()?;
    if parsed.scheme() != "magnet" {
        return None;
    }
    parsed
        .query_pairs()
        .find(|(key, _)| key == "dn")
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The last non-empty path segment of a URL, percent-decoded.
pub fn url_filename(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let segment = parsed
        .path_segments()?
        .rfind(|segment| !segment.is_empty())?;
    let decoded = percent_decode(segment);
    let name = decoded.trim();
    (!name.is_empty() && validate_filename(name).is_ok()).then(|| name.to_string())
}

/// The name to route and save a link under when nothing better is known.
pub fn fallback_name(url: &str) -> String {
    magnet_name(url)
        .or_else(|| url_filename(url))
        .unwrap_or_else(|| "download".into())
}

pub fn is_torrent_name(value: &str) -> bool {
    let path = Url::parse(value).map_or_else(|_| value.to_string(), |url| url.path().to_string());
    std::path::Path::new(&path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("torrent"))
}

/// A `.torrent` file on this machine rather than a link.
pub fn is_torrent_path(input: &str) -> bool {
    let input = input.trim();
    !input.contains("://") && !input.starts_with("magnet:") && is_torrent_name(input)
}

pub fn is_torrent_content_type(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.contains("application/x-bittorrent") || value.contains("application/x-torrent")
}

/// The file name from a `Content-Disposition` header, preferring the
/// RFC 5987 `filename*` form.
pub fn content_disposition_filename(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').map(str::trim) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                // charset'language'percent-encoded
                let encoded = value.trim().trim_matches('"');
                let encoded = encoded.splitn(3, '\'').nth(2).unwrap_or(encoded);
                let name = percent_decode(encoded);
                if let Some(name) = sanitize(&name) {
                    return Some(name);
                }
            }
            "filename" if plain.is_none() => plain = sanitize(value.trim().trim_matches('"')),
            _ => {}
        }
    }
    plain
}

/// Strip any directory part a server sends and reject unusable names.
fn sanitize(name: &str) -> Option<String> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    validate_filename(name).ok().map(str::to_string)
}

pub fn validate_filename(input: &str) -> Result<&str> {
    let name = input.trim();
    if name.is_empty() {
        bail!(ApiError::invalid("file name cannot be empty"));
    }
    if matches!(name, "." | "..") {
        bail!(ApiError::invalid("file name cannot be '.' or '..'"));
    }
    if name.contains(['/', '\\', '\0']) {
        bail!(ApiError::invalid(
            "file name must not contain path separators"
        ));
    }
    Ok(name)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = input.get(index + 1..index + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_supported_schemes() {
        assert_eq!(
            classify("https://example.com/a.iso").unwrap(),
            Scheme::Remote
        );
        assert_eq!(
            classify("sftp://example.com/a.iso").unwrap(),
            Scheme::Remote
        );
        assert_eq!(classify("magnet:?xt=urn:btih:abc").unwrap(), Scheme::Magnet);
        assert!(classify("javascript:alert(1)").is_err());
        assert!(classify("  ").is_err());
    }

    #[test]
    fn derives_names_from_links() {
        assert_eq!(
            url_filename("https://example.com/files/My%20File.iso?x=1").as_deref(),
            Some("My File.iso")
        );
        assert_eq!(url_filename("https://example.com/"), None);
        assert_eq!(
            magnet_name("magnet:?xt=urn:btih:abc&dn=ubuntu.iso").as_deref(),
            Some("ubuntu.iso")
        );
        assert_eq!(fallback_name("https://example.com/"), "download");
    }

    #[test]
    fn reads_content_disposition() {
        assert_eq!(
            content_disposition_filename(r#"attachment; filename="report.pdf""#).as_deref(),
            Some("report.pdf")
        );
        assert_eq!(
            content_disposition_filename(
                "attachment; filename=\"fallback.txt\"; filename*=UTF-8''na%C3%AFve.txt"
            )
            .as_deref(),
            Some("naïve.txt")
        );
        assert_eq!(
            content_disposition_filename(r#"attachment; filename="../../etc/passwd""#).as_deref(),
            Some("passwd")
        );
        assert_eq!(content_disposition_filename("inline"), None);
    }

    #[test]
    fn detects_torrents() {
        assert!(is_torrent_name("https://example.com/a.torrent?x=1"));
        assert!(!is_torrent_name("https://example.com/a.iso"));
        assert!(is_torrent_content_type(
            "application/x-bittorrent; charset=binary"
        ));
    }
}
