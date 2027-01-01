//! Name server inside the tunnel. Names of changed services go over HTTPS to
//! a public resolver, because providers lie about them; all other names go to
//! the network's own servers, as they would without the app.
use crate::{engine::Engine, probe::Connection, strategy};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::UdpSocket,
    time::timeout,
};

const A: u16 = 1;
const AAAA: u16 = 28;
const HTTPS: u16 = 65;
/// Resolvers asked over HTTPS, and plainly when the network gave no servers.
const PUBLIC: [(Ipv4Addr, &str); 2] = [
    (Ipv4Addr::new(1, 1, 1, 1), "cloudflare-dns.com"),
    (Ipv4Addr::new(8, 8, 8, 8), "dns.google"),
];
/// Servers close a silent connection after a while.
const IDLE: Duration = Duration::from_secs(60);

pub struct Question {
    pub name: String,
    pub kind: u16,
    /// Where the question section ends.
    end: usize,
}

pub fn question(message: &[u8]) -> Option<Question> {
    if message.len() < 12 || message[2] & 0x80 != 0 || message[4..6] != [0, 1] {
        return None;
    }
    let (mut at, mut name) = (12, String::new());
    loop {
        let len = usize::from(*message.get(at)?);
        at += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(message.get(at..at + len)?).ok()?);
        at += len;
    }
    let kind = u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]);
    (message.len() >= at + 4).then_some(Question {
        name,
        kind,
        end: at + 4,
    })
}

/// "The name exists, there is nothing of this kind", or with `failed`
/// "the server could not find out".
fn empty(query: &[u8], q: &Question, failed: bool) -> Vec<u8> {
    let mut out = query[..q.end].to_vec();
    out[2] = 0x80 | (query[2] & 1);
    out[3] = 0x80 | if failed { 2 } else { 0 };
    out[6..12].fill(0);
    out
}

fn skip_name(message: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match *message.get(at)? {
            0 => return Some(at + 1),
            len if len & 0xc0 == 0xc0 => return Some(at + 2),
            len => at += 1 + usize::from(len),
        }
    }
}

/// IPv4 addresses in an answer.
pub fn addresses(message: &[u8]) -> Vec<Ipv4Addr> {
    let read = || -> Option<Vec<Ipv4Addr>> {
        let count = |at: usize| {
            Some(u16::from_be_bytes([
                *message.get(at)?,
                *message.get(at + 1)?,
            ]))
        };
        let mut at = 12;
        for _ in 0..count(4)? {
            at = skip_name(message, at)? + 4;
        }
        let mut found = Vec::new();
        for _ in 0..count(6)? {
            at = skip_name(message, at)?;
            let (kind, len) = (count(at)?, usize::from(count(at + 8)?));
            let data = message.get(at + 10..at + 10 + len)?;
            if let (A, Ok(bytes)) = (kind, <[u8; 4]>::try_from(data)) {
                found.push(bytes.into());
            }
            at += 10 + len;
        }
        Some(found)
    };
    read().unwrap_or_default()
}

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    engine: &Engine,
    mut client: S,
) -> io::Result<()> {
    let mut query = vec![0; 4096];
    loop {
        let n = match client.read(&mut query).await? {
            0 => return Ok(()),
            n => n,
        };
        if let Some(answer) = answer(engine, &query[..n]).await {
            client.write_all(&answer).await?;
        }
    }
}

pub async fn answer(engine: &Engine, query: &[u8]) -> Option<Vec<u8>> {
    let q = question(query)?;
    let service = engine.service_of(&q.name);
    // The tunnel carries IPv4 only; the HTTPS record would bring QUIC and an
    // encrypted name back.
    if q.kind == AAAA || (q.kind == HTTPS && service.is_some()) {
        return Some(empty(query, &q, false));
    }
    let found = match service {
        // Resolvers' own names: asking them over HTTPS would go in circles.
        None | Some(strategy::DNS) => match plain(engine, query).await {
            Some(found) => Some(found),
            None => over_https(engine, query).await,
        },
        Some(_) => match over_https(engine, query).await {
            Some(found) => Some(found),
            None => plain(engine, query).await,
        },
    };
    let Some(found) = found else {
        return Some(empty(query, &q, true));
    };
    if let Some(service) = service {
        for address in addresses(&found) {
            engine.remember(address, service);
        }
    }
    Some(found)
}

