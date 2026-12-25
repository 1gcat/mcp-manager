use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/1gcat/mcp-manager/releases/latest/download/latest.json";
pub const DEFAULT_GITHUB_API_URL: &str =
    "https://api.github.com/repos/1gcat/mcp-manager/releases/latest";
pub const REPOSITORY_URL: &str = "https://github.com/1gcat/mcp-manager";
pub const RELEASES_URL: &str = "https://github.com/1gcat/mcp-manager/releases";

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const UPDATE_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;
pub const MAX_RELEASE_NOTES_CHARS: usize = 1600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub version: String,
    pub tag_name: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    pub release_url: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: BTreeMap<String, ManifestAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckTrigger {
    Startup,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate,
    Available(ReleaseInfo),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at_ms: u64,
    },
    Available(ReleaseInfo),
    Failed {
        message: String,
    },
}

impl UpdateState {
    pub fn has_available_update(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

#[derive(Debug, Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    is_prerelease: bool,
}

impl SemVer {
    fn tuple(self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }

    fn is_newer_stable_than(self, current: Self) -> bool {
        if self.is_prerelease {
            return false;
        }
        self.tuple() > current.tuple() || (self.tuple() == current.tuple() && current.is_prerelease)
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_numeric_ident(part: &str, raw: &str) -> Result<u64, String> {
    if part.is_empty()
        || !part.bytes().all(|b| b.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return Err(format!("invalid version `{raw}`"));
    }
    part.parse::<u64>()
        .map_err(|_| format!("invalid version `{raw}`"))
}

fn parse_semver(raw: &str) -> Result<SemVer, String> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let without_build = match without_v.split_once('+') {
        Some((_, "")) => return Err(format!("invalid version `{raw}`")),
        Some((head, _)) => head,
        None => without_v,
    };

    let (core, is_prerelease) = match without_build.split_once('-') {
        Some((_, "")) => return Err(format!("invalid version `{raw}`")),
        Some((head, _)) => (head, true),
        None => (without_build, false),
    };

    let mut parts = core.split('.');
    let major = parts
        .next()
        .ok_or_else(|| format!("invalid version `{raw}`"))?;
    let minor = parts
        .next()
        .ok_or_else(|| format!("invalid version `{raw}`"))?;
    let patch = parts
        .next()
        .ok_or_else(|| format!("invalid version `{raw}`"))?;
    if parts.next().is_some() {
        return Err(format!("invalid version `{raw}`"));
    }

    Ok(SemVer {
        major: parse_numeric_ident(major, raw)?,
        minor: parse_numeric_ident(minor, raw)?,
        patch: parse_numeric_ident(patch, raw)?,
        is_prerelease,
    })
}

pub fn is_safe_https_url(raw: &str) -> bool {
    is_allowed_url(raw, false)
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p > 0)
}

fn is_valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

pub(crate) fn is_allowed_url(raw: &str, allow_loopback_http: bool) -> bool {
    if raw.is_empty()
        || raw.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '"' | '\\' | '<' | '>' | '{' | '}' | '|' | '^' | '`')
        })
    {
        return false;
    }

    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };

    let is_https = scheme.eq_ignore_ascii_case("https");
    let is_http = scheme.eq_ignore_ascii_case("http");
    if !is_https && !(is_http && allow_loopback_http) {
        return false;
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let host = if authority.starts_with('[') {
        let Some(close_idx) = authority.find(']') else {
            return false;
        };
        let inner = &authority[1..close_idx];
        if inner.is_empty()
            || !inner.contains(':')
            || !inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':')
        {
            return false;
        }
        let after = &authority[close_idx + 1..];
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            if !is_valid_port(port) {
                return false;
            }
        }
        &authority[..=close_idx]
    } else {
        let (host, port_opt) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if !is_valid_hostname(host) {
            return false;
        }
        if let Some(port) = port_opt
            && !is_valid_port(port)
        {
            return false;
        }
        host
    };

    if is_http {
        host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
    } else {
        true
    }
}

