//! Connections of the phone: which ones are changed, how, and what worked.
use crate::{
    desync, dns, hello,
    strategy::{self, ALL, SERVICES},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional},
    net::{TcpStream, UdpSocket},
    time::timeout,
};

/// The name server the phone sees inside the tunnel: this engine.
pub const TUNNEL_DNS: Ipv4Addr = Ipv4Addr::new(10, 111, 222, 2);
const CONNECT: Duration = Duration::from_secs(8);
const MAX_HELLO: usize = 16 * 1024 + 5;
const LOG_LINES: usize = 200;
/// How long an address answers for the name it was looked up by.
const NAME_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    /// What worked last time: service id to strategy id.
    pub strategies: BTreeMap<String, String>,
    /// The user's own sites.
    pub domains: Vec<String>,
    /// Name servers of the real network.
    pub dns: Vec<Ipv4Addr>,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub version: &'static str,
    pub uptime_secs: u64,
    pub strategies: BTreeMap<&'static str, &'static str>,
    pub services: Vec<ServiceStatus>,
    pub log: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ServiceStatus {
    pub id: &'static str,
    pub opened: u64,
    pub failed: u64,
}

#[derive(Default)]
struct State {
    current: AtomicUsize,
    /// The strategy answered at least once in this network.
    proven: AtomicU64,
    opened: AtomicU64,
    failed: AtomicU64,
}

pub struct Engine {
    states: [State; SERVICES.len()],
    names: Mutex<HashMap<Ipv4Addr, (usize, Instant)>>,
    log: Mutex<VecDeque<String>>,
    started: Instant,
    /// Name servers of the network the phone is in now.
    dns: Mutex<Vec<Ipv4Addr>>,
    moved: tokio::sync::Notify,
    config: Config,
    /// Open connections to the resolvers of `dns`.
    pub resolvers: dns::Resolvers,
    me: Weak<Engine>,
}

/// What the site answered to one try.
enum Answer {
    Data(TcpStream, Vec<u8>),
    Failed(&'static str),
}

impl Engine {
    pub fn new(config: Config) -> Arc<Self> {
        let states: [State; SERVICES.len()] = Default::default();
        for (service, state) in SERVICES.iter().zip(&states) {
            if let Some(i) = config
                .strategies
                .get(service.id)
                .and_then(|id| strategy::index(id))
            {
                state.current.store(i, Relaxed);
                state.proven.store(1, Relaxed);
            }
        }
        Arc::new_cyclic(|me| Self {
            states,
            names: Mutex::default(),
            log: Mutex::default(),
            started: Instant::now(),
            dns: Mutex::new(config.dns.clone()),
            moved: tokio::sync::Notify::new(),
            config,
            resolvers: dns::Resolvers::default(),
            me: me.clone(),
        })
    }

    /// For work that outlives the caller.
    pub fn shared(&self) -> Option<Arc<Self>> {
        self.me.upgrade()
    }

    /// Never an address or a site outside the built-in services.
    pub fn note(&self, line: String) {
        let Ok(mut log) = self.log.lock() else { return };
        if log.len() == LOG_LINES {
            log.pop_front();
        }
        log.push_back(format!("{:>6} с  {line}", self.started.elapsed().as_secs()));
    }

    pub fn status(&self) -> Status {
        let proven = |s: &&(&strategy::Service, &State)| s.1.proven.load(Relaxed) > 0;
        let pairs: Vec<_> = SERVICES.iter().zip(&self.states).collect();
        Status {
            version: env!("CARGO_PKG_VERSION"),
            uptime_secs: self.started.elapsed().as_secs(),
            strategies: pairs
                .iter()
                .filter(proven)
                .map(|(s, state)| (s.id, ALL[state.current.load(Relaxed)].id))
                .collect(),
            services: pairs
                .iter()
                .map(|(s, state)| ServiceStatus {
                    id: s.id,
                    opened: state.opened.load(Relaxed),
                    failed: state.failed.load(Relaxed),
                })
                .collect(),
            log: self
                .log
                .lock()
                .map(|l| l.iter().cloned().collect())
                .unwrap_or_default(),
        }
    }

