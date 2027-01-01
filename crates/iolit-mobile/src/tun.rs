//! The tunnel: packets of the phone in, connections out.
use crate::{
    engine::{Config, Engine},
    probe,
};
use ipstack::{IpStack, IpStackConfig, IpStackStream, TcpConfig, TcpOptions};
use std::{
    io,
    net::Ipv4Addr,
    os::fd::{AsRawFd, OwnedFd},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, unix::AsyncFd};

/// Must match `setMtu` of the Android service.
pub const MTU: u16 = 8500;

struct Tun(AsyncFd<OwnedFd>, Arc<Engine>);

impl Tun {
    fn new(fd: OwnedFd, engine: Arc<Engine>) -> io::Result<Self> {
        let raw = fd.as_raw_fd();
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `OwnedFd` keeps the same descriptor open until it is dropped.
        Ok(Self(unsafe { AsyncFd::register(fd)? }, engine))
    }
}

fn result(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// Where a QUIC packet goes.
fn quic(packet: &[u8]) -> Option<Ipv4Addr> {
    let head = usize::from(packet.first()? & 15) * 4;
    let port = packet.get(head + 2..head + 4)?;
    let whole = packet.len() >= 28 && packet[6] & 0x1f == 0 && packet[7] == 0;
    (packet[0] >> 4 == 4 && head >= 20 && whole && packet[9] == 17 && port == [1, 187])
        .then(|| Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]))
}

/// ICMP "port unreachable" from the site for this packet.
fn refusal(packet: &[u8]) -> Vec<u8> {
    fn checksum(data: &[u8]) -> [u8; 2] {
        let mut sum: u32 = data
            .chunks(2)
            .map(|two| u32::from(u16::from_be_bytes([two[0], *two.get(1).unwrap_or(&0)])))
            .sum();
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        (!(sum as u16)).to_be_bytes()
    }
    let head = usize::from(packet[0] & 15) * 4;
    let quoted = &packet[..packet.len().min(head + 8)];
    let len = (28 + quoted.len()) as u16;
    let mut out = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0];
    out[2..4].copy_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&packet[16..20]);
    out.extend_from_slice(&packet[12..16]);
    let sum = checksum(&out);
    out[10..12].copy_from_slice(&sum);
    out.extend_from_slice(&[3, 3, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(quoted);
    let sum = checksum(&out[20..]);
    out[22..24].copy_from_slice(&sum);
    out
}

impl AsyncRead for Tun {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let mut guard = ready!(self.0.poll_read_ready(cx))?;
            let space = buf.initialize_unfilled();
            match guard.try_io(|fd| {
                result(unsafe {
                    libc::read(fd.as_raw_fd(), space.as_mut_ptr().cast(), space.len())
                })
            }) {
                Ok(n) => {
                    let n = n?;
                    if let Some(to) = quic(&space[..n])
                        && self.1.changes(to)
                    {
                        // An app that hears "no" takes TCP at once; without
                        // an answer it waits. A lost refusal is not a problem.
                        let no = refusal(&space[..n]);
                        let fd = self.0.as_raw_fd();
                        unsafe { libc::write(fd, no.as_ptr().cast(), no.len()) };
                        continue;
                    }
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Err(_) => continue,
            }
        }
    }
}

impl AsyncWrite for Tun {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut guard = ready!(self.0.poll_write_ready(cx))?;
            match guard.try_io(|fd| {
                result(unsafe { libc::write(fd.as_raw_fd(), data.as_ptr().cast(), data.len()) })
            }) {
                Ok(n) => return Poll::Ready(n),
                Err(_) => continue,
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// A running engine; dropping it closes the tunnel.
pub struct Running {
    runtime: Option<tokio::runtime::Runtime>,
    pub engine: Arc<Engine>,
}

impl Running {
    pub fn start(fd: OwnedFd, config: Config) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("iolit")
            .enable_all()
            .build()?;
        let engine = Engine::new(config);
        let tun = {
            let _inside = runtime.enter();
            Tun::new(fd, engine.clone())?
        };
        runtime.spawn(run(tun, engine.clone()));
        let first = engine.clone();
        runtime.spawn(async move { probe::warm_up(&first).await });
        Ok(Self {
            runtime: Some(runtime),
            engine,
        })
    }

    pub fn wait<F: Future>(&self, work: F) -> Option<F::Output> {
        self.runtime.as_ref().map(|r| r.block_on(work))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

async fn run(tun: Tun, engine: Arc<Engine>) {
    let mut tcp = TcpConfig::default();
    tcp.timeout = Duration::from_secs(10 * 60);
    tcp.max_unacked_bytes = 512 * 1024;
    tcp.options = Some(vec![TcpOptions::MaximumSegmentSize(MTU - 40)]);
    let mut config = IpStackConfig::default();
    config
        .mtu_unchecked(MTU)
        .udp_timeout(Duration::from_secs(60))
        .with_tcp_config(tcp);
    let mut stack = IpStack::new(config, tun);
    loop {
        match stack.accept().await {
            Ok(IpStackStream::Tcp(client)) => {
                let (engine, to) = (engine.clone(), client.peer_addr());
                tokio::spawn(async move { engine.tcp(client, to).await });
            }
            Ok(IpStackStream::Udp(client)) => {
                let (engine, to) = (engine.clone(), client.peer_addr());
                tokio::spawn(async move { engine.udp(client, to).await });
            }
            Ok(_) => {}
            Err(e) => {
                engine.note(format!("туннель закрыт: {e}"));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_quic_and_nothing_else() {
        let mut packet = vec![0x45, 0, 0, 32, 0, 0, 0x40, 0, 64, 17, 0, 0];
        packet.extend_from_slice(&[10, 111, 222, 1, 142, 250, 1, 2]);
        packet.extend_from_slice(&[0xc0, 0, 1, 187, 0, 12, 0, 0, 1, 2, 3, 4]);
        assert_eq!(quic(&packet), Some(Ipv4Addr::new(142, 250, 1, 2)));
        for (at, value) in [(0, 0x65), (7, 1), (9, 6), (23, 53)] {
            let mut other = packet.clone();
            other[at] = value;
            assert_eq!(quic(&other), None);
        }
        for cut in 0..28 {
            assert_eq!(quic(&packet[..cut]), None);
        }
        let no = refusal(&packet);
        assert_eq!((no.len(), no[3], no[9]), (56, 56, 1));
        assert_eq!(no[12..20], [142, 250, 1, 2, 10, 111, 222, 1]);
        assert_eq!(no[20..22], [3, 3]);
        assert_eq!(no[28..], packet[..28]);
        for part in [&no[..20], &no[20..]] {
            let sum: u32 = part
                .chunks(2)
                .map(|two| u32::from(u16::from_be_bytes([two[0], two[1]])))
                .sum();
            assert_eq!((sum & 0xffff) + (sum >> 16), 0xffff);
        }
    }
}
