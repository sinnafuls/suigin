//! The user's list of proxies for session checks. A line can hold a password,
//! so the list and every address from it are secrets.

use crate::secret::SecretString;

pub const MAX_PROXIES: usize = 50;
pub const MAX_PROXY_CHARS: usize = 512;

/// WebShare residential gateway. It answers plain HTTP on port 80.
pub const WEBSHARE_GATEWAY_HOST: &str = "p.webshare.io";
pub const WEBSHARE_GATEWAY_PORT: u16 = 80;
/// Appended to the config username to reach the residential gateway.
pub const WEBSHARE_RESIDENTIAL_SUFFIX: &str = "residential";

/// The country asked for: two letters in lower case, or `us` when none was
/// chosen (the gateway needs a country before the session number).
pub fn webshare_country(chosen: &str) -> String {
    let chosen = chosen.trim();
    if chosen.is_empty() {
        "us".to_owned()
    } else {
        chosen.to_ascii_lowercase()
    }
}

/// The gateway login for a WebShare config username: `<username>residential`.
pub fn webshare_gateway_user(config_username: &str) -> Option<String> {
    let username = config_username.trim();
    let printable = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    (!username.is_empty() && username.len() <= 200 && username.chars().all(printable))
        .then(|| format!("{username}{WEBSHARE_RESIDENTIAL_SUFFIX}"))
}

/// The per-session login: `<username>residential-<country>-<session>`.
pub fn webshare_lease_username(gateway_user: &str, country: &str, session: u64) -> String {
    format!("{gateway_user}-{country}-{session}")
}

/// Whether the config endpoint returned usable credentials. Never quotes them.
pub fn usable_webshare_credentials(username: &str, password: &str) -> bool {
    let no_controls = |text: &str| !text.chars().any(|c| c.is_control());
    let gateway = username.trim();
    let printable = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    !gateway.is_empty()
        && gateway.len() <= 200
        && gateway.chars().all(printable)
        && !password.is_empty()
        && password.len() <= 512
        && no_controls(password)
}

/// The addresses of a list, one per line: `host:port`, or the same after
/// `http://`, `https://` or `socks5://`, with an optional `user:password@`.
/// Empty lines are passed by. The error is the number of the first line that
/// cannot be used, and never quotes it.
pub fn parse_list(list: &str) -> Result<Vec<SecretString>, usize> {
    let mut found = Vec::new();
    for (at, line) in list.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let address = parse(line).filter(|_| found.len() < MAX_PROXIES);
        found.push(address.ok_or(at + 1)?);
    }
    Ok(found)
}

fn parse(line: &str) -> Option<SecretString> {
    if line.len() > MAX_PROXY_CHARS || line.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = line.split_once("://").unwrap_or(("http", line));
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    // A path, a query or a fragment would be read as something else.
    if !matches!(scheme.as_str(), "http" | "https" | "socks5") || rest.contains(['/', '?', '#']) {
        return None;
    }
    let server = rest.rsplit_once('@').map_or(rest, |(_, server)| server);
    let (host, port) = server.rsplit_once(':')?;
    let named = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let host = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(six) => six.parse::<std::net::Ipv6Addr>().is_ok(),
        None => !host.is_empty() && host.chars().all(named),
    };
    let port = port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0);
    (host && port).then(|| SecretString::new(format!("{scheme}://{rest}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_addresses_with_a_port() {
        for (line, address) in [
            ("127.0.0.1:8080", Some("http://127.0.0.1:8080")),
            ("proxy.example:1/", Some("http://proxy.example:1")),
            (
                "SOCKS5://FAKE-USER:FAKE-PASS@[::1]:1080",
                Some("socks5://FAKE-USER:FAKE-PASS@[::1]:1080"),
            ),
            ("https://u:p%40x@host:443", Some("https://u:p%40x@host:443")),
            ("host", None),
            ("host:0", None),
            ("host:65536", None),
            ("host:+80", None),
            (":80", None),
            ("ftp://host:21", None),
            ("socks4://host:1080", None),
            ("http://host:80/path", None),
            ("host:80:user:password", None),
            ("ho st:80", None),
        ] {
            let found = parse(line).map(|a| a.expose().clone());
            assert_eq!(found.as_deref(), address, "{line}");
        }
    }

    #[test]
    fn webshare_names_follow_the_gateway_rules() {
        assert_eq!(
            webshare_gateway_user("qvogitwf").as_deref(),
            Some("qvogitwfresidential")
        );
        assert_eq!(webshare_gateway_user("  ").as_deref(), None);
        assert_eq!(webshare_gateway_user("bad name").as_deref(), None);
        assert_eq!(webshare_gateway_user("bad:name").as_deref(), None);
        let gateway = webshare_gateway_user("qvogitwf").unwrap();
        assert_eq!(
            webshare_lease_username(&gateway, "us", 7),
            "qvogitwfresidential-us-7"
        );
        assert_eq!(webshare_country(""), "us");
        assert_eq!(webshare_country("GB"), "gb");
        assert!(usable_webshare_credentials("qvogitwf", "FAKE-PASS-1"));
        assert!(!usable_webshare_credentials("", "FAKE-PASS-1"));
        assert!(!usable_webshare_credentials("qvogitwf", ""));
        assert!(!usable_webshare_credentials("qvogitwf", "line\nbreak"));
    }

    #[test]
    fn a_list_is_bounded_and_says_only_which_line_is_wrong() {
        let parsed = parse_list("\n a:1 \n\nb:2\n").unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parse_list("a:1\nFAKE-PASS").unwrap_err(), 2);
        let many = "a:1\n".repeat(MAX_PROXIES + 1);
        assert_eq!(parse_list(&many).unwrap_err(), MAX_PROXIES + 1);
        let long = format!("{}:1", "a".repeat(MAX_PROXY_CHARS));
        assert_eq!(parse_list(&long).unwrap_err(), 1);
        assert!(!format!("{parsed:?}").contains("a:1"));
    }
}