    pub fn dns(&self) -> Vec<Ipv4Addr> {
        self.dns.lock().map(|d| d.clone()).unwrap_or_default()
    }

    /// Wi-Fi to mobile and back: connections of the old network are dead, and
    /// apps must learn it now instead of waiting for a timeout.
    pub fn network_changed(&self, dns: Vec<Ipv4Addr>) {
        if let Ok(mut current) = self.dns.lock() {
            *current = dns;
        }
        self.note("сеть сменилась".into());
        self.resolvers.close();
        self.moved.notify_waiters();
    }

    /// The user says the service does not work although it answers.
    pub fn next_strategy(&self, service: &str) -> Option<&'static str> {
        let i = SERVICES.iter().position(|s| s.id == service)?;
        let next = (self.states[i].current.load(Relaxed) + 1) % ALL.len();
        self.states[i].current.store(next, Relaxed);
        self.states[i].proven.store(1, Relaxed);
        self.note(format!("{service}: вручную выбрана {}", ALL[next].id));
        Some(ALL[next].id)
    }

    pub fn service_of(&self, host: &str) -> Option<usize> {
        strategy::service_of(host, &self.config.domains)
    }

    pub fn remember(&self, address: Ipv4Addr, service: usize) {
        if let Ok(mut names) = self.names.lock() {
            if names.len() > 4096 {
                names.retain(|_, (_, at)| at.elapsed() < NAME_TTL);
            }
            names.insert(address, (service, Instant::now()));
        }
    }

    /// The address belongs to a service whose traffic is changed.
    pub fn changes(&self, address: Ipv4Addr) -> bool {
        self.known(address).is_some()
    }

    fn known(&self, address: Ipv4Addr) -> Option<usize> {
        let names = self.names.lock().ok()?;
        names
            .get(&address)
            .filter(|(_, at)| at.elapsed() < NAME_TTL)
            .map(|(s, _)| *s)
    }