pub fn trim_release_notes(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let start_idx = if raw.trim_start().starts_with("### Downloads") {
        lines
            .iter()
            .position(|line| line.trim() == "---")
            .map_or(0, |idx| idx + 1)
    } else {
        0
    };

    let mut cleaned: Vec<&str> = Vec::new();
    let mut prev_blank = false;
    for &line in &lines[start_idx..] {
        if line.trim_start().starts_with("## 产物说明") {
            break;
        }
        let trimmed = line.trim_end();
        let is_blank = trimmed.trim().is_empty();
        if is_blank {
            if !prev_blank && !cleaned.is_empty() {
                cleaned.push("");
            }
        } else {
            cleaned.push(trimmed);
        }
        prev_blank = is_blank;
    }

    while cleaned.last().is_some_and(|line| line.is_empty()) {
        cleaned.pop();
    }

    let joined = cleaned.join("\n");
    if joined.chars().count() <= MAX_RELEASE_NOTES_CHARS {
        return joined;
    }
    let truncated: String = joined.chars().take(MAX_RELEASE_NOTES_CHARS).collect();
    format!("{}…", truncated.trim_end())
}

pub fn evaluate_manifest(
    manifest: &UpdateManifest,
    current_version: &str,
) -> Result<UpdateCheckOutcome, String> {
    evaluate_manifest_with_url_policy(manifest, current_version, false)
}

fn evaluate_manifest_with_url_policy(
    manifest: &UpdateManifest,
    current_version: &str,
    allow_loopback_http: bool,
) -> Result<UpdateCheckOutcome, String> {
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported update manifest schema version: {} (expected {})",
            manifest.schema_version, MANIFEST_SCHEMA_VERSION
        ));
    }

    let current = parse_semver(current_version)?;
    let latest = parse_semver(&manifest.version)?;
    if manifest.prerelease || !latest.is_newer_stable_than(current) {
        return Ok(UpdateCheckOutcome::UpToDate);
    }

    if !is_allowed_url(&manifest.release_url, allow_loopback_http) {
        return Err(format!(
            "Update manifest contains an unsafe release URL: {}",
            manifest.release_url
        ));
    }

    let normalized_version = latest.to_string();
    let tag_name = if manifest.tag_name.trim().is_empty() {
        format!("v{normalized_version}")
    } else {
        manifest.tag_name.trim().to_string()
    };

    Ok(UpdateCheckOutcome::Available(ReleaseInfo {
        version: normalized_version,
        tag_name,
        release_url: manifest.release_url.clone(),
        published_at: manifest
            .published_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        notes: trim_release_notes(&manifest.notes),
    }))
}

fn evaluate_github_release_with_url_policy(
    release: &GitHubLatestRelease,
    current_version: &str,
    allow_loopback_http: bool,
) -> Result<UpdateCheckOutcome, String> {
    if release.draft || release.prerelease {
        return Ok(UpdateCheckOutcome::UpToDate);
    }

    let current = parse_semver(current_version)?;
    let latest = parse_semver(&release.tag_name)?;
    if !latest.is_newer_stable_than(current) {
        return Ok(UpdateCheckOutcome::UpToDate);
    }

    if !is_allowed_url(&release.html_url, allow_loopback_http) {
        return Err(format!(
            "GitHub release contains an unsafe URL: {}",
            release.html_url
        ));
    }

    let normalized_version = latest.to_string();
    let tag_name = if release.tag_name.trim().is_empty() {
        format!("v{normalized_version}")
    } else {
        release.tag_name.trim().to_string()
    };

    Ok(UpdateCheckOutcome::Available(ReleaseInfo {
        version: normalized_version,
        tag_name,
        release_url: release.html_url.clone(),
        published_at: release
            .published_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        notes: trim_release_notes(release.body.as_deref().unwrap_or("")),
    }))
}

fn read_bounded_body(body: &mut ureq::Body) -> Result<String, String> {
    body.with_config()
        .limit(MAX_RESPONSE_BYTES as u64)
        .read_to_string()
        .map_err(|err| format!("Failed to read update response: {err}"))
}

pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckOutcome, String> {
    check_for_updates_with_endpoints(
        DEFAULT_MANIFEST_URL,
        DEFAULT_GITHUB_API_URL,
        current_version,
        false,
    )
}

