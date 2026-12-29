//! A tiny local CONNECT relay for WebShare residential.
//!
//! WebShare refuses to tunnel to Roblox hostnames when the CONNECT request
//! names the host (`client_connect_forbidden_host`), but accepts the same
//! tunnel when CONNECT names the IP. This relay sits between the HTTP client
//! and the gateway: the client CONNECTs to us with the hostname, we resolve it
//! locally and open the upstream CONNECT to the IP. TLS SNI and the Host header
//! are untouched, so Roblox still sees its hostname and the certificate still
//! validates.
//!
//! It listens on loopback only, with no credentials of its own beyond the one
//! lease it was started for, and stops when dropped. Only Roblox on port 443
//! may be tunnelled, so it cannot be used as an open proxy.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use ram_core::secret::SecretString;

/// How long to wait for the client's CONNECT line and the gateway's answer.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// Roblox's HTTPS port. Nothing else is tunnelled.
const ROBLOX_PORT: u16 = 443;

/// One WebShare lease: the gateway and the per-session login.
pub(crate) struct Lease {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: SecretString,
}

/// A running relay on an ephemeral loopback port.
pub(crate) struct Relay {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Relay {
    /// Starts a relay that forwards Roblox CONNECTs to `lease`'s WebShare gateway.
    pub(crate) async fn start(lease: &Lease) -> std::io::Result<Relay> {
        let gateway = (
            lease.host.clone(),
            lease.port,
            basic_auth(&lease.username, lease.password.expose()),
        );
        listen(gateway, None).await
    }

    /// For tests: a fixed resolved address and any host name accepted.
    #[cfg(test)]
    pub(crate) async fn start_for_test(
        host: &str,
        port: u16,
        username: &str,
        password: &str,
        resolved: IpAddr,
    ) -> std::io::Result<Relay> {
        let gateway = (host.to_owned(), port, basic_auth(username, password));
        listen(gateway, Some(resolved)).await
    }

    /// The proxy URL to hand to the HTTP client. No credentials are in it.
    pub(crate) fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

fn basic_auth(username: &str, password: &str) -> Zeroizing<String> {
    let raw = Zeroizing::new(format!("{username}:{password}"));
    Zeroizing::new(format!("Basic {}", STANDARD.encode(raw.as_bytes())))
}

async fn listen(
    gateway: (String, u16, Zeroizing<String>),
    fixed: Option<IpAddr>,
) -> std::io::Result<Relay> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let (shutdown, mut rx) = oneshot::channel::<()>();
    let gateway = Arc::new(gateway);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut rx => break,
                accepted = listener.accept() => {
                    let Ok((client, _)) = accepted else { break };
                    let gateway = Arc::clone(&gateway);
                    tokio::spawn(async move {
                        let _ = serve(client, &gateway.0, gateway.1, &gateway.2, fixed).await;
                    });
                }
            }
        }
    });
    Ok(Relay {
        port,
        shutdown: Some(shutdown),
    })
}

/// Serves one client connection: reads its CONNECT, opens the upstream CONNECT
/// by IP, and pipes.
async fn serve(
    mut client: TcpStream,
    gateway_host: &str,
    gateway_port: u16,
    auth: &str,
    fixed: Option<IpAddr>,
) -> std::io::Result<()> {
    let head = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_head(&mut client))
        .await
        .ok()
        .and_then(Result::ok);
    let Some(head) = head else {
        let _ = client
            .write_all(b"HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };
    let text = String::from_utf8_lossy(&head);
    let Some((host, port)) =
        parse_connect(&text).filter(|(host, port)| allowed_target(host, *port))
    else {
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };
    let target = match fixed {
        Some(address) => SocketAddr::new(address, port),
        None => tokio::net::lookup_host((host.as_str(), port))
            .await
            .ok()
            .and_then(tunnel_target)
            .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), port)),
    };
    if target.ip().is_unspecified() {
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    let mut upstream = TcpStream::connect((gateway_host, gateway_port)).await?;
    let request = Zeroizing::new(format!(
        "CONNECT {ip}:{port} HTTP/1.1\r\nHost: {ip}:{port}\r\nProxy-Authorization: {auth}\r\nProxy-Connection: Keep-Alive\r\n\r\n",
        ip = target.ip(),
        port = target.port(),
    ));
    upstream.write_all(request.as_bytes()).await?;
    let answer = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_head(&mut upstream))
        .await
        .ok()
        .and_then(Result::ok);
    let Some(answer) = answer else {
        let _ = client
            .write_all(b"HTTP/1.1 504 Gateway Timeout\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };
    if !answer.starts_with(b"HTTP/1.1 200") && !answer.starts_with(b"HTTP/1.0 200") {
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Whether the relay may tunnel this host and port: Roblox over HTTPS only.
pub(crate) fn allowed_target(host: &str, port: u16) -> bool {
    let host = host.trim_end_matches('.');
    port == ROBLOX_PORT
        && (host.eq_ignore_ascii_case("roblox.com")
            || host.to_ascii_lowercase().ends_with(".roblox.com"))
}

/// Reads until the blank line ending an HTTP head, returning the head without
/// the trailing CRLFCRLF.
async fn read_head(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the connection closed before the head was complete",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            buffer.truncate(end);
            return Ok(buffer);
        }
        if buffer.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the HTTP head is implausibly large",
            ));
        }
    }
}