    /// One connection of an app, already accepted inside the tunnel.
    pub async fn tcp<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        client: S,
        to: SocketAddr,
    ) -> io::Result<()> {
        tokio::select! {
            result = self.connection(client, to) => result,
            () = self.moved.notified() => Err(io::ErrorKind::NetworkDown.into()),
        }
    }

    async fn connection<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut client: S,
        to: SocketAddr,
    ) -> io::Result<()> {
        if to.ip() == TUNNEL_DNS {
            // Nothing but plain DNS lives here: private DNS gives up at once.
            return client.shutdown().await;
        }
        let begin = Instant::now();
        let mut site = timeout(CONNECT, TcpStream::connect(to)).await??;
        let trip = begin.elapsed();
        if to.port() != 443 {
            return relay(&mut client, &mut site).await;
        }
        let data = read_hello(&mut client).await?;
        let service = hello::sni(&data)
            .and_then(|name| std::str::from_utf8(&data[name]).ok())
            .and_then(|host| self.service_of(host));
        let Some(service) = service else {
            site.write_all(&data).await?;
            return relay(&mut client, &mut site).await;
        };
        let Some((mut site, first)) = self.open(service, site, to, &data, trip).await else {
            return Err(io::ErrorKind::ConnectionReset.into());
        };
        client.write_all(&first).await?;
        relay(&mut client, &mut site).await
    }

    /// Tries strategies until the site answers. The app has seen nothing yet,
    /// so the same first message can go out again in a new connection.
    async fn open(
        &self,
        service: usize,
        site: TcpStream,
        to: SocketAddr,
        data: &[u8],
        trip: Duration,
    ) -> Option<(TcpStream, Vec<u8>)> {
        let (state, id) = (&self.states[service], SERVICES[service].id);
        let start = state.current.load(Relaxed);
        let mut ready = Some(site);
        for step in 0..ALL.len() {
            let i = (start + step) % ALL.len();
            let site = match ready.take() {
                Some(site) => site,
                None => timeout(CONNECT, TcpStream::connect(to)).await.ok()?.ok()?,
            };
            match attempt(site, data, &ALL[i], trip).await {
                Answer::Data(site, first) => {
                    state.opened.fetch_add(1, Relaxed);
                    let fresh = state.proven.swap(1, Relaxed) == 0;
                    // Another connection may have moved on meanwhile.
                    let moved = step > 0
                        && state
                            .current
                            .compare_exchange(start, i, Relaxed, Relaxed)
                            .is_ok();
                    if fresh || moved {
                        self.note(format!("{id}: работает {}", ALL[i].id));
                    }
                    return Some((site, first));
                }
                Answer::Failed(why) => self.note(format!("{id}: {} не подошла, {why}", ALL[i].id)),
            }
        }
        state.failed.fetch_add(1, Relaxed);
        self.note(format!("{id}: не ответил ни с одной стратегией"));
        None
    }

    /// One strategy only, for checks.
    pub async fn try_one(
        &self,
        strategy: usize,
        to: SocketAddr,
        data: &[u8],
    ) -> Result<Vec<u8>, &'static str> {
        let begin = Instant::now();
        let site = timeout(CONNECT, TcpStream::connect(to))
            .await
            .map_err(|_| "нет соединения")?
            .map_err(|_| "нет соединения")?;
        match attempt(site, data, &ALL[strategy], begin.elapsed()).await {
            Answer::Data(_, first) => Ok(first),
            Answer::Failed(why) => Err(why),
        }
    }

    pub async fn udp<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut client: S,
        to: SocketAddr,
    ) -> io::Result<()> {
        let SocketAddr::V4(v4) = to else {
            return Ok(());
        };
        if *v4.ip() == TUNNEL_DNS {
            return if to.port() == 53 {
                dns::serve(self, client).await
            } else {
                Ok(())
            };
        }
        if to.port() == 443 && self.known(*v4.ip()).is_some() {
            // QUIC cannot be helped yet: without it apps use TCP.
            return Ok(());
        }
        let site = UdpSocket::bind("0.0.0.0:0").await?;
        site.connect(to).await?;
        if matches!(to.port(), 19294..=19344 | 50000..=50100) {
            let _ = desync::udp_decoys(&site, 6, 4);
        }
        let (mut out, mut back) = (vec![0; 65536], vec![0; 65536]);
        loop {
            tokio::select! {
                () = self.moved.notified() => return Ok(()),
                n = client.read(&mut out) => match n? {
                    0 => return Ok(()),
                    n => { let _ = site.send(&out[..n]).await; }
                },
                n = site.recv(&mut back) => if let Ok(n) = n { client.write_all(&back[..n]).await? },
            }
        }
    }
}

async fn relay<A: AsyncRead + AsyncWrite + Unpin>(
    client: &mut A,
    site: &mut TcpStream,
) -> io::Result<()> {
    let _ = site.set_nodelay(true);
    copy_bidirectional(client, site).await?;
    Ok(())
}

/// The first TLS record of the app, or whatever it sent instead.
async fn read_hello<S: AsyncRead + Unpin>(client: &mut S) -> io::Result<Vec<u8>> {
    let mut data = vec![0; MAX_HELLO];
    let mut got = 0;
    loop {
        let n = if got == 0 {
            client.read(&mut data).await?
        } else {
            match timeout(Duration::from_secs(1), client.read(&mut data[got..])).await {
                Ok(n) => n?,
                Err(_) => 0,
            }
        };
        got += n;
        let whole = hello::record_len(&data[..got]).is_some_and(|len| got >= len);
        if n == 0 || got == data.len() || whole || !hello::looks_like_hello(&data[..got]) {
            data.truncate(got);
            return Ok(data);
        }
    }
}

