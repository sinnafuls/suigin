//! Garbage, floods, look-alike tokens and stopping in the middle of a request.

use super::*;

/// Sends bytes that may be cut off by the server, and returns what came back.
async fn hostile(port: u16, request: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // The server may refuse and close before everything is written.
    let _ = stream.write_all(request).await;
    let _ = stream.shutdown().await;
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    answer
}

#[tokio::test]
async fn garbage_and_oversize_heads_leave_the_server_answering() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let long_header = format!(
        "GET /v1/accounts HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Fill: {}\r\n\r\n",
        rig.port(),
        "a".repeat(40_000)
    );
    let long_path = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(40_000));
    let requests: [&[u8]; 7] = [
        b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03",
        b"\x00\xff\x00\xff\r\n\r\n",
        b"GET /v1/accounts HTTP/9.9\r\n\r\n",
        b"POST /v1/import HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
        b"POST /v1/import HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
        long_header.as_bytes(),
        long_path.as_bytes(),
    ];
    for request in requests {
        let answer = hostile(rig.port(), request).await;
        assert!(!answer.starts_with(b"HTTP/1.1 2"), "{answer:?}");
    }
    assert_eq!(rig.call("GET", "/v1/accounts", "").await.status, 200);
}

#[tokio::test]
async fn tokens_that_only_look_right_are_refused() {
    let rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let token = &rig.token;
    let ask = Ask {
        method: "GET",
        path: "/v1/accounts",
        body: "",
    };
    for header in [
        String::new(),
        format!("Authorization: Bearer {}\r\n", &token[..token.len() - 1]),
        format!("Authorization: Bearer {token}x\r\n"),
        format!("Authorization: Bearer  {token}\r\n"),
        format!("Authorization: Basic {token}\r\n"),
        format!("Authorization: {token}\r\n"),
        "Authorization: Bearer \r\n".to_owned(),
        format!("{}{}", rig.bearer(), rig.bearer()),
    ] {
        let answer = rig.send(&ask, &header).await;
        assert_eq!(answer.status, 401, "{header:?}");
        assert!(!answer.body.contains(token.as_str()));
    }
}

#[tokio::test]
async fn a_flood_of_connections_is_survived() {
    let rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let mut idle = Vec::new();
    for _ in 0..200 {
        idle.push(TcpStream::connect(("127.0.0.1", rig.port())).await.unwrap());
    }
    drop(idle);
    // Slots come back as the server notices the closed connections.
    let answered = async {
        while rig.call_or_dropped().await != 200 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), answered)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_slot_held_by_a_silent_client_comes_back() {
    let limits = Limits {
        max_connections: 1,
        header_timeout: std::time::Duration::from_millis(100),
        ..Limits::default()
    };
    let rig = Rig::with_limits(limits).await;
    rig.settings(&ALL, false).await;
    let mut silent = TcpStream::connect(("127.0.0.1", rig.port())).await.unwrap();
    let mut rest = Vec::new();
    // The server closes it.
    let _ = silent.read_to_end(&mut rest).await;
    let answered = async {
        while rig.call_or_dropped().await != 200 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), answered)
        .await
        .unwrap();
}

/// The paused clock jumps over the drain period.
#[tokio::test(start_paused = true)]
async fn stopping_does_not_wait_for_a_half_sent_request() {
    let mut rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let mut stuck = TcpStream::connect(("127.0.0.1", rig.port())).await.unwrap();
    let head = format!(
        "POST /v1/import HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}Content-Length: 100\r\n\r\n{{",
        rig.port(),
        rig.bearer()
    );
    stuck.write_all(head.as_bytes()).await.unwrap();
    let server = rig.server.take().unwrap();
    let port = server.address().port();

    tokio::time::timeout(std::time::Duration::from_secs(60), server.stop())
        .await
        .unwrap();

    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);
}

impl Rig {
    /// The status of one request, or 0 when the connection was dropped.
    async fn call_or_dropped(&self) -> u16 {
        let request = format!(
            "GET /v1/accounts HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}\r\n",
            self.port(),
            self.bearer()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", self.port()))
            .await
            .unwrap();
        // The write side stays open: a client that half-closes is not answered.
        let _ = stream.write_all(request.as_bytes()).await;
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer).await;
        let status = std::str::from_utf8(&answer).ok();
        status
            .and_then(|text| text.split(' ').nth(1)?.parse().ok())
            .unwrap_or(0)
    }
}
