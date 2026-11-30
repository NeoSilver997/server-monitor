//! TCP probe and HTTP health check. A blank URL means the open port is enough.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::Value;

pub fn port_open(host: &str, port: u16, timeout: Duration) -> bool {
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return true;
        }
    }
    false
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout(timeout)
        .build()
}

/// `true` when `url` is empty or the final status is 200–399. Redirects are followed.
pub fn http_ok(url: &str, timeout: Duration) -> bool {
    if url.is_empty() {
        return true;
    }
    match agent(timeout).get(url).call() {
        Ok(resp) => (200..400).contains(&resp.status()),
        Err(ureq::Error::Status(code, _)) => (200..400).contains(&code),
        Err(_) => false,
    }
}

/// Port probe, then the optional URL. Local hosts get a short timeout.
pub fn probe(host: &str, port: u16, url: &str, gateway: &str) -> (bool, bool) {
    let local = crate::textutil::is_local(host);
    let timeout = if local {
        Duration::from_millis(300)
    } else {
        Duration::from_millis(1500)
    };
    let host = crate::textutil::probe_host(host, gateway);
    let url = crate::textutil::rewrite_local_host(url, gateway);
    let open = port_open(&host, port, timeout);
    let healthy = open && http_ok(&url, Duration::from_secs(2));
    (open, healthy)
}

pub fn fetch_metrics(url: &str, token: &str, timeout: Duration) -> Result<Value, String> {
    let request = agent(timeout).get(url).set("Accept", "application/json");
    let token = token.trim();
    let request = if token.is_empty() {
        request
    } else {
        request.set("Authorization", &format!("Bearer {token}"))
    };
    let resp = request.call().map_err(|e| e.to_string())?;
    resp.into_json::<Value>().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn port_and_http_against_a_local_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept() else { break };
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf);
                let _ = sock.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        assert!(port_open("127.0.0.1", port, Duration::from_secs(2)));
        assert!(http_ok(&format!("http://127.0.0.1:{port}/health"), Duration::from_secs(2)));
        assert!(http_ok("", Duration::from_secs(1)));
        assert!(!port_open("127.0.0.1", 1, Duration::from_millis(200)));
    }

    #[test]
    fn fetch_metrics_sends_bearer_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 512];
            loop {
                let n = sock.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..n]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            assert!(String::from_utf8_lossy(&request)
                .contains("Authorization: Bearer test-secret"));
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
        });

        let data = fetch_metrics(
            &format!("http://127.0.0.1:{port}/metrics"),
            "test-secret",
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(data.is_object());
        server.join().unwrap();
    }
}
