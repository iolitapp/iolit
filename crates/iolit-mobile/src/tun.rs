//! The tunnel: packets of the phone in, connections out.
use crate::engine::{Config, Engine};
use ipstack::{IpStack, IpStackConfig, IpStackStream, TcpConfig, TcpOptions};
use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, unix::AsyncFd};

/// Must match `setMtu` of the Android service.
pub const MTU: u16 = 8500;

struct Tun(AsyncFd<OwnedFd>);

impl Tun {
    fn new(fd: OwnedFd) -> io::Result<Self> {
        let raw = fd.as_raw_fd();
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `OwnedFd` keeps the same descriptor open until it is dropped.
        Ok(Self(unsafe { AsyncFd::register(fd)? }))
    }
}

fn result(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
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
                    buf.advance(n?);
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
        let engine = Arc::new(Engine::new(config));
        let tun = {
            let _inside = runtime.enter();
            Tun::new(fd)?
        };
        runtime.spawn(run(tun, engine.clone()));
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
