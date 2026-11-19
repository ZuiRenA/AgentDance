//! Child-process proxy configuration; never mutates the application's environment.
use crate::config::AppConfig;

pub fn parse_scutil_proxy(output: &str) -> Vec<(String, String)> {
    let mut fields = std::collections::HashMap::new();
    let mut exceptions = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    let mut in_exceptions = false;
    for line in output.lines() {
        let line = line.trim();
        if line.starts_with("ExceptionsList") {
            in_exceptions = true;
            continue;
        }
        if line == "}" {
            in_exceptions = false;
        }
        if let Some((key, value)) = line.split_once(" : ") {
            if in_exceptions && key.parse::<usize>().is_ok() {
                if value != "<local>" && !exceptions.iter().any(|item| item == value) {
                    exceptions.push(value.to_owned());
                }
            } else {
                fields.insert(key, value);
            }
        }
    }
    let mut env = Vec::new();
    for (prefix, variable, scheme) in [
        ("HTTP", "HTTP_PROXY", "http"),
        ("HTTPS", "HTTPS_PROXY", "http"),
        ("SOCKS", "ALL_PROXY", "socks5h"),
    ] {
        if prefix == "SOCKS"
            && ["HTTPEnable", "HTTPSEnable"]
                .iter()
                .any(|key| fields.get(key) == Some(&"1"))
        {
            continue;
        }
        if fields.get(format!("{prefix}Enable").as_str()) != Some(&"1") {
            continue;
        }
        if let (Some(host), Some(port)) = (
            fields.get(format!("{prefix}Proxy").as_str()),
            fields.get(format!("{prefix}Port").as_str()),
        ) {
            if !host.is_empty() && port.parse::<u16>().is_ok_and(|port| port > 0) {
                let host = if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    (*host).to_owned()
                };
                pair(&mut env, variable, &format!("{scheme}://{host}:{port}"));
            }
        }
    }
    if !env.is_empty() {
        pair(&mut env, "NO_PROXY", &exceptions.join(","));
    }
    env
}

fn pair(env: &mut Vec<(String, String)>, key: &str, value: &str) {
    env.push((key.to_owned(), value.to_owned()));
    env.push((key.to_ascii_lowercase(), value.to_owned()));
}

pub fn proxy_env_for_config(config: &AppConfig) -> Vec<(String, String)> {
    if let Some(url) = config
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut env = Vec::new();
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            pair(&mut env, key, url);
        }
        pair(&mut env, "NO_PROXY", "localhost,127.0.0.1");
        return env;
    }
    // Existing environment proxies retain precedence, including lowercase variants.
    #[cfg(target_os = "macos")]
    if ![
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        if let Ok(output) = std::process::Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
        {
            if output.status.success() {
                return parse_scutil_proxy(&String::from_utf8_lossy(&output.stdout))
                    .into_iter()
                    .filter(|(key, _)| std::env::var_os(key).is_none())
                    .collect();
            }
        }
    }
    Vec::new()
}
