//! Minimal HTTP/1.1 client for Chrome's local DevTools `/json/*` endpoints.

use std::time::Duration;

use febeco_contracts::{FebecoError, FebecoResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE: usize = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

fn bad(msg: &str) -> FebecoError {
    FebecoError::Protocol(format!("bad HTTP response: {msg}"))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Decodes a chunked body; `None` while the terminating chunk has not arrived.
fn dechunk(mut data: &[u8]) -> FebecoResult<Option<Vec<u8>>> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(data, b"\r\n") else {
            return Ok(None);
        };
        let line = std::str::from_utf8(&data[..eol]).map_err(|_| bad("chunk size"))?;
        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| bad("chunk size"))?;
        data = &data[eol + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        if size > MAX_RESPONSE {
            return Err(bad("chunk too large"));
        }
        if data.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

/// Parses the bytes received so far. `Ok(None)` means more data is needed;
/// `eof` marks the connection as closed.
pub(crate) fn parse_response(buf: &[u8], eof: bool) -> FebecoResult<Option<HttpResponse>> {
    let incomplete = || {
        if eof {
            Err(bad("truncated"))
        } else {
            Ok(None)
        }
    };
    let Some(head_end) = find(buf, b"\r\n\r\n") else {
        return incomplete();
    };
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    if !status_line.starts_with("HTTP/1.") {
        return Err(bad("status line"));
    }
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("status code"))?;

    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| bad("content-length"))?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.to_ascii_lowercase().contains("chunked");
        }
    }

    let rest = &buf[head_end + 4..];
    let body = if chunked {
        match dechunk(rest)? {
            Some(b) => b,
            None => return incomplete(),
        }
    } else if let Some(n) = length {
        if rest.len() < n {
            return incomplete();
        }
        rest[..n].to_vec()
    } else if eof {
        rest.to_vec()
    } else {
        return Ok(None);
    };
    Ok(Some(HttpResponse { status, body }))
}

async fn exchange(port: u16, method: &str, path: &str) -> FebecoResult<HttpResponse> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        // Chrome may keep the socket open, so stop as soon as the body is complete.
        let n = stream.read(&mut chunk).await?;
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_RESPONSE {
            return Err(bad("response too large"));
        }
        if let Some(response) = parse_response(&buf, n == 0)? {
            return Ok(response);
        }
    }
}

pub(crate) async fn request(port: u16, method: &str, path: &str) -> FebecoResult<HttpResponse> {
    tokio::time::timeout(HTTP_TIMEOUT, exchange(port, method, path))
        .await
        .map_err(|_| FebecoError::Timeout(format!("{method} {path}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(body: &str) -> HttpResponse {
        HttpResponse {
            status: 200,
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn content_length_body() {
        let raw = b"HTTP/1.1 200 OK\r\ncontent-LENGTH: 2\r\n\r\n[]";
        assert_eq!(parse_response(raw, false).unwrap(), Some(ok("[]")));
    }

    #[test]
    fn partial_data_waits_then_fails_at_eof() {
        for raw in [
            &b"HTTP/1.1 200 OK\r\nContent-Le"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n",
        ] {
            assert_eq!(parse_response(raw, false).unwrap(), None);
            assert!(parse_response(raw, true).is_err());
        }
    }

    #[test]
    fn chunked_body() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n3;x=y\r\ncde\r\n0\r\n\r\n";
        assert_eq!(parse_response(raw, false).unwrap(), Some(ok("abcde")));
    }

    #[test]
    fn body_delimited_by_close() {
        let raw = b"HTTP/1.0 404 Not Found\r\n\r\nno such target";
        assert_eq!(parse_response(raw, false).unwrap(), None);
        let r = parse_response(raw, true).unwrap().unwrap();
        assert_eq!(r.status, 404);
        assert_eq!(r.body, b"no such target");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_response(b"SSH-2.0\r\n\r\n", false).is_err());
    }

    #[tokio::test]
    async fn returns_without_waiting_for_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = socket.read(&mut buf).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .await
                .unwrap();
            (String::from_utf8_lossy(&buf[..n]).into_owned(), socket)
        });
        assert_eq!(request(port, "PUT", "/json/new").await.unwrap(), ok("hi"));
        let (sent, _socket) = server.await.unwrap();
        assert!(sent.starts_with("PUT /json/new HTTP/1.1\r\n"));
    }
}
