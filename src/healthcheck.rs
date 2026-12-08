//! `nlh healthcheck`: a dependency-free HTTP/1.1 probe for the container
//! `HEALTHCHECK` (the runtime image is `FROM scratch`, so there is no `curl`).
//! Plain HTTP over `std::net::TcpStream`, no TLS: it only ever talks to the
//! local listener.

use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};

/// Port used when `NLH_BIND` is unset or unparsable.
pub const FALLBACK_PORT: u16 = 8080;
/// Connect, write and read timeout of the probe.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Bytes of the response read (the status line is all that matters).
const MAX_RESPONSE: usize = 4096;

/// The default probe URL for the listener bound to `bind` (`NLH_BIND`).
///
/// The probe must reach the address the server actually listens on: a server
/// bound to one specific IP does not answer on loopback. So the bound IP is
/// used as is, and only a wildcard bind (`0.0.0.0`, `[::]`), which accepts
/// connections on every local address, is probed through IPv4 loopback. An
/// unset or unparsable `bind` falls back to `127.0.0.1:`[`FALLBACK_PORT`].
pub fn default_url(bind: Option<&str>) -> String {
    let addr = bind
        .and_then(|b| b.trim().parse::<SocketAddr>().ok())
        .unwrap_or_else(|| {
            // A bare "host:port" with an unparsable host still tells the port.
            let port = bind
                .and_then(|b| b.trim().rsplit(':').next())
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(FALLBACK_PORT);
            SocketAddr::from((Ipv4Addr::LOCALHOST, port))
        });
    let ip = if addr.ip().is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        addr.ip()
    };
    format!("http://{}/healthz", SocketAddr::new(ip, addr.port()))
}

/// Splits `http://host:port/path` into `(host:port, path)`.
fn split_url(url: &str) -> Result<(String, String), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "only http:// URLs are supported".to_owned())?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return Err("invalid URL host".into());
    }
    let authority = if authority
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    };
    Ok((authority, path.to_owned()))
}

/// Requests `url` and succeeds only on an HTTP 200 answer.
pub fn probe(url: &str) -> Result<(), String> {
    let (authority, path) = split_url(url)?;
    let addr = authority
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {authority}: {e}"))?
        .next()
        .ok_or_else(|| format!("no address for {authority}"))?;
    let mut stream =
        TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("connect: {e}"))?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|e| format!("socket: {e}"))?;
    let host = authority
        .rsplit_once(':')
        .map_or(authority.as_str(), |(h, _)| h);
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: nlh-healthcheck\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| format!("write: {e}"))?;
    // Only the status line matters: a reset after it arrived is still an answer.
    let mut head = Vec::new();
    let mut chunk = [0u8; 512];
    while head.len() < MAX_RESPONSE {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
            Err(e) if head.is_empty() => return Err(format!("read: {e}")),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status = text.lines().next().unwrap_or_default();
    let code = status.split_whitespace().nth(1);
    if status.starts_with("HTTP/1.") && code == Some("200") {
        Ok(())
    } else {
        Err(format!("unhealthy: {status:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    fn serve_once(response: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        serve_on(listener, response)
    }

    fn serve_on(listener: TcpListener, response: &'static str) -> String {
        let addr = listener.local_addr().expect("addr");
        thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                s.set_read_timeout(Some(TIMEOUT)).expect("read timeout");
                // A TCP read can end anywhere, even in the middle of a header.
                // Use a small buffer so every probe exercises multiple reads.
                let mut seen = Vec::new();
                let mut buf = [0u8; 16];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => seen.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = s.write_all(response.as_bytes());
            }
        });
        format!("http://{addr}/healthz")
    }

    #[test]
    fn default_url_uses_the_port_of_the_bind_address() {
        assert_eq!(default_url(None), "http://127.0.0.1:8080/healthz");
        assert_eq!(
            default_url(Some("0.0.0.0:9090")),
            "http://127.0.0.1:9090/healthz"
        );
        assert_eq!(
            default_url(Some("[::]:7000")),
            "http://127.0.0.1:7000/healthz"
        );
        assert_eq!(
            default_url(Some("nonsense")),
            "http://127.0.0.1:8080/healthz"
        );
    }

    #[test]
    fn default_url_probes_the_bound_ip_when_it_is_specific() {
        assert_eq!(
            default_url(Some("10.1.2.3:9090")),
            "http://10.1.2.3:9090/healthz"
        );
        assert_eq!(
            default_url(Some("127.0.0.2:8081")),
            "http://127.0.0.2:8081/healthz"
        );
        assert_eq!(default_url(Some("[::1]:7000")), "http://[::1]:7000/healthz");
        assert_eq!(
            default_url(Some("[fd00::5]:7000")),
            "http://[fd00::5]:7000/healthz"
        );
        assert_eq!(
            default_url(Some(" 192.168.0.9:80 ")),
            "http://192.168.0.9:80/healthz"
        );
        // A bad host keeps the port and falls back to loopback.
        assert_eq!(
            default_url(Some("not-an-ip:9091")),
            "http://127.0.0.1:9091/healthz"
        );
    }

    #[test]
    fn probe_reaches_a_server_on_a_non_default_loopback_address() {
        // Binds 127.0.0.2 only where the platform routes the whole 127/8 block.
        let Ok(listener) = TcpListener::bind("127.0.0.2:0") else {
            return;
        };
        let addr = listener.local_addr().expect("addr").to_string();
        let url = serve_on(listener, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(default_url(Some(&addr)), url);
        probe(&url).expect("healthy");
    }

    #[test]
    fn url_splitting() {
        assert_eq!(
            split_url("http://localhost:81/x/y").expect("ok"),
            ("localhost:81".into(), "/x/y".into())
        );
        assert_eq!(
            split_url("http://example.com").expect("ok"),
            ("example.com:80".into(), "/".into())
        );
        assert!(split_url("https://example.com").is_err());
        assert!(split_url("http:///x").is_err());
    }

    #[test]
    fn only_a_200_is_healthy() {
        let ok = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        probe(&ok).expect("healthy");
        let bad = serve_once("HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n");
        assert!(probe(&bad).is_err());
        let junk = serve_once("garbage");
        assert!(probe(&junk).is_err());
    }

    #[test]
    fn a_closed_port_is_unhealthy() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        assert!(probe(&format!("http://127.0.0.1:{port}/healthz")).is_err());
    }
}
