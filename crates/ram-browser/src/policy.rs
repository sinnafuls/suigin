//! Where the windows may go.

use url::{Host, Url};

/// Exact hosts of the other sign-in methods Roblox offers.
const SIGN_IN_HOSTS: [&str; 4] = [
    "accounts.google.com",
    "accounts.youtube.com",
    "appleid.apple.com",
    "idmsa.apple.com",
];

/// An https page on Roblox, or during sign-in on Google or Apple: no user name,
/// no port other than 443.
pub(crate) fn allows_page(url: &str, signing_in: bool) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    // The parser has already lowercased the name and applied IDNA.
    let Some(Host::Domain(host)) = url.host() else {
        return false;
    };
    host == "roblox.com"
        || host.ends_with(".roblox.com")
        || (signing_in && SIGN_IN_HOSTS.contains(&host))
}

/// Roblox's sign-in page, the only one a username and password are typed into.
pub(crate) fn is_login_page(url: &str) -> bool {
    allows_page(url, false)
        && Url::parse(url).is_ok_and(|url| {
            url.host_str() == Some("www.roblox.com") && url.path().eq_ignore_ascii_case("/login")
        })
}

/// The top-level page, or a new window. `about:blank` is what both start as.
pub(crate) fn allows_top_level(url: &str, signing_in: bool) -> bool {
    url == "about:blank" || allows_page(url, signing_in)
}

/// Frames hold third-party widgets such as the security check, so any https
/// host is accepted. Other schemes could start programs.
pub(crate) fn allows_frame(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "https" | "about" | "data" | "blob"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages() {
        // (url, allowed in an account window, allowed during sign-in)
        let table = [
            ("https://roblox.com", true, true),
            ("https://www.roblox.com/home?a=1#b", true, true),
            ("https://WEB.ROBLOX.COM/", true, true),
            ("https://create.roblox.com:443/", true, true),
            ("https://accounts.google.com/o/oauth2", false, true),
            ("https://appleid.apple.com/auth", false, true),
            ("https://google.com/", false, false),
            ("https://evil.accounts.google.com/", false, false),
            ("https://apple.com/", false, false),
            ("https://roblox.com.evil.example/", false, false),
            ("https://evilroblox.com/", false, false),
            ("https://roblox.co/", false, false),
            ("https://roblox.com./", false, false),
            ("https://roblox.com@evil.example/", false, false),
            ("https://evil.example@roblox.com/", false, false),
            ("https://user:pass@www.roblox.com/", false, false),
            ("https://evil.example/?https://roblox.com", false, false),
            ("https://evil.example\\@roblox.com/", false, false),
            ("https://evil.example#.roblox.com", false, false),
            ("https://roblox.com:8443/", false, false),
            ("https://www.roblox.com:80/", false, false),
            // Cyrillic "о", which becomes an xn-- name.
            ("https://r\u{43e}blox.com/", false, false),
            ("https://xn--rblox-jye.com/", false, false),
            // Full-width letters and the ideographic full stop map to ASCII.
            ("https://ｒｏｂｌｏｘ。com/", true, true),
            ("https://127.0.0.1/", false, false),
            ("https://[::1]/", false, false),
            ("http://www.roblox.com/", false, false),
            ("wss://www.roblox.com/", false, false),
            ("roblox://placeId=1", false, false),
            ("roblox-player:1+launchmode:play", false, false),
            ("file:///C:/Windows", false, false),
            ("javascript:alert(1)", false, false),
            ("data:text/html,x", false, false),
            ("blob:https://www.roblox.com/uuid", false, false),
            ("ms-settings:", false, false),
            ("//www.roblox.com/", false, false),
            ("", false, false),
        ];
        for (url, account, sign_in) in table {
            assert_eq!(allows_page(url, false), account, "{url} (account)");
            assert_eq!(allows_page(url, true), sign_in, "{url} (sign-in)");
        }
    }

    #[test]
    fn only_the_login_page_is_filled() {
        for (url, filled) in [
            ("https://www.roblox.com/login", true),
            ("https://www.roblox.com/Login?returnUrl=x#y", true),
            ("https://roblox.com/login", false),
            ("https://web.roblox.com/login", false),
            ("https://www.roblox.com/", false),
            ("https://www.roblox.com/login/help", false),
            ("https://www.roblox.com/upgrades/login", false),
            ("http://www.roblox.com/login", false),
            ("https://www.roblox.com:8443/login", false),
            ("https://www.roblox.com.evil.example/login", false),
            ("https://evil.example/https://www.roblox.com/login", false),
            ("about:blank", false),
        ] {
            assert_eq!(is_login_page(url), filled, "{url}");
        }
    }

    #[test]
    fn blank_and_frames() {
        assert!(allows_top_level("about:blank", false));
        assert!(!allows_top_level("about:srcdoc", false));
        assert!(!allows_page("about:blank", false));
        assert!(allows_frame("https://client-api.arkoselabs.com/fc"));
        assert!(allows_frame("about:srcdoc"));
        for url in [
            "roblox-player:1",
            "roblox:1",
            "http://www.roblox.com/",
            "file:///a",
        ] {
            assert!(!allows_frame(url), "{url}");
        }
    }
}
