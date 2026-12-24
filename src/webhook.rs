//! Discord webhook notifications.

use std::time::Duration;

use color_eyre::eyre::{Result, bail, eyre};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::ApiError;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PingMode {
    #[default]
    None,
    Everyone,
    SpecificId,
}

/// An empty URL disables notifications.
pub fn validate_url(input: &str) -> Result<()> {
    let value = input.trim();
    if value.is_empty() {
        return Ok(());
    }
    let url = reqwest::Url::parse(value)
        .map_err(|error| ApiError::invalid(format!("invalid webhook URL: {error}")))?;
    let host = url.host_str().unwrap_or_default();
    let discord = ["discord.com", "discordapp.com"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")));
    if url.scheme() != "https" || !discord || !url.path().starts_with("/api/webhooks/") {
        bail!(ApiError::invalid(
            "webhook URL must be a Discord webhook (https://discord.com/api/webhooks/...)"
        ));
    }
    Ok(())
}

pub fn validate_ping_id(mode: PingMode, ping_id: &str) -> Result<()> {
    if mode != PingMode::SpecificId {
        return Ok(());
    }
    let ping_id = ping_id.trim();
    if ping_id.is_empty() {
        bail!(ApiError::invalid("enter the user or role ID to mention"));
    }
    if !ping_id.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!(ApiError::invalid("user or role IDs are digits only"));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Webhook {
    pub url: String,
    pub ping_mode: PingMode,
    pub ping_id: String,
}

impl Webhook {
    /// The configured webhook, or `None` when notifications are off.
    pub fn configured(url: &str, ping_mode: PingMode, ping_id: &str) -> Option<Self> {
        (!url.trim().is_empty()).then(|| Self {
            url: url.trim().to_string(),
            ping_mode,
            ping_id: ping_id.trim().to_string(),
        })
    }

    pub async fn post(&self, title: &str, description: &str) -> Result<()> {
        let (mention, allowed_mentions) = match self.ping_mode {
            PingMode::None => (String::new(), json!({ "parse": [] })),
            PingMode::Everyone => ("@everyone ".into(), json!({ "parse": ["everyone"] })),
            PingMode::SpecificId => (
                format!("<@{id}> <@&{id}> ", id = self.ping_id),
                json!({ "parse": [], "users": [self.ping_id], "roles": [self.ping_id] }),
            ),
        };
        let body = json!({
            "content": format!("{mention}**{title}**"),
            "allowed_mentions": allowed_mentions,
            "embeds": [{ "title": title, "description": description, "color": 0x2ecc71u32 }],
        });
        let response = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?
            .post(&self.url)
            .json(&body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(eyre!("Discord answered {}", response.status()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_discord_webhooks_are_accepted() {
        validate_url("").unwrap();
        validate_url("https://discord.com/api/webhooks/1/abc").unwrap();
        validate_url("https://canary.discord.com/api/webhooks/1/abc").unwrap();
        assert!(validate_url("https://notdiscord.com.evil.io/api/webhooks/1").is_err());
        assert!(validate_url("http://discord.com/api/webhooks/1/abc").is_err());
        assert!(validate_url("https://discord.com/channels/1").is_err());
    }

    #[test]
    fn ping_ids_are_numeric() {
        validate_ping_id(PingMode::None, "").unwrap();
        validate_ping_id(PingMode::SpecificId, "1234").unwrap();
        assert!(validate_ping_id(PingMode::SpecificId, "").is_err());
        assert!(validate_ping_id(PingMode::SpecificId, "12ab").is_err());
    }
}