async fn attempt(
    mut site: TcpStream,
    data: &[u8],
    strategy: &strategy::Strategy,
    trip: Duration,
) -> Answer {
    let decoy = match desync::send_hello(&site, data, strategy).await {
        Ok(session) => session,
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
            return Answer::Failed("система не поддерживает");
        }
        Err(_) => return Answer::Failed("не отправлено"),
    };
    // Lost and repeated segments need a few round trips more.
    let wait = (Duration::from_millis(1500) + trip * 4).min(Duration::from_secs(4));
    let mut first = vec![0; 16 * 1024];
    match timeout(wait, site.read(&mut first)).await {
        Err(_) => Answer::Failed("нет ответа"),
        Ok(Err(_)) => Answer::Failed("соединение сброшено"),
        Ok(Ok(0)) => Answer::Failed("соединение закрыто"),
        // The site is nearer than the decoy should have lived.
        Ok(Ok(n)) if !decoy.is_empty() && hello::session(&first[..n]) == decoy => {
            Answer::Failed("подделка дошла до сайта")
        }
        Ok(Ok(n)) if first[0] == 22 => {
            first.truncate(n);
            Answer::Data(site, first)
        }
        Ok(Ok(_)) => Answer::Failed("сайт не понял запрос"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hello::tests::client_hello;
    use tokio::net::TcpListener;

    /// A network that drops a connection when it sees the whole name in the
    /// first record: only strategies that cut the record get through.
    async fn picky_site() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut peer, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut part = [0; 4096];
                    while hello::record_len(&got).is_none_or(|len| got.len() < len) {
                        match peer.read(&mut part).await {
                            Ok(n) if n > 0 => got.extend_from_slice(&part[..n]),
                            _ => return,
                        }
                    }
                    if hello::sni(&got).is_none() {
                        let _ = peer.write_all(&[22, 3, 3, 0, 1, 2]).await;
                        let _ = peer.read(&mut part).await;
                    }
                });
            }
        });
        address
    }

    #[tokio::test]
    async fn moves_to_the_strategy_that_works_and_remembers_it() {
        let engine = Engine::new(Config::default());
        let to = picky_site().await;
        let data = client_hello("www.youtube.com");
        let site = TcpStream::connect(to).await.unwrap();
        let (_, first) = engine
            .open(strategy::YOUTUBE, site, to, &data, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(first[0], 22);
        assert_eq!(engine.status().strategies["youtube"], "record-disorder");
        assert!(!engine.status().strategies.contains_key("discord"));
        // The next connection starts with it.
        let before = engine.status().log.len();
        let site = TcpStream::connect(to).await.unwrap();
        engine
            .open(strategy::YOUTUBE, site, to, &data, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(engine.status().log.len(), before);
    }

    #[test]
    fn saved_strategies_come_back_and_unknown_ones_do_not() {
        let config: Config =
            serde_json::from_str(r#"{"strategies":{"youtube":"fake-6","discord":"gone"}}"#)
                .unwrap();
        let status = Engine::new(config).status();
        assert_eq!(status.strategies.get("youtube"), Some(&"fake-6"));
        assert_eq!(status.strategies.get("discord"), None);
    }

    #[tokio::test]
    async fn a_split_hello_is_read_whole_and_other_data_at_once() {
        let data = client_hello("discord.com");
        let (mut app, mut inside) = tokio::io::duplex(64);
        let sent = data.clone();
        tokio::spawn(async move {
            app.write_all(&sent).await.unwrap();
            app
        });
        assert_eq!(read_hello(&mut inside).await.unwrap(), data);
        let (mut app, mut inside) = tokio::io::duplex(64);
        app.write_all(b"SSH-2.0").await.unwrap();
        assert_eq!(read_hello(&mut inside).await.unwrap(), b"SSH-2.0");
    }
}
