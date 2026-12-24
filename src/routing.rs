//! Folder rules: regex patterns on the file name pick where a download goes.

use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;

/// Older builds stored the default folder as a final rule with this pattern.
pub const FALLBACK_PATTERN: &str = "*";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingRule {
    pub pattern: String,
    pub directory: String,
}

#[derive(Debug, Clone)]
pub struct Route {
    /// The matching rule's index, or `None` for the default folder.
    pub rule: Option<usize>,
    pub directory: PathBuf,
}

pub fn validate_rules(default_dir: &str, rules: &[RoutingRule]) -> Result<()> {
    validate_directory(default_dir)?;
    for (index, rule) in rules.iter().enumerate() {
        validate_rule(rule)
            .map_err(|error| ApiError::invalid(format!("folder rule {}: {error}", index + 1)))?;
    }
    Ok(())
}

pub fn validate_rule(rule: &RoutingRule) -> Result<()> {
    let pattern = rule.pattern.trim();
    if pattern.is_empty() {
        bail!(ApiError::invalid("pattern cannot be empty"));
    }
    if pattern == FALLBACK_PATTERN {
        bail!(ApiError::invalid(
            "'*' is not a regex; the default folder already catches everything"
        ));
    }
    Regex::new(pattern).map_err(|error| ApiError::invalid(format!("invalid regex: {error}")))?;
    validate_directory(&rule.directory)?;
    Ok(())
}

/// A folder that exists, or can be created because its parent exists.
pub fn validate_directory(input: &str) -> Result<PathBuf> {
    if input.trim().is_empty() {
        bail!(ApiError::invalid("folder cannot be empty"));
    }
    let path = expand_home(input.trim());
    if !path.is_absolute() {
        bail!(ApiError::invalid(
            "folder must be an absolute path (or start with ~/)"
        ));
    }
    if path.exists() {
        if path.is_dir() {
            return Ok(path);
        }
        bail!(ApiError::invalid(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    match path.parent() {
        Some(parent) if parent.is_dir() => Ok(path),
        _ => bail!(ApiError::invalid(format!(
            "{} does not exist and its parent folder is missing",
            path.display()
        ))),
    }
}

/// The first matching rule's folder, or the default folder. Rules that no
/// longer compile are skipped rather than blocking every download.
pub fn route(default_dir: &str, rules: &[RoutingRule], filename: &str) -> Route {
    rules
        .iter()
        .enumerate()
        .find(|(_, rule)| Regex::new(&rule.pattern).is_ok_and(|regex| regex.is_match(filename)))
        .map(|(index, rule)| Route {
            rule: Some(index),
            directory: expand_home(&rule.directory),
        })
        .unwrap_or_else(|| Route {
            rule: None,
            directory: expand_home(default_dir),
        })
}

pub fn expand_home(input: &str) -> PathBuf {
    match input.strip_prefix("~/") {
        Some(rest) => home_dir().join(rest),
        None if input == "~" => home_dir(),
        None => PathBuf::from(input),
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new("/").to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, directory: &str) -> RoutingRule {
        RoutingRule {
            pattern: pattern.into(),
            directory: directory.into(),
        }
    }

    #[test]
    fn first_match_wins_then_default() {
        let rules = vec![rule(r"\.iso$", "/isos"), rule(r"\.(iso|img)$", "/images")];
        let matched = route("/downloads", &rules, "disk.iso");
        assert_eq!(matched.rule, Some(0));
        assert_eq!(matched.directory, PathBuf::from("/isos"));
        let fallback = route("/downloads", &rules, "notes.txt");
        assert_eq!(fallback.rule, None);
        assert_eq!(fallback.directory, PathBuf::from("/downloads"));
    }

    #[test]
    fn rejects_bad_rules() {
        let tmp = std::env::temp_dir().display().to_string();
        assert!(validate_rule(&rule("(", &tmp)).is_err());
        assert!(validate_rule(&rule("*", &tmp)).is_err());
        assert!(validate_rule(&rule("x", "relative/dir")).is_err());
        validate_rule(&rule(r"\.mkv$", &tmp)).unwrap();
    }
}
