use super::cli;
use crate::{config::AppConfig, models::*};
use chrono::{DateTime, Utc};
use futures::future::join_all;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

const CLI_USAGE_TIMEOUT: Duration = Duration::from_secs(15);
const AGY_USAGE_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn check_all_usage(settings: &AppConfig) -> Vec<ProviderUsage> {
    let proxy_env = crate::proxy::proxy_env_for_config(settings);
    let enabled: Vec<_> = ProviderKind::ALL
        .into_iter()
        .filter(|provider| settings.providers.get(provider).is_some_and(|c| c.enabled))
        .collect();

    join_all(enabled.into_iter().map(|provider| {
        let proxy_env = proxy_env.clone();
        async move { check_provider_usage(provider, settings, &proxy_env).await }
    }))
    .await
}

pub async fn check_single_usage(provider: ProviderKind, settings: &AppConfig) -> ProviderUsage {
    let proxy_env = crate::proxy::proxy_env_for_config(settings);
    check_provider_usage(provider, settings, &proxy_env).await
}

async fn check_provider_usage(
    provider: ProviderKind,
    settings: &AppConfig,
    proxy_env: &[(String, String)],
) -> ProviderUsage {
    let checked_at = Utc::now();
    let Some(config) = settings.providers.get(&provider) else {
        return usage_with_status(provider, ProviderUsageStatus::Unavailable, None, checked_at);
    };
    let binary = match which::which_in(
        &config.binary,
        Some(cli::execution_path()),
        &settings.default_workspace,
    ) {
        Ok(path) => path,
        Err(error) => {
            return usage_with_status(
                provider,
                ProviderUsageStatus::Unavailable,
                Some(error.to_string()),
                checked_at,
            );
        }
    };

    match provider {
        ProviderKind::Gemini => query_agy_usage(&binary, proxy_env, checked_at).await,
        ProviderKind::Codex => query_codex_usage(&binary, proxy_env, checked_at).await,
        ProviderKind::Claude => query_claude_usage(&binary, proxy_env, checked_at).await,
    }
}

fn usage_with_status(
    provider: ProviderKind,
    status: ProviderUsageStatus,
    note: Option<String>,
    checked_at: DateTime<Utc>,
) -> ProviderUsage {
    ProviderUsage {
        provider,
        status,
        plan: None,
        groups: Vec::new(),
        credits: None,
        note,
        checked_at,
    }
}

fn valid_reset_rfc3339(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    let parsed = DateTime::parse_from_rfc3339(text).ok()?;
    (parsed.timestamp() > 86_400).then(|| parsed.with_timezone(&Utc).to_rfc3339())
}

fn valid_reset_unix(ts: Option<i64>) -> Option<String> {
    let ts = ts?;
    if ts <= 86_400 {
        return None;
    }
    DateTime::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())
}

fn parse_json_from_output(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    for line in trimmed.lines().rev() {
        let line = line.trim();
        if line.starts_with('{') {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                return Some(value);
            }
        }
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    (start < end)
        .then(|| serde_json::from_str::<Value>(&trimmed[start..=end]).ok())
        .flatten()
}

fn window_order_key(label: &str) -> (u8, String) {
    let lower = label.to_ascii_lowercase();
    let rank = if lower.ends_with('m') {
        0
    } else if lower == "5h" || lower.ends_with('h') {
        1
    } else if lower == "7d" || lower == "weekly" {
        2
    } else if lower.starts_with("7d ") {
        3
    } else {
        4
    };
    (rank, lower)
}

async fn query_agy_usage(
    binary: &Path,
    proxy_env: &[(String, String)],
    checked_at: DateTime<Utc>,
) -> ProviderUsage {
    query_agy_usage_with_timeout(binary, proxy_env, checked_at, AGY_USAGE_TIMEOUT).await
}

