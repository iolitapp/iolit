//! The app's own requests. They take the same way through the engine as the
//! connections of other apps, so a check shows what the user will get.
use crate::{dns, engine::Engine};
use serde::Serialize;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

pub const CHECKS: [(&str, &str, &str, &str); 5] = [
    ("internet", "Интернет", "www.gstatic.com", "/generate_204"),
    ("youtube", "YouTube", "www.youtube.com", "/"),
    (
        "video",
        "Видео YouTube",
        "redirector.googlevideo.com",
        "/generate_204",
    ),
    ("discord", "Discord", "discord.com", "/api/v10/gateway"),
    (
        "cloudflare",
        "Cloudflare",
        "www.cloudflare.com",
        "/cdn-cgi/trace",
    ),
];

pub fn tls_config() -> rustls::ClientConfig {
    static CONFIG: OnceLock<rustls::ClientConfig> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth()
        })
        .clone()
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// One HTTPS request through the engine; reads at most `limit` bytes.
pub async fn exchange(
    engine: &Engine,
    host: &str,
    to: SocketAddr,
    request: &[u8],
    limit: usize,
) -> io::Result<Reply> {
    let (app, inside) = tokio::io::duplex(64 * 1024);
    let talk = async {
        let name = host
            .to_owned()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let mut tls = tokio_rustls::TlsConnector::from(Arc::new(tls_config()))
            .connect(name, app)
            .await?;
        tls.write_all(request).await?;
        let mut got = Vec::new();
        let mut part = [0; 8192];
        loop {
            match tls.read(&mut part).await {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&part[..n]),
                // Many servers leave without saying goodbye.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !got.is_empty() => break,
                Err(e) => return Err(e),
            }
            if got.len() >= limit || complete(&got) {
                break;
            }
        }
        parse(&got).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
    };
    tokio::select! {
        reply = talk => reply,
        // The engine gives up first only when the site never answered.
        Err(e) = engine.tcp(inside, to) => Err(e),
    }
}

fn head(data: &[u8]) -> Option<(usize, &str)> {
    let end = data.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((end + 4, std::str::from_utf8(&data[..end]).ok()?))
}

fn length(head: &str) -> Option<usize> {
    head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())?
    })
}

fn complete(data: &[u8]) -> bool {
    head(data).is_some_and(|(at, head)| {
        head.contains(" 204 ") || length(head).is_some_and(|len| data.len() >= at + len)
    })
}

fn parse(data: &[u8]) -> Option<Reply> {
    let (at, head) = head(data)?;
    Some(Reply {
        status: head.split(' ').nth(1)?.parse().ok()?,
        body: data[at..].to_vec(),
    })
}

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    pub name: &'static str,
    pub ok: bool,
    pub ms: u64,
    pub detail: String,
}

pub async fn resolve(engine: &Engine, host: &str) -> Option<IpAddr> {
    let answer = dns::answer(engine, &dns::query_a(host)).await?;
    dns::addresses(&answer).first().map(|a| IpAddr::V4(*a))
}

async fn check(engine: &Engine, host: &str, path: &str) -> Result<(), &'static str> {
    let address = resolve(engine, host).await.ok_or("адрес не найден")?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    // 64 KB: some networks freeze a connection after the first 16.
    match exchange(
        engine,
        host,
        (address, 443).into(),
        request.as_bytes(),
        64 * 1024,
    )
    .await
    {
        Ok(reply) if reply.status < 500 => Ok(()),
        Ok(_) => Err("ошибка на стороне сайта"),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err("ответил не тот сайт"),
        Err(_) => Err("сайт не ответил"),
    }
}

pub async fn run(engine: &Engine) -> Vec<CheckResult> {
    let one = |(id, name, host, path)| async move {
        let begin = Instant::now();
        let result = timeout(Duration::from_secs(40), check(engine, host, path))
            .await
            .unwrap_or(Err("слишком долго"));
        CheckResult {
            id,
            name,
            ok: result.is_ok(),
            ms: begin.elapsed().as_millis() as u64,
            detail: result.err().unwrap_or("").to_owned(),
        }
    };
    let [a, b, c, d, e] = CHECKS;
    let (a, b, c, d, e) = tokio::join!(one(a), one(b), one(c), one(d), one(e));
    vec![a, b, c, d, e]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_http_answers() {
        let data = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc";
        assert!(complete(data) && !complete(&data[..data.len() - 1]));
        let reply = parse(data).unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"abc"[..]));
        assert!(complete(b"HTTP/1.1 204 No Content\r\nDate: x\r\n\r\n"));
        assert!(parse(b"garbage").is_none());
    }
}