/// The host and port from a `CONNECT host:port HTTP/1.1` line.
pub(crate) fn parse_connect(head: &str) -> Option<(String, u16)> {
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("CONNECT") {
        return None;
    }
    let authority = parts.next()?;
    let (host, port) = authority.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then(|| (host.to_string(), port))
}

/// The IPv4 the relay should hand the gateway for a resolved host.
pub(crate) fn tunnel_target(addresses: impl Iterator<Item = SocketAddr>) -> Option<SocketAddr> {
    addresses.into_iter().find(SocketAddr::is_ipv4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_connect_is_read_and_only_roblox_on_https_is_tunnelled() {
        assert_eq!(
            parse_connect("CONNECT auth.roblox.com:443 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(("auth.roblox.com".to_owned(), 443))
        );
        assert_eq!(parse_connect("GET http://x/ HTTP/1.1"), None);
        assert!(allowed_target("roblox.com", 443));
        assert!(allowed_target("AUTH.roblox.com", 443));
        assert!(!allowed_target("evilroblox.com", 443));
        assert!(!allowed_target("roblox.com", 80));
        assert!(!allowed_target("evil.com", 443));
    }

    #[test]
    fn the_first_ipv4_address_is_chosen() {
        let addresses = [
            "[::1]:443".parse::<SocketAddr>().unwrap(),
            "203.0.113.5:443".parse::<SocketAddr>().unwrap(),
        ];
        assert_eq!(
            tunnel_target(addresses.into_iter()).unwrap().ip(),
            "203.0.113.5".parse::<IpAddr>().unwrap()
        );
    }

    #[tokio::test]
    async fn a_connect_is_forwarded_by_ip_with_gateway_credentials() {
        let gateway = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let gateway_port = gateway.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let seen_gateway = Arc::clone(&seen);
        tokio::spawn(async move {
            let (mut upstream, _) = gateway.accept().await.unwrap();
            let head = read_head(&mut upstream).await.unwrap();
            *seen_gateway.lock().unwrap() = String::from_utf8_lossy(&head).into_owned();
            upstream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut buffer = [0u8; 4];
            upstream.read_exact(&mut buffer).await.unwrap();
            upstream.write_all(&buffer).await.unwrap();
        });
        let relay = Relay::start_for_test(
            "127.0.0.1",
            gateway_port,
            "fakeuser",
            "FAKE-PASS",
            "203.0.113.5".parse().unwrap(),
        )
        .await
        .unwrap();
        let url = relay.url().trim_start_matches("http://").to_owned();
        let mut client = TcpStream::connect(url).await.unwrap();
        client
            .write_all(b"CONNECT auth.roblox.com:443 HTTP/1.1\r\nHost: auth.roblox.com:443\r\n\r\n")
            .await
            .unwrap();
        let answer = read_head(&mut client).await.unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 200"));
        client.write_all(b"ping").await.unwrap();
        let mut buffer = [0u8; 4];
        client.read_exact(&mut buffer).await.unwrap();
        assert_eq!(&buffer, b"ping");
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen.starts_with("CONNECT 203.0.113.5:443 HTTP/1.1\r\n"),
            "{seen}"
        );
        let expected = STANDARD.encode("fakeuser:FAKE-PASS");
        assert!(
            seen.contains(&format!("Proxy-Authorization: Basic {expected}\r\n")),
            "{seen}"
        );
        assert!(!relay.url().contains("FAKE-PASS"));
    }

    #[tokio::test]
    async fn a_non_roblox_connect_is_refused() {
        let relay = Relay::start_for_test(
            "127.0.0.1",
            9,
            "fakeuser",
            "FAKE-PASS",
            "203.0.113.5".parse().unwrap(),
        )
        .await
        .unwrap();
        let url = relay.url().trim_start_matches("http://").to_owned();
        let mut client = TcpStream::connect(url).await.unwrap();
        client
            .write_all(b"CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example\r\n\r\n")
            .await
            .unwrap();
        let answer = read_head(&mut client).await.unwrap();
        assert!(
            answer.starts_with(b"HTTP/1.1 403"),
            "{:?}",
            String::from_utf8_lossy(&answer)
        );
    }
}