async fn query_agy_usage_with_timeout(
    binary: &Path,
    proxy_env: &[(String, String)],
    checked_at: DateTime<Utc>,
    query_timeout: Duration,
) -> ProviderUsage {
    let output = timeout(
        query_timeout,
        Command::new(binary)
            .args(["usage", "--json"])
            .env("PATH", cli::execution_path())
            .envs(proxy_env.iter().cloned())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;

    let output = match output {
        Ok(Ok(out)) => out,
        Ok(Err(error)) => {
            return usage_with_status(
                ProviderKind::Gemini,
                ProviderUsageStatus::Error,
                Some(error.to_string()),
                checked_at,
            );
        }
        Err(_) => {
            return usage_with_status(
                ProviderKind::Gemini,
                ProviderUsageStatus::Error,
                Some("Query timed out".into()),
                checked_at,
            );
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let combined = format!("{stderr}\n{stdout}");
        let lower = combined.to_ascii_lowercase();
        let status = if lower.contains("not logged in")
            || lower.contains("unauthorized")
            || lower.contains("sign in")
            || lower.contains("unauthenticated")
        {
            ProviderUsageStatus::NotLoggedIn
        } else {
            ProviderUsageStatus::Error
        };
        let detail = stderr
            .trim()
            .lines()
            .next()
            .or_else(|| stdout.trim().lines().next())
            .map(str::to_owned);
        return usage_with_status(ProviderKind::Gemini, status, detail, checked_at);
    }

    let Some(value) = parse_json_from_output(&stdout) else {
        return usage_with_status(
            ProviderKind::Gemini,
            ProviderUsageStatus::Error,
            Some("Unable to parse agy usage JSON".into()),
            checked_at,
        );
    };

    parse_agy_usage_json(&value, checked_at)
}

pub(crate) fn parse_agy_usage_json(value: &Value, checked_at: DateTime<Utc>) -> ProviderUsage {
    let groups_raw = value["command"]["data"]["groups"]
        .as_array()
        .or_else(|| value["groups"].as_array());
    let Some(groups_raw) = groups_raw else {
        return usage_with_status(
            ProviderKind::Gemini,
            ProviderUsageStatus::Error,
            Some("Missing usage groups in response".into()),
            checked_at,
        );
    };

    let mut groups = Vec::new();
    for group in groups_raw {
        let name = group["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(buckets_raw) = group["buckets"].as_array() else {
            continue;
        };
        let mut buckets = Vec::new();
        for bucket in buckets_raw {
            let Some(fraction) = bucket["remaining_fraction"].as_f64() else {
                continue;
            };
            let raw_window = bucket["window"]
                .as_str()
                .or_else(|| bucket["name"].as_str())
                .or_else(|| bucket["id"].as_str())
                .unwrap_or("quota");
            let label = match raw_window.to_ascii_lowercase().as_str() {
                "5h" | "five_hour" => "5h".to_owned(),
                "weekly" | "7d" | "seven_day" => "7d".to_owned(),
                other => other.to_owned(),
            };
            buckets.push(UsageBucket {
                label,
                remaining_percent: (fraction * 100.0).clamp(0.0, 100.0),
                reset_at: valid_reset_rfc3339(bucket["reset_time"].as_str()),
            });
        }
        buckets.sort_by_key(|b| window_order_key(&b.label));
        if !buckets.is_empty() {
            groups.push(UsageGroup { name, buckets });
        }
    }

    ProviderUsage {
        provider: ProviderKind::Gemini,
        status: if groups.is_empty() {
            ProviderUsageStatus::Unavailable
        } else {
            ProviderUsageStatus::Ok
        },
        plan: None,
        groups,
        credits: None,
        note: None,
        checked_at,
    }
}

async fn query_codex_usage(
    binary: &Path,
    proxy_env: &[(String, String)],
    checked_at: DateTime<Utc>,
) -> ProviderUsage {
    let run = async {
        let mut child = Command::new(binary)
            .arg("app-server")
            .env("PATH", cli::execution_path())
            .envs(proxy_env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing stdout"))?;
        let mut lines = BufReader::new(stdout).lines();

        let init = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "agentdance",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }
        });
        stdin.write_all(format!("{init}\n").as_bytes()).await?;
        stdin.flush().await?;

        let mut initialized = false;
        while let Some(line) = lines.next_line().await? {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg["id"].as_i64() == Some(1) {
                if let Some(err) = msg.get("error") {
                    let _ = child.kill().await;
                    anyhow::bail!(
                        "{}",
                        err["message"]
                            .as_str()
                            .unwrap_or("codex app-server init failed")
                    );
                }
                initialized = true;
                break;
            }
        }
        if !initialized {
            let _ = child.kill().await;
            anyhow::bail!("codex app-server closed before initialize");
        }

        stdin
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"initialized\"}\n")
            .await?;
        stdin
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"account/rateLimits/read\",\"params\":{}}\n",
            )
            .await?;
        stdin.flush().await?;

        let mut response: Option<Value> = None;
        while let Some(line) = lines.next_line().await? {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg["id"].as_i64() == Some(2) {
                response = Some(msg);
                break;
            }
        }
        let _ = child.kill().await;
        response.ok_or_else(|| anyhow::anyhow!("codex app-server returned no rateLimits response"))
    };

    match timeout(CLI_USAGE_TIMEOUT, run).await {
        Ok(Ok(msg)) => parse_codex_rate_limits_json(&msg, checked_at),
        Ok(Err(error)) => {
            let detail = error.to_string();
            let lower = detail.to_ascii_lowercase();
            let status = if lower.contains("not logged in")
                || lower.contains("unauthorized")
                || lower.contains("authentication")
            {
                ProviderUsageStatus::NotLoggedIn
            } else {
                ProviderUsageStatus::Error
            };
            usage_with_status(ProviderKind::Codex, status, Some(detail), checked_at)
        }
        Err(_) => usage_with_status(
            ProviderKind::Codex,
            ProviderUsageStatus::Error,
            Some("Query timed out".into()),
            checked_at,
        ),
    }
}