async fn plain(engine: &Engine, query: &[u8]) -> Option<Vec<u8>> {
    let public = PUBLIC.map(|(ip, _)| ip);
    let own = engine.dns();
    let servers = if own.is_empty() {
        &public[..]
    } else {
        &own[..]
    };
    for server in servers.iter().take(3) {
        let ask = async {
            let socket = UdpSocket::bind("0.0.0.0:0").await?;
            socket.connect(SocketAddr::from((*server, 53))).await?;
            socket.send(query).await?;
            let mut answer = vec![0; 4096];
            loop {
                let n = socket.recv(&mut answer).await?;
                if n >= 12 && answer[..2] == query[..2] {
                    answer.truncate(n);
                    return io::Result::Ok(answer);
                }
            }
        };
        if let Ok(Ok(answer)) = timeout(Duration::from_secs(2), ask).await {
            return Some(answer);
        }
    }
    None
}

/// A new connection costs several round trips, and YouTube takes its video
/// from names never seen before: open connections are kept for the next one.
#[derive(Default)]
pub struct Resolvers {
    idle: Mutex<Vec<(usize, Instant, Connection)>>,
    /// The one that answered last.
    best: AtomicUsize,
}

impl Resolvers {
    /// The network is gone and the connections with it.
    pub fn close(&self) {
        if let Ok(mut idle) = self.idle.lock() {
            idle.clear();
        }
    }

    fn take(&self, which: usize) -> Option<Connection> {
        let mut idle = self.idle.lock().ok()?;
        idle.retain(|(_, since, _)| since.elapsed() < IDLE);
        let at = idle.iter().rposition(|(i, ..)| *i == which)?;
        Some(idle.swap_remove(at).2)
    }

    fn put(&self, which: usize, connection: Connection) {
        if let Ok(mut idle) = self.idle.lock()
            && idle.len() < 8
        {
            idle.push((which, Instant::now(), connection));
        }
    }
}

async fn over_https(engine: &Engine, query: &[u8]) -> Option<Vec<u8>> {
    let best = engine.resolvers.best.load(Relaxed) % PUBLIC.len();
    let first = ask(engine, best, query);
    let second = ask(engine, (best + 1) % PUBLIC.len(), query);
    tokio::pin!(first, second);
    // Some networks block one of them: the other starts without waiting for
    // the end of the first.
    if let Ok(found) = timeout(Duration::from_millis(700), &mut first).await {
        return match found {
            Some(found) => Some(found),
            None => second.await,
        };
    }
    tokio::select! {
        Some(found) = &mut first => Some(found),
        Some(found) = &mut second => Some(found),
        else => None,
    }
}

async fn ask(engine: &Engine, which: usize, query: &[u8]) -> Option<Vec<u8>> {
    let (ip, host) = PUBLIC[which];
    let head = format!(
        "POST /dns-query HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/dns-message\r\nAccept: application/dns-message\r\nContent-Length: {}\r\n\r\n",
        query.len()
    );
    let request = [head.as_bytes(), query].concat();
    let exchange = async |mut connection: Connection| {
        let (reply, again) = connection.ask(&request, 64 * 1024).await.ok()?;
        let good = reply.status == 200 && reply.body.len() >= 12 && reply.body[..2] == query[..2];
        if good && again {
            engine.resolvers.put(which, connection);
        }
        good.then_some(reply.body)
    };
    let found = async {
        if let Some(open) = engine.resolvers.take(which)
            // It may have died unnoticed.
            && let Ok(Some(found)) = timeout(Duration::from_secs(1), exchange(open)).await
        {
            return Some(found);
        }
        exchange(
            Connection::open(engine, host, (ip, 443).into())
                .await
                .ok()?,
        )
        .await
    };
    let found = timeout(Duration::from_secs(5), found).await.ok()??;
    engine.resolvers.best.store(which, Relaxed);
    Some(found)
}

/// A question for `name`, for the app's own checks.
pub fn query_a(name: &str) -> Vec<u8> {
    let mut out = vec![0x49, 0x4f, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.extend_from_slice(&[0, 0, 1, 0, 1]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Config;

    #[test]
    fn reads_questions_and_answers() {
        let query = query_a("www.youtube.com");
        let q = question(&query).unwrap();
        assert_eq!((q.name.as_str(), q.kind), ("www.youtube.com", A));
        let mut reply = query.clone();
        reply[2] = 0x81;
        reply[7] = 1;
        reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 142, 250, 1, 2]);
        assert_eq!(addresses(&reply), [Ipv4Addr::new(142, 250, 1, 2)]);
        for cut in 0..reply.len() {
            let _ = (question(&reply[..cut]), addresses(&reply[..cut]));
        }
    }

    #[tokio::test]
    async fn no_ipv6_addresses_inside_the_tunnel() {
        let mut query = query_a("example.org");
        let at = query.len() - 3;
        query[at] = 28;
        let reply = answer(&Engine::new(Config::default()), &query)
            .await
            .unwrap();
        assert_eq!(reply[..2], query[..2]);
        assert_eq!((reply[3] & 15, reply[7]), (0, 0));
        assert!(reply[2] & 0x80 != 0);
    }
}