pub fn check_for_updates_with_endpoints(
    manifest_url: &str,
    api_url: &str,
    current_version: &str,
    allow_loopback_http: bool,
) -> Result<UpdateCheckOutcome, String> {
    if !is_allowed_url(manifest_url, allow_loopback_http) {
        return Err(format!("Unsafe manifest URL: {manifest_url}"));
    }
    if !is_allowed_url(api_url, allow_loopback_http) {
        return Err(format!("Unsafe fallback API URL: {api_url}"));
    }

    let mut agent_cfg = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(!allow_loopback_http)
        .timeout_global(Some(UPDATE_REQUEST_TIMEOUT));
    if allow_loopback_http {
        agent_cfg = agent_cfg.proxy(None);
    }
    let agent = agent_cfg.build().new_agent();
    let user_agent = format!("mcp-manager/{current_version}");

    let mut manifest_resp = agent
        .get(manifest_url)
        .header("User-Agent", &user_agent)
        .header("Accept", "application/json")
        .call()
        .map_err(|err| {
            warn!(endpoint = %manifest_url, error = %err, "update manifest request failed");
            format!("Network request failed: {err}")
        })?;

    let status = manifest_resp.status().as_u16();
    if (200..300).contains(&status) {
        let body = read_bounded_body(manifest_resp.body_mut())?;
        let manifest: UpdateManifest = serde_json::from_str(&body)
            .map_err(|err| format!("Failed to parse update manifest: {err}"))?;
        return evaluate_manifest_with_url_policy(&manifest, current_version, allow_loopback_http);
    }

    if status != 404 {
        warn!(endpoint = %manifest_url, status, "update manifest returned unexpected HTTP status");
        return Err(format!("Update server returned HTTP {status}"));
    }

    debug!(
        endpoint = %manifest_url,
        fallback = %api_url,
        "latest.json returned 404; falling back to GitHub Releases API"
    );

    let mut api_resp = agent
        .get(api_url)
        .header("User-Agent", &user_agent)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| {
            warn!(endpoint = %api_url, error = %err, "GitHub Releases API fallback failed");
            format!("Network request failed: {err}")
        })?;

    let api_status = api_resp.status().as_u16();
    if !(200..300).contains(&api_status) {
        warn!(endpoint = %api_url, status = api_status, "GitHub Releases API returned error status");
        return Err(format!("GitHub Releases API returned HTTP {api_status}"));
    }

    let api_body = read_bounded_body(api_resp.body_mut())?;
    let release: GitHubLatestRelease = serde_json::from_str(&api_body)
        .map_err(|err| format!("Failed to parse GitHub release response: {err}"))?;
    evaluate_github_release_with_url_policy(&release, current_version, allow_loopback_http)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;

    fn sample_manifest(version: &str, prerelease: bool) -> UpdateManifest {
        UpdateManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            version: version.to_string(),
            tag_name: format!("v{version}"),
            prerelease,
            published_at: Some("2026-12-25T08:00:00Z".to_string()),
            release_url: format!("https://github.com/1gcat/mcp-manager/releases/tag/v{version}"),
            notes: "### New Features\n- Added update checker".to_string(),
            assets: BTreeMap::new(),
        }
    }

    fn spawn_http_server<F>(max_requests: usize, handler: F) -> (String, thread::JoinHandle<()>)
    where
        F: Fn(&str) -> (&'static str, String) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                    break;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                }
                let path = request_line.split_whitespace().nth(1).unwrap_or("/");
                let (status, body) = handler(path);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn update_state_has_available_update_only_for_available_variant() {
        assert!(!UpdateState::Idle.has_available_update());
        assert!(!UpdateState::Checking.has_available_update());
        assert!(!(UpdateState::UpToDate { checked_at_ms: 1 }).has_available_update());
        assert!(
            !(UpdateState::Failed {
                message: "err".into()
            })
            .has_available_update()
        );
        assert!(
            UpdateState::Available(ReleaseInfo {
                version: "0.3.0".into(),
                tag_name: "v0.3.0".into(),
                release_url: "https://github.com/1gcat/mcp-manager/releases/tag/v0.3.0".into(),
                published_at: None,
                notes: String::new(),
            })
            .has_available_update()
        );
    }

    #[test]
    fn semver_comparison_handles_prefixes_build_metadata_and_prereleases() {
        let newer = sample_manifest("0.2.2", false);
        assert!(matches!(
            evaluate_manifest(&newer, "0.2.1").unwrap(),
            UpdateCheckOutcome::Available(info) if info.version == "0.2.2" && info.tag_name == "v0.2.2"
        ));

        let same_with_prefix_and_build = sample_manifest("V0.2.1+build.42", false);
        assert_eq!(
            evaluate_manifest(&same_with_prefix_and_build, "v0.2.1").unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        let older = sample_manifest("0.2.0", false);
        assert_eq!(
            evaluate_manifest(&older, "0.2.1").unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        let flagged_prerelease = sample_manifest("0.3.0", true);
        assert_eq!(
            evaluate_manifest(&flagged_prerelease, "0.2.1").unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        let semver_prerelease = sample_manifest("0.3.0-beta.1", false);
        assert_eq!(
            evaluate_manifest(&semver_prerelease, "0.2.1").unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        let stable_from_rc = sample_manifest("0.3.0", false);
        assert!(matches!(
            evaluate_manifest(&stable_from_rc, "0.3.0-rc.1").unwrap(),
            UpdateCheckOutcome::Available(info) if info.version == "0.3.0"
        ));

        let leading_zero = sample_manifest("01.2.3", false);
        assert!(evaluate_manifest(&leading_zero, "0.2.1").is_err());

        let invalid = sample_manifest("not-a-version", false);
        assert!(evaluate_manifest(&invalid, "0.2.1").is_err());
    }

    #[test]
    fn url_validation_rejects_unsafe_schemes_userinfo_whitespace_and_empty_host() {
        assert!(is_safe_https_url(
            "https://github.com/1gcat/mcp-manager/releases/tag/v0.3.0"
        ));
        assert!(is_safe_https_url("HTTPS://github.com/1gcat/mcp-manager"));

        for bad in [
            "",
            "   ",
            "http://github.com/1gcat/mcp-manager/releases/tag/v0.3.0",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "https://user@evil.example/tag",
            "https://github.com/1gcat/mcp-manager\r\n",
            "https://github.com/1gcat/mcp manager",
            "https:///no-host",
            "https://",
            "https://:443/path",
            r"https://\",
            r"https://\\no-host",
            r#"https://github.com/1gcat/mcp-manager/releases/tag/v1"--arg=evil"#,
            "https://github.com/a<b>c",
            "https://github.com/a{b}c",
            "https://github.com/a|b^c`d",
            "https://[not-ipv6]/",
            "https://github.com:0/",
            "https://github.com:999999/",
            "https://..bad.host/",
            "https://.leading.dot/",
            "https://trailing.dot./",
        ] {
            assert!(!is_safe_https_url(bad), "expected rejection for {bad:?}");
        }

        assert!(is_allowed_url("http://127.0.0.1:8080/latest.json", true));
        assert!(is_allowed_url("http://localhost:8080/latest.json", true));
        assert!(is_allowed_url("http://[::1]:8080/latest.json", true));
        assert!(!is_allowed_url("http://example.com/latest.json", true));
        assert!(!is_allowed_url("http://127.0.0.1:8080/latest.json", false));
    }

    #[test]
    fn trim_release_notes_strips_download_header_handles_utf8_cap_and_preserves_normal_rules() {
        let gh_body = concat!(
            "### Downloads\n\n",
            "| Platform | Package |\n",
            "|---|---|\n",
            "| Windows | zip |\n\n",
            "### Verification\n",
            "sha256sum -c SHA256SUMS.txt\n\n",
            "---\n\n",
            "### New Features\n",
            "- Update checker\n\n\n",
            "- Better logs   \n"
        );
        let trimmed = trim_release_notes(gh_body);
        assert_eq!(
            trimmed,
            "### New Features\n- Update checker\n\n- Better logs"
        );

        let normal_with_rule = "### Highlights\n- One\n\n---\n\n### Fixes\n- Two";
        let kept = trim_release_notes(normal_with_rule);
        assert!(kept.contains("### Highlights"), "kept={kept}");
        assert!(kept.contains("---"), "kept={kept}");
        assert!(kept.contains("### Fixes"), "kept={kept}");

        let with_hare_artifacts = "## 更新记录\n- 优化启动\n\n## 产物说明\n- 安装包说明";
        let stripped = trim_release_notes(with_hare_artifacts);
        assert_eq!(stripped, "## 更新记录\n- 优化启动");

        let huge_utf8 = "更新🚀".repeat(1000);
        let capped = trim_release_notes(&huge_utf8);
        assert!(capped.ends_with('…'), "capped should end with ellipsis");
        assert!(capped.chars().count() <= MAX_RELEASE_NOTES_CHARS + 1);
    }

    #[test]
    fn check_with_endpoints_parses_manifest_and_rejects_bad_schema_or_url() {
        let ok_body = serde_json::to_string(&sample_manifest("0.3.0", false)).unwrap();
        let (base, server) = spawn_http_server(1, move |path| {
            assert_eq!(path, "/latest.json");
            ("200 OK", ok_body.clone())
        });
        let outcome = check_for_updates_with_endpoints(
            &format!("{base}/latest.json"),
            &format!("{base}/api"),
            "0.2.1",
            true,
        )
        .unwrap();
        server.join().unwrap();
        assert!(matches!(
            outcome,
            UpdateCheckOutcome::Available(info)
                if info.version == "0.3.0"
                    && info.release_url == "https://github.com/1gcat/mcp-manager/releases/tag/v0.3.0"
        ));

        let mut bad_schema = sample_manifest("0.3.0", false);
        bad_schema.schema_version = 2;
        let bad_schema_body = serde_json::to_string(&bad_schema).unwrap();
        let (base2, server2) = spawn_http_server(1, move |_| ("200 OK", bad_schema_body.clone()));
        let err = check_for_updates_with_endpoints(
            &format!("{base2}/latest.json"),
            &format!("{base2}/api"),
            "0.2.1",
            true,
        )
        .unwrap_err();
        server2.join().unwrap();
        assert!(err.contains("schema"), "err={err}");

        let mut bad_url = sample_manifest("0.3.0", false);
        bad_url.release_url = "http://evil.example/release".into();
        let err_url = evaluate_manifest(&bad_url, "0.2.1").unwrap_err();
        assert!(
            err_url.contains("URL") || err_url.contains("url"),
            "err={err_url}"
        );
    }

    #[test]
    fn check_with_endpoints_rejects_oversized_or_html_200_manifest_without_calling_fallback() {
        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_srv = Arc::clone(&api_hits);
        let (base, server) = spawn_http_server(2, move |path| match path {
            "/html" => (
                "200 OK",
                "<html><body>Captive Portal Login</body></html>".into(),
            ),
            "/huge" => ("200 OK", "a".repeat(MAX_RESPONSE_BYTES + 1024)),
            _ => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                ("200 OK", "{}".into())
            }
        });

        let err_html = check_for_updates_with_endpoints(
            &format!("{base}/html"),
            &format!("{base}/api"),
            "0.2.1",
            true,
        )
        .unwrap_err();
        assert!(!err_html.is_empty());

        let err_huge = check_for_updates_with_endpoints(
            &format!("{base}/huge"),
            &format!("{base}/api"),
            "0.2.1",
            true,
        )
        .unwrap_err();
        assert!(!err_huge.is_empty());
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
        server.join().unwrap();
    }

    #[test]
    fn check_with_endpoints_falls_back_to_github_api_only_on_404() {
        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_srv = Arc::clone(&api_hits);
        let (base, server) = spawn_http_server(11, move |path| match path {
            "/missing-manifest" => ("404 Not Found", "Not Found".into()),
            "/server-error" => ("500 Internal Server Error", "boom".into()),
            "/api-ok" => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    serde_json::json!({
                        "tag_name": "v0.3.0",
                        "draft": false,
                        "prerelease": false,
                        "published_at": "2026-12-25T09:00:00Z",
                        "html_url": "https://github.com/1gcat/mcp-manager/releases/tag/v0.3.0",
                        "body": "### Downloads\n\n| OS | File |\n\n---\n\n## What's Changed\n- Added check"
                    })
                    .to_string(),
                )
            }
            "/api-draft" => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    serde_json::json!({
                        "tag_name": "v0.4.0",
                        "draft": true,
                        "prerelease": false,
                        "html_url": "https://github.com/1gcat/mcp-manager/releases/tag/v0.4.0",
                        "body": "draft"
                    })
                    .to_string(),
                )
            }
            "/api-prerelease" => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    serde_json::json!({
                        "tag_name": "v0.4.0-rc.1",
                        "draft": false,
                        "prerelease": true,
                        "html_url": "https://github.com/1gcat/mcp-manager/releases/tag/v0.4.0-rc.1",
                        "body": "rc"
                    })
                    .to_string(),
                )
            }
            "/api-null-body" => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    serde_json::json!({
                        "tag_name": "v0.3.1",
                        "draft": false,
                        "prerelease": false,
                        "html_url": "https://github.com/1gcat/mcp-manager/releases/tag/v0.3.1",
                        "body": null
                    })
                    .to_string(),
                )
            }
            "/api-rate-limited" => {
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "403 Forbidden",
                    r#"{"message":"API rate limit exceeded"}"#.into(),
                )
            }
            _ => ("404 Not Found", String::new()),
        });

        // 1. 404 -> fallback succeeds and trims Downloads header.
        let ok = check_for_updates_with_endpoints(
            &format!("{base}/missing-manifest"),
            &format!("{base}/api-ok"),
            "0.2.1",
            true,
        )
        .unwrap();
        match ok {
            UpdateCheckOutcome::Available(info) => {
                assert_eq!(info.version, "0.3.0");
                assert_eq!(info.tag_name, "v0.3.0");
                assert_eq!(info.notes, "## What's Changed\n- Added check");
            }
            UpdateCheckOutcome::UpToDate => panic!("expected Available"),
        }

        // 2. 404 -> draft ignored as UpToDate.
        assert_eq!(
            check_for_updates_with_endpoints(
                &format!("{base}/missing-manifest"),
                &format!("{base}/api-draft"),
                "0.2.1",
                true,
            )
            .unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        // 3. 404 -> prerelease ignored as UpToDate.
        assert_eq!(
            check_for_updates_with_endpoints(
                &format!("{base}/missing-manifest"),
                &format!("{base}/api-prerelease"),
                "0.2.1",
                true,
            )
            .unwrap(),
            UpdateCheckOutcome::UpToDate
        );

        // 4. 404 -> null body tolerated as empty notes.
        let null_body = check_for_updates_with_endpoints(
            &format!("{base}/missing-manifest"),
            &format!("{base}/api-null-body"),
            "0.2.1",
            true,
        )
        .unwrap();
        assert!(matches!(
            null_body,
            UpdateCheckOutcome::Available(info) if info.version == "0.3.1" && info.notes.is_empty()
        ));

        // 5. 404 -> 403 rate limit surfaces status code.
        let err_403 = check_for_updates_with_endpoints(
            &format!("{base}/missing-manifest"),
            &format!("{base}/api-rate-limited"),
            "0.2.1",
            true,
        )
        .unwrap_err();
        assert!(err_403.contains("403"), "err_403={err_403}");
        assert_eq!(api_hits.load(Ordering::SeqCst), 5);

        // 6. 500 -> returns error directly WITHOUT calling fallback API.
        let err_500 = check_for_updates_with_endpoints(
            &format!("{base}/server-error"),
            &format!("{base}/api-ok"),
            "0.2.1",
            true,
        )
        .unwrap_err();
        assert!(err_500.contains("500"), "err_500={err_500}");
        assert_eq!(api_hits.load(Ordering::SeqCst), 5);

        server.join().unwrap();
    }
}
