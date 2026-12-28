//! Messages between the app and the helper: a four byte little-endian length,
//! then JSON. The message buffers made here are wiped.

use std::io::{self, Read, Write};

use ram_core::SecretString;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tokio::io::{AsyncRead, AsyncReadExt};
use zeroize::Zeroizing;

pub(crate) const MAX_MESSAGE: usize = 64 * 1024;

fn expose<S: Serializer>(value: &SecretString, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(value.expose())
}

fn wrap<'de, D: Deserializer<'de>>(input: D) -> Result<SecretString, D::Error> {
    String::deserialize(input).map(SecretString::new)
}

/// The one request a helper serves. Closing its stdin closes the window.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub profile: String,
    pub task: Task,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Task {
    SignIn {
        /// Typed into the sign-in page. Nothing is ever submitted.
        fill: Option<Fill>,
    },
    Browse {
        #[serde(serialize_with = "expose", deserialize_with = "wrap")]
        cookie: SecretString,
        url: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Fill {
    pub username: String,
    #[serde(serialize_with = "expose", deserialize_with = "wrap")]
    pub password: SecretString,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Reply {
    /// Sent every couple of seconds so a hung helper is noticed.
    Alive,
    /// The window is open and loading its first page.
    Ready,
    /// The sign-in fields were not found, so the user has to type.
    Unfilled,
    SignedIn {
        #[serde(serialize_with = "expose", deserialize_with = "wrap")]
        cookie: SecretString,
    },
    /// The window was closed.
    Closed,
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Failure {
    RuntimeMissing,
    RuntimeTooOld,
    ProfileInUse,
    Profile,
    Window(i32),
    BrowserCrashed,
    BadRequest,
}

// The text of a serde error can quote the input, so it is dropped everywhere.
pub(crate) fn encode<T: Serialize>(message: &T) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    // Large enough that the vector never moves and leaves a copy behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_MESSAGE + 4));
    bytes.extend_from_slice(&[0; 4]);
    serde_json::to_writer(Limit(&mut bytes), message).map_err(|_| "message too large")?;
    let length = u32::try_from(bytes.len() - 4).map_err(|_| "message too large")?;
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    Ok(bytes)
}

struct Limit<'a>(&'a mut Vec<u8>);

impl Write for Limit<'_> {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if self.0.len() + part.len() > MAX_MESSAGE + 4 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0.extend_from_slice(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// The pipe ended, between messages or inside one.
    Ended,
    Invalid(&'static str),
}

/// Checked before anything is allocated.
fn body_length(header: [u8; 4]) -> Result<usize, ReadError> {
    match u32::from_le_bytes(header) as usize {
        0 => Err(ReadError::Invalid("empty message")),
        length if length > MAX_MESSAGE => Err(ReadError::Invalid("message too large")),
        length => Ok(length),
    }
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, ReadError> {
    serde_json::from_slice(body).map_err(|_| ReadError::Invalid("unreadable message"))
}

pub(crate) fn read<T: DeserializeOwned>(input: &mut impl Read) -> Result<T, ReadError> {
    let mut header = [0; 4];
    input
        .read_exact(&mut header)
        .map_err(|_| ReadError::Ended)?;
    let mut body = Zeroizing::new(vec![0; body_length(header)?]);
    input.read_exact(&mut body).map_err(|_| ReadError::Ended)?;
    decode(&body)
}

pub(crate) async fn read_async<T: DeserializeOwned>(
    input: &mut (impl AsyncRead + Unpin),
) -> Result<T, ReadError> {
    let mut header = [0; 4];
    let got = input.read_exact(&mut header).await;
    got.map_err(|_| ReadError::Ended)?;
    let mut body = Zeroizing::new(vec![0; body_length(header)?]);
    let got = input.read_exact(&mut body).await;
    got.map_err(|_| ReadError::Ended)?;
    decode(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browse(url: &str) -> Request {
        Request {
            profile: "C:\\p".into(),
            task: Task::Browse {
                cookie: "FAKE-COOKIE-1".into(),
                url: url.into(),
            },
        }
    }

    /// Hands out one byte per call, as a slow pipe would.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = usize::from(!self.0.is_empty() && !out.is_empty());
            out[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_message_survives_arriving_in_pieces() {
        let bytes = encode(&browse("https://www.roblox.com/")).unwrap();
        let request: Request = read(&mut Trickle(&bytes)).unwrap();
        let Task::Browse { cookie, url } = request.task else {
            panic!("wrong task");
        };
        assert_eq!(cookie.expose(), "FAKE-COOKIE-1");
        assert_eq!(url, "https://www.roblox.com/");
    }

    #[tokio::test]
    async fn partial_oversized_and_invalid_messages_are_refused() {
        let whole = encode(&Reply::Ready).unwrap();
        let frame = |body: &[u8]| {
            let mut bytes = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
            bytes.extend_from_slice(body);
            bytes
        };
        let unreadable = ReadError::Invalid("unreadable message");
        let cases = [
            (Vec::new(), ReadError::Ended),
            (whole[..2].to_vec(), ReadError::Ended),
            (whole[..whole.len() - 1].to_vec(), ReadError::Ended),
            (vec![0; 4], ReadError::Invalid("empty message")),
            // Claims 4 GiB with no body: refused from the header alone.
            (vec![0xff; 4], ReadError::Invalid("message too large")),
            (frame(b"not json"), unreadable),
            (
                frame(br#""Unknown""#),
                ReadError::Invalid("unreadable message"),
            ),
            (
                frame(&[0xff, 0xfe]),
                ReadError::Invalid("unreadable message"),
            ),
        ];
        for (bytes, expected) in cases {
            assert_eq!(read::<Reply>(&mut bytes.as_slice()).unwrap_err(), expected);
            let got = read_async::<Reply>(&mut bytes.as_slice()).await;
            assert_eq!(got.unwrap_err(), expected);
        }
    }

    #[test]
    fn an_oversized_message_is_not_written() {
        let url = "a".repeat(MAX_MESSAGE);
        assert_eq!(encode(&browse(&url)).unwrap_err(), "message too large");
    }

    #[test]
    fn debug_and_errors_hide_the_cookie() {
        let reply = Reply::SignedIn {
            cookie: "FAKE-COOKIE-1".into(),
        };
        let fill = Task::SignIn {
            fill: Some(Fill {
                username: "zz_a".into(),
                password: "FAKE-PASSWORD".into(),
            }),
        };
        let shown = format!("{:?} {reply:?} {fill:?}", browse("x"));
        assert!(!shown.contains("FAKE"), "{shown}");
        let body = br#"{"SignedIn":{"cookie":["FAKE-COOKIE-1"]}}"#;
        let error = decode::<Reply>(body).unwrap_err();
        assert!(!format!("{error:?}").contains("FAKE"));
    }
}
