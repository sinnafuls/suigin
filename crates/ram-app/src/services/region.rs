//! Naming the place an IP address is in, with the lookup service the user
//! entered. Only the address is sent: no cookie, no account, no `User-Agent`.

use std::net::IpAddr;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{StatusCode, Url};
use serde_json::{Map, Value};

use super::completion::public;

const TIME_LIMIT: Duration = Duration::from_secs(10);
const LARGEST_REPLY: usize = 16 * 1024;
/// Characters of a place as shown.
const LONGEST_PLACE: usize = 64;

/// The fields of one reply.
pub(crate) type Place = Map<String, Value>;

#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    Found(Place),
    /// Not looked up, or the service had nothing usable.
    Unknown,
    /// The service asked for fewer requests.
    Limited,
}

#[derive(Clone, Default)]
pub(crate) struct Lookup {
    /// Requests go here instead, after every check has passed.
    #[cfg(test)]
    pub test_origin: Option<Url>,
}

impl Lookup {
    /// `address` has `<ip>` where the address goes. Nothing is sent for one
    /// that is not on the internet, or to a service that is not `https`.
    pub async fn place(&self, address: &str, ip: IpAddr) -> Answer {
        if !public(ip) || !ram_core::settings::RegionSettings::usable_address(address) {
            return Answer::Unknown;
        }
        let Ok(url) = Url::parse(&address.replace("<ip>", &ip.to_string())) else {
            return Answer::Unknown;
        };
        let https_only = true;
        #[cfg(test)]
        let (url, https_only) = match &self.test_origin {
            Some(origin) => {
                let mut there = origin.clone();
                there.set_path(url.path());
                there.set_query(url.query());
                (there, false)
            }
            None => (url, https_only),
        };
        let Ok(http) = reqwest::Client::builder()
            .https_only(https_only)
            .redirect(Policy::none())
            .timeout(TIME_LIMIT)
            .build()
        else {
            return Answer::Unknown;
        };
        // Errors quote the address, so none is kept.
        let Ok(mut reply) = http.get(url).send().await else {
            return Answer::Unknown;
        };
        if reply.status() == StatusCode::TOO_MANY_REQUESTS {
            return Answer::Limited;
        }
        if !reply.status().is_success() {
            return Answer::Unknown;
        }
        let mut body = Vec::new();
        loop {
            match reply.chunk().await {
                Ok(Some(part)) if body.len() + part.len() <= LARGEST_REPLY => {
                    body.extend_from_slice(&part);
                }
                Ok(None) => break,
                _ => return Answer::Unknown,
            }
        }
        match serde_json::from_slice(&body) {
            Ok(place) => Answer::Found(place),
            Err(_) => Answer::Unknown,
        }
    }
}

/// `format` with each `<name>` replaced by that field of the reply, `?` for one
/// it lacks. `Unknown` when it has none of them.
pub(crate) fn words(format: &str, place: &Place) -> String {
    let mut out = String::new();
    let mut found = false;
    let mut rest = format;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>').map(|at| open + at) else {
            break;
        };
        out.push_str(&rest[..open]);
        let value = match place.get(&rest[open + 1..close]) {
            Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        };
        found |= value.is_some();
        out.push_str(value.as_deref().unwrap_or("?"));
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    if !found {
        return "Unknown".to_owned();
    }
    out.chars()
        .filter(|c| !c.is_control())
        .take(LONGEST_PLACE)
        .collect()
}

#[cfg(test)]
#[path = "region_tests.rs"]
mod tests;