fn format_codex_window_label(window_mins: Option<i64>, fallback: &str) -> String {
    let Some(mins) = window_mins.filter(|&m| m > 0) else {
        return fallback.to_owned();
    };
    if mins < 60 {
        format!("{mins}m")
    } else if mins < 1440 {
        format!("{}h", (mins + 30) / 60)
    } else {
        format!("{}d", (mins + 720) / 1440)
    }
}

fn parse_codex_window(window: &Value, fallback_label: &str) -> Option<(i64, UsageBucket)> {
    let obj = window.as_object()?;
    let used = obj.get("usedPercent")?.as_f64()?;
    let mins = obj.get("windowDurationMins").and_then(Value::as_i64);
    let label = format_codex_window_label(mins, fallback_label);
    let reset_at = valid_reset_unix(obj.get("resetsAt").and_then(Value::as_i64));
    Some((
        mins.unwrap_or(i64::MAX),
        UsageBucket {
            label,
            remaining_percent: (100.0 - used).clamp(0.0, 100.0),
            reset_at,
        },
    ))
}

fn parse_codex_credits(credits: &Value) -> Option<UsageCredits> {
    let obj = credits.as_object()?;
    if obj.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some(UsageCredits {
            unlimited: true,
            balance: None,
            label: Some("Unlimited".into()),
        });
    }
    if obj.get("hasCredits").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let balance = obj.get("balance").and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    });
    Some(UsageCredits {
        unlimited: false,
        balance,
        label: None,
    })
}

