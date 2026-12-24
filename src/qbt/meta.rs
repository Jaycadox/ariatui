//! Reading `.torrent` files and magnet links before they are added.

use librqbit::{ByteBufOwned, FileIteratorName, torrent_from_bytes};
use reqwest::Url;

use super::model::{TorrentMeta, TorrentMetaFile};
use crate::api::ApiError;

/// Bigger than any sensible `.torrent` file.
pub const MAX_TORRENT_BYTES: usize = 32 << 20;

pub fn parse(bytes: &[u8]) -> Result<TorrentMeta, ApiError> {
    let invalid = || ApiError::invalid("that isn't a .torrent file AriaTUI can read");
    let torrent = torrent_from_bytes::<ByteBufOwned>(bytes).map_err(|_| invalid())?;
    let text = |bytes: &ByteBufOwned| String::from_utf8_lossy(bytes.as_ref()).into_owned();
    let info = &torrent.info;
    let name = info.name.as_ref().map(text).unwrap_or_default();
    let files = info
        .iter_file_details()
        .map_err(|_| invalid())?
        // qBittorrent leaves padding out of its file numbers too.
        .filter(|file| !file.attrs().padding)
        .map(|file| TorrentMetaFile {
            path: match &file.filename {
                FileIteratorName::Single(name) => name.map(text).unwrap_or_default(),
                FileIteratorName::Tree(parts) => {
                    parts.iter().map(text).collect::<Vec<_>>().join("/")
                }
            },
            bytes: file.len,
        })
        .collect::<Vec<_>>();
    let mut trackers = torrent
        .iter_announce()
        .map(|url| host(&text(url)))
        .collect::<Vec<_>>();
    trackers.sort();
    trackers.dedup();
    Ok(TorrentMeta {
        name,
        hash: torrent.info_hash.as_string(),
        total_bytes: files.iter().map(|file| file.bytes).sum(),
        files,
        private: info.private,
        trackers,
        comment: torrent.comment.as_ref().map(text).unwrap_or_default(),
        already_added: false,
    })
}

/// A magnet's info hash the way qBittorrent writes it.
pub fn magnet_hash(magnet: &str) -> Option<String> {
    let url = Url::parse(magnet.trim()).ok()?;
    let topics = url
        .query_pairs()
        .filter(|(key, _)| key == "xt")
        .map(|(_, value)| value.into_owned())
        .collect::<Vec<_>>();
    if let Some(hash) = topics
        .iter()
        .find_map(|topic| topic.strip_prefix("urn:btih:"))
    {
        return match hash.len() {
            40 if hash.bytes().all(|b| b.is_ascii_hexdigit()) => Some(hash.to_ascii_lowercase()),
            32 => base32_hex(hash),
            _ => None,
        };
    }
    // A v2-only torrent is known by the start of its SHA-256.
    let v2 = topics
        .iter()
        .find_map(|topic| topic.strip_prefix("urn:btmh:1220"))?;
    v2.get(..40).map(str::to_ascii_lowercase)
}

fn base32_hex(input: &str) -> Option<String> {
    let mut bits = 0u32;
    let mut held = 0;
    let mut out = String::with_capacity(40);
    for byte in input.bytes() {
        let value = match byte.to_ascii_uppercase() {
            b @ b'A'..=b'Z' => b - b'A',
            b @ b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u32::from(value);
        held += 5;
        while held >= 4 {
            held -= 4;
            out.push(char::from_digit((bits >> held) & 15, 16)?);
        }
        bits &= (1 << held) - 1;
    }
    Some(out)
}

/// The host of a tracker, without the key its address may contain.
pub fn host(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_and_hides_tracker_keys() {
        let bytes = b"d8:announce39:https://tracker.example/announce/secret4:infod5:filesld6:lengthi5e4:pathl1:a5:b.mkveed6:lengthi7e4:pathl5:c.srteee4:name4:Show12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
        let meta = parse(bytes).unwrap();
        assert_eq!(meta.name, "Show");
        assert_eq!(meta.total_bytes, 12);
        assert_eq!(meta.files[0].path, "a/b.mkv");
        assert_eq!(meta.trackers, ["tracker.example"]);
        assert_eq!(meta.hash.len(), 40);
        assert!(parse(b"<html>not found</html>").is_err());
    }

    #[test]
    fn reads_magnet_hashes() {
        let hex = "c12fe1c06bba254a9dc9f519b335aa7c1367a88a";
        let magnet = format!("magnet:?dn=x&xt=urn:btih:{}", hex.to_uppercase());
        assert_eq!(magnet_hash(&magnet).as_deref(), Some(hex));
        let base32 = "magnet:?xt=urn:btih:YEX6DQDLXISUVHOJ6UM3GNNKPQJWPKEK";
        assert_eq!(magnet_hash(base32).as_deref(), Some(hex));
        assert_eq!(magnet_hash("magnet:?dn=x"), None);
    }
}