pub(crate) fn parse_codex_rate_limits_json(msg: &Value, checked_at: DateTime<Utc>) -> ProviderUsage {
    if let Some(err) = msg.get("error") {
        let text = err["message"]
            .as_str()
            .unwrap_or("Codex rate limits unavailable")
            .to_owned();
        let lower = text.to_ascii_lowercase();
        let status = if lower.contains("not logged in")
            || lower.contains("unauthorized")
            || lower.contains("sign in")
            || lower.contains("auth")
        {
            ProviderUsageStatus::NotLoggedIn
        } else {
            ProviderUsageStatus::Error
        };
        return usage_with_status(ProviderKind::Codex, status, Some(text), checked_at);
    }

    let result = msg.get("result").unwrap_or(msg);
    let primary_rl = &result["rateLimits"];
    let plan = primary_rl["planType"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let credits = parse_codex_credits(&primary_rl["credits"]);

    let mut limit_entries: Vec<(Option<String>, &Value)> = Vec::new();
    if let Some(by_id) = result["rateLimitsByLimitId"].as_object() {
        if by_id.len() > 1 {
            for (id, entry) in by_id {
                let name = entry["limitName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| Some(id.clone()));
                limit_entries.push((name, entry));
            }
            limit_entries.sort_by(|a, b| a.0.cmp(&b.0));
        } else if let Some((_, entry)) = by_id.iter().next() {
            limit_entries.push((None, entry));
        }
    }
    if limit_entries.is_empty() && primary_rl.is_object() {
        limit_entries.push((None, primary_rl));
    }

    let mut groups = Vec::new();
    for (name, entry) in limit_entries {
        let mut timed = Vec::new();
        if let Some(bucket) = parse_codex_window(&entry["primary"], "primary") {
            timed.push(bucket);
        }
        if let Some(bucket) = parse_codex_window(&entry["secondary"], "secondary") {
            timed.push(bucket);
        }
        timed.sort_by_key(|(mins, _)| *mins);
        let buckets: Vec<_> = timed.into_iter().map(|(_, bucket)| bucket).collect();
        if !buckets.is_empty() {
            groups.push(UsageGroup { name, buckets });
        }
    }

    ProviderUsage {
        provider: ProviderKind::Codex,
        status: if groups.is_empty() && credits.is_none() {
            ProviderUsageStatus::Unavailable
        } else {
            ProviderUsageStatus::Ok
        },
        plan,
        groups,
        credits,
        note: None,
        checked_at,
    }
}

async fn query_claude_usage(
    binary: &Path,
    proxy_env: &[(String, String)],
    checked_at: DateTime<Utc>,
) -> ProviderUsage {
    let auth_out = timeout(
        Duration::from_secs(5),
        Command::new(binary)
            .args(["auth", "status"])
            .env("PATH", cli::execution_path())
            .envs(proxy_env.iter().cloned())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;

    let mut plan_hint: Option<String> = None;
    let mut auth_method = String::new();
    if let Ok(Ok(out)) = auth_out {
        let stdout = String::from_utf8_lossy(&out.stdout);
        if let Some(status_json) = parse_json_from_output(&stdout) {
            let logged_in = status_json["loggedIn"].as_bool().unwrap_or(false);
            auth_method = status_json["authMethod"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            plan_hint = status_json["subscriptionType"]
                .as_str()
                .or_else(|| status_json["plan"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if !logged_in {
                return usage_with_status(
                    ProviderKind::Claude,
                    ProviderUsageStatus::NotLoggedIn,
                    None,
                    checked_at,
                );
            }
        }
    }

    let Some((token, cred_plan)) = read_claude_oauth_credentials().await else {
        let note = if auth_method.contains("api") {
            Some("API key mode".into())
        } else {
            None
        };
        let status = if auth_method.contains("api") {
            ProviderUsageStatus::Unavailable
        } else {
            ProviderUsageStatus::NotLoggedIn
        };
        return usage_with_status(ProviderKind::Claude, status, note, checked_at);
    };
    let plan = plan_hint.or(cred_plan);

    let curl = timeout(
        CLI_USAGE_TIMEOUT,
        Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "12",
                "-H",
                &format!("Authorization: Bearer {token}"),
                "-H",
                "anthropic-beta: oauth-2025-04-20",
                "-H",
                "Accept: application/json",
                "https://api.anthropic.com/api/oauth/usage",
            ])
            .env("PATH", cli::execution_path())
            .envs(proxy_env.iter().cloned())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;

    let out = match curl {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return usage_with_status(
                ProviderKind::Claude,
                ProviderUsageStatus::Error,
                (!err.is_empty()).then_some(err),
                checked_at,
            );
        }
        Ok(Err(error)) => {
            return usage_with_status(
                ProviderKind::Claude,
                ProviderUsageStatus::Error,
                Some(error.to_string()),
                checked_at,
            );
        }
        Err(_) => {
            return usage_with_status(
                ProviderKind::Claude,
                ProviderUsageStatus::Error,
                Some("Query timed out".into()),
                checked_at,
            );
        }
    };

    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(value) = parse_json_from_output(&stdout) else {
        return usage_with_status(
            ProviderKind::Claude,
            ProviderUsageStatus::Error,
            Some("Unable to parse Claude usage JSON".into()),
            checked_at,
        );
    };
    parse_claude_usage_json(&value, plan, checked_at)
}

async fn read_claude_oauth_credentials() -> Option<(String, Option<String>)> {
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".claude").join(".credentials.json");
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Some(parsed) = extract_claude_oauth_token(&raw) {
                return Some(parsed);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let out = timeout(
            Duration::from_secs(3),
            Command::new("security")
                .args([
                    "find-generic-password",
                    "-s",
                    "Claude Code-credentials",
                    "-w",
                ])
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await;
        if let Ok(Ok(out)) = out {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                if let Some(parsed) = extract_claude_oauth_token(raw.trim()) {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

fn extract_claude_oauth_token(raw: &str) -> Option<(String, Option<String>)> {
    let value = serde_json::from_str::<Value>(raw).ok()?;
    let oauth = value.get("claudeAiOauth").unwrap_or(&value);
    let token = oauth["accessToken"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let plan = oauth["subscriptionType"]
        .as_str()
        .or_else(|| oauth["rateLimitTier"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((token, plan))
}

pub(crate) fn parse_claude_usage_json(
    value: &Value,
    plan: Option<String>,
    checked_at: DateTime<Utc>,
) -> ProviderUsage {
    if let Some(err) = value.get("error") {
        let msg = err["message"]
            .as_str()
            .or_else(|| err.as_str())
            .unwrap_or("Claude usage error")
            .to_owned();
        let lower = msg.to_ascii_lowercase();
        let status = if lower.contains("unauthorized")
            || lower.contains("expired")
            || lower.contains("authentication")
            || lower.contains("invalid_grant")
        {
            ProviderUsageStatus::NotLoggedIn
        } else {
            ProviderUsageStatus::Error
        };
        return usage_with_status(ProviderKind::Claude, status, Some(msg), checked_at);
    }

    let mut buckets = Vec::new();
    for (key, label) in [
        ("five_hour", "5h"),
        ("seven_day", "7d"),
        ("seven_day_sonnet", "7d Sonnet"),
        ("seven_day_opus", "7d Opus"),
    ] {
        if let Some(obj) = value.get(key).and_then(Value::as_object) {
            if let Some(used) = obj.get("utilization").and_then(Value::as_f64) {
                buckets.push(UsageBucket {
                    label: label.to_owned(),
                    remaining_percent: (100.0 - used).clamp(0.0, 100.0),
                    reset_at: valid_reset_rfc3339(
                        obj.get("resets_at").and_then(Value::as_str),
                    ),
                });
            }
        }
    }

    let credits = value
        .get("extra_usage")
        .and_then(Value::as_object)
        .filter(|extra| extra.get("is_enabled").and_then(Value::as_bool) == Some(true))
        .map(|extra| {
            let used = extra.get("used_credits").and_then(Value::as_f64);
            let limit = extra.get("monthly_limit").and_then(Value::as_f64);
            let label = match (used, limit) {
                (Some(u), Some(l)) if l > 0.0 => Some(format!("${:.2} / ${:.0}", u / 100.0, l / 100.0)),
                (Some(u), _) => Some(format!("${:.2} extra", u / 100.0)),
                _ => Some("Extra usage on".into()),
            };
            UsageCredits {
                unlimited: false,
                balance: None,
                label,
            }
        });

    let groups = if buckets.is_empty() {
        Vec::new()
    } else {
        vec![UsageGroup {
            name: None,
            buckets,
        }]
    };

    ProviderUsage {
        provider: ProviderKind::Claude,
        status: if groups.is_empty() && credits.is_none() {
            ProviderUsageStatus::Unavailable
        } else {
            ProviderUsageStatus::Ok
        },
        plan,
        groups,
        credits,
        note: None,
        checked_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_agy_usage_json_and_orders_5h_before_7d() {
        let raw = serde_json::json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.6912, "reset_time": "2026-12-08T06:14:43Z"},
                                {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9368, "reset_time": "2026-12-03T06:05:39Z"}
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "3p-5h", "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        });
        let parsed = parse_agy_usage_json(&raw, Utc::now());
        assert_eq!(parsed.status, ProviderUsageStatus::Ok);
        assert_eq!(parsed.groups.len(), 2);
        assert_eq!(parsed.groups[0].name.as_deref(), Some("Gemini Models"));
        assert_eq!(parsed.groups[0].buckets[0].label, "5h");
        assert!((parsed.groups[0].buckets[0].remaining_percent - 93.68).abs() < 0.01);
        assert!(parsed.groups[0].buckets[0].reset_at.is_some());
        assert_eq!(parsed.groups[0].buckets[1].label, "7d");
        assert!(parsed.groups[1].buckets[0].reset_at.is_none());
    }

    #[test]
    fn parses_codex_rate_limits_with_primary_secondary_and_credits() {
        let raw = serde_json::json!({
            "id": 2,
            "result": {
                "rateLimits": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 14, "windowDurationMins": 10080, "resetsAt": 1796795280 },
                    "secondary": { "usedPercent": 22, "windowDurationMins": 300, "resetsAt": 1796280000 },
                    "credits": { "hasCredits": true, "unlimited": false, "balance": "56526.96" },
                    "planType": "prolite"
                }
            }
        });
        let parsed = parse_codex_rate_limits_json(&raw, Utc::now());
        assert_eq!(parsed.status, ProviderUsageStatus::Ok);
        assert_eq!(parsed.plan.as_deref(), Some("prolite"));
        assert_eq!(parsed.groups.len(), 1);
        assert_eq!(parsed.groups[0].buckets[0].label, "5h");
        assert!((parsed.groups[0].buckets[0].remaining_percent - 78.0).abs() < 0.01);
        assert_eq!(parsed.groups[0].buckets[1].label, "7d");
        assert!((parsed.groups[0].buckets[1].remaining_percent - 86.0).abs() < 0.01);
        assert!((parsed.credits.unwrap().balance.unwrap() - 56526.96).abs() < 0.01);
    }

    #[test]
    fn parses_claude_oauth_usage_json() {
        let raw = serde_json::json!({
            "five_hour": { "utilization": 18.5, "resets_at": "2026-12-03T07:00:00Z" },
            "seven_day": { "utilization": 42.0, "resets_at": "2026-12-08T00:00:00Z" },
            "seven_day_sonnet": { "utilization": 10.0, "resets_at": "2026-12-08T00:00:00Z" },
            "extra_usage": { "is_enabled": true, "used_credits": 1240, "monthly_limit": 5000 }
        });
        let parsed = parse_claude_usage_json(&raw, Some("max".into()), Utc::now());
        assert_eq!(parsed.status, ProviderUsageStatus::Ok);
        assert_eq!(parsed.plan.as_deref(), Some("max"));
        assert_eq!(parsed.groups[0].buckets.len(), 3);
        assert_eq!(parsed.groups[0].buckets[0].label, "5h");
        assert!((parsed.groups[0].buckets[0].remaining_percent - 81.5).abs() < 0.01);
        assert_eq!(
            parsed.credits.unwrap().label.as_deref(),
            Some("$12.40 / $50")
        );
    }

    #[test]
    fn agy_usage_timeout_covers_real_cli_cold_start_latency() {
        // Real `agy usage --json` consistently takes ~12-14s due to sidecar startup;
        // guard against regressing back to an overly short timeout (like the old 8s).
        assert!(AGY_USAGE_TIMEOUT >= Duration::from_secs(25));
        assert!(CLI_USAGE_TIMEOUT >= Duration::from_secs(12));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn query_agy_usage_handles_slow_startup_and_reports_timeout_when_exceeded() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-agy");
        std::fs::write(
            &script,
            r#"#!/bin/sh
sleep 0.2
printf '%s\n' '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.95,"reset_time":"2026-12-15T11:22:06Z"}]}]}}}'
"#,
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        // Reproduce the failure mode: timeout shorter than startup latency returns Query timed out.
        let timed_out = query_agy_usage_with_timeout(
            &script,
            &[],
            Utc::now(),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(timed_out.status, ProviderUsageStatus::Error);
        assert_eq!(timed_out.note.as_deref(), Some("Query timed out"));

        // With sufficient timeout, slow CLI startup succeeds and parses usage groups.
        let ok = query_agy_usage_with_timeout(&script, &[], Utc::now(), Duration::from_secs(3))
            .await;
        assert_eq!(ok.status, ProviderUsageStatus::Ok);
        assert_eq!(ok.groups.len(), 1);
        assert_eq!(ok.groups[0].buckets[0].label, "5h");
        assert!((ok.groups[0].buckets[0].remaining_percent - 95.0).abs() < 0.01);
    }
}
