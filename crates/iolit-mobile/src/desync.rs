//! Sends the first data of a connection the way a strategy asks.
use crate::{
    hello,
    strategy::{Send, Strategy},
};
use std::{
    io,
    os::fd::{AsRawFd, RawFd},
    time::Duration,
};
use tokio::net::TcpStream;

/// Waiting for the kernel to hand data to the network, in total.
const DRAIN: Duration = Duration::from_millis(300);

fn check(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn set_ttl(fd: RawFd, ttl: libc::c_int) -> io::Result<()> {
    check(unsafe {
        libc::setsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_TTL,
            (&raw const ttl).cast(),
            size_of_val(&ttl) as _,
        )
    })
}

fn ttl(fd: RawFd) -> io::Result<libc::c_int> {
    let (mut ttl, mut len) = (0, size_of::<libc::c_int>() as libc::socklen_t);
    check(unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_TTL,
            (&raw mut ttl).cast(),
            &mut len,
        )
    })?;
    Ok(ttl)
}

/// The usual TTL comes back even when sending fails or the task is dropped.
struct Ttl(RawFd, libc::c_int);
impl Ttl {
    fn lower(fd: RawFd, to: u8) -> io::Result<Self> {
        let guard = Self(fd, ttl(fd)?);
        set_ttl(fd, to.into())?;
        Ok(guard)
    }
}
impl Drop for Ttl {
    fn drop(&mut self) {
        let _ = set_ttl(self.0, self.1);
    }
}

/// Bytes the kernel has accepted and not put on the network yet. Read from
/// `TCP_INFO`: Android forbids apps the `SIOCOUTQNSD` call.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn unsent(fd: RawFd) -> Option<u32> {
    /// `tcpi_notsent_bytes` in `struct tcp_info`, Linux 4.6 and later.
    const NOT_SENT: usize = 144;
    let mut info = [0u8; 256];
    let mut len = info.len() as libc::socklen_t;
    check(unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            info.as_mut_ptr().cast(),
            &mut len,
        )
    })
    .ok()?;
    let field = info[..len as usize].get(NOT_SENT..NOT_SENT + 4)?;
    Some(u32::from_ne_bytes(field.try_into().ok()?))
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn unsent(_: RawFd) -> Option<u32> {
    None
}

async fn drained(fd: RawFd) -> io::Result<()> {
    let end = tokio::time::Instant::now() + DRAIN;
    let rest = loop {
        match unsent(fd) {
            // The driver may still hold the last packet.
            Some(0) => break 3,
            None => break 15,
            Some(_) if tokio::time::Instant::now() > end => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Some(_) => tokio::time::sleep(Duration::from_millis(1)).await,
        }
    };
    tokio::time::sleep(Duration::from_millis(rest)).await;
    Ok(())
}

async fn write_all(stream: &TcpStream, mut data: &[u8], flags: libc::c_int) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    while !data.is_empty() {
        stream.writable().await?;
        let sent = stream.try_io(tokio::io::Interest::WRITABLE, || {
            let n = unsafe {
                libc::send(
                    fd,
                    data.as_ptr().cast(),
                    data.len(),
                    flags | libc::MSG_NOSIGNAL,
                )
            };
            usize::try_from(n).map_err(|_| io::Error::last_os_error())
        });
        match sent {
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Memory the kernel sends from without copying. What is written here after
/// the first transmission is what every retransmission carries.
#[cfg(any(target_os = "linux", target_os = "android"))]
mod shared {
    use super::*;
    use std::os::fd::{FromRawFd, OwnedFd};

    pub struct Pages {
        at: *mut libc::c_void,
        len: usize,
    }
    // Owned mapping, touched by one task at a time.
    unsafe impl std::marker::Send for Pages {}
    unsafe impl Sync for Pages {}

    impl Pages {
        pub fn new(data: &[u8]) -> io::Result<Self> {
            let at = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    data.len(),
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if at == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let pages = Self {
                at,
                len: data.len(),
            };
            pages.fill(data);
            Ok(pages)
        }

        pub fn fill(&self, data: &[u8]) {
            assert_eq!(data.len(), self.len);
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.at.cast(), self.len) }
        }

        pub async fn send(&self, stream: &TcpStream) -> io::Result<()> {
            let mut ends = [0; 2];
            check(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) })?;
            let (read, write) =
                unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
            let queued = {
                let part = libc::iovec {
                    iov_base: self.at,
                    iov_len: self.len,
                };
                unsafe { libc::vmsplice(write.as_raw_fd(), &part, 1, 0) }
            };
            if queued < 0 {
                return Err(io::Error::last_os_error());
            }
            if queued as usize != self.len {
                return Err(io::ErrorKind::WriteZero.into());
            }
            let mut left = self.len;
            while left > 0 {
                stream.writable().await?;
                let sent = stream.try_io(tokio::io::Interest::WRITABLE, || {
                    let n = unsafe {
                        libc::splice(
                            read.as_raw_fd(),
                            std::ptr::null_mut(),
                            stream.as_raw_fd(),
                            std::ptr::null_mut(),
                            left,
                            libc::SPLICE_F_NONBLOCK,
                        )
                    };
                    usize::try_from(n).map_err(|_| io::Error::last_os_error())
                });
                match sent {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => left -= n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }

    impl Drop for Pages {
        fn drop(&mut self) {
            // Packets still in flight hold the pages themselves.
            unsafe { libc::munmap(self.at, self.len) };
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
async fn fake(stream: &TcpStream, decoy: &[u8], real: &[u8], ttl: u8) -> io::Result<()> {
    let pages = shared::Pages::new(decoy)?;
    let low = Ttl::lower(stream.as_raw_fd(), ttl)?;
    pages.send(stream).await?;
    drained(stream.as_raw_fd()).await?;
    pages.fill(real);
    drop(low);
    Ok(())
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
async fn fake(_: &TcpStream, _: &[u8], _: &[u8], _: u8) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Sends a whole ClientHello. `data` must hold a server name. Returns the
/// session id of the decoy: a site that repeats it has received the decoy.
pub async fn send_hello(
    stream: &TcpStream,
    data: &[u8],
    strategy: &Strategy,
) -> io::Result<Vec<u8>> {
    let name = hello::sni(data).ok_or(io::ErrorKind::InvalidData)?;
    let _ = stream.set_nodelay(true);
    let decoy = hello::decoy(data, &name);
    let session = hello::session(&decoy).to_vec();
    let record = strategy.record.map(|at| at.place(data, &name));
    let cut = |bytes: &[u8]| record.and_then(|at| hello::split_record(bytes, at));
    let (real, decoy) = match (cut(data), cut(&decoy)) {
        (Some(real), Some(decoy)) => (real, decoy),
        _ => (data.to_vec(), decoy),
    };
    // A second record header in front of the place moves it by five bytes.
    let moved = |at: usize| match record {
        Some(r) if real.len() > data.len() && at >= r => at + 5,
        _ => at,
    };
    let fd = stream.as_raw_fd();
    let mut from = 0;
    for (at, how) in strategy.cuts {
        let to = moved(at.place(data, &name)).min(real.len());
        if to <= from {
            continue;
        }
        let part = &real[from..to];
        match how {
            Send::Split => {
                write_all(stream, part, 0).await?;
                drained(fd).await?;
            }
            Send::Disorder => {
                let low = Ttl::lower(fd, 1)?;
                write_all(stream, part, 0).await?;
                drained(fd).await?;
                drop(low);
            }
            Send::Fake { ttl } => fake(stream, &decoy[from..to], part, *ttl).await?,
            Send::Urgent => {
                write_all(stream, &[part, b"a"].concat(), libc::MSG_OOB).await?;
                drained(fd).await?;
            }
        }
        from = to;
    }
    write_all(stream, &real[from..], 0).await?;
    Ok(session)
}

/// Decoy datagrams that die on the way, before the first real one.
pub fn udp_decoys(socket: &tokio::net::UdpSocket, count: usize, ttl: u8) -> io::Result<()> {
    let mut decoy = [0u8; 1200];
    let _ = getrandom::fill(&mut decoy);
    // The first bytes of a QUIC version 1 Initial packet.
    decoy[..6].copy_from_slice(&[0xc3, 0, 0, 0, 1, 8]);
    let low = Ttl::lower(socket.as_raw_fd(), ttl)?;
    for _ in 0..count {
        let _ = socket.try_send(&decoy);
    }
    drop(low);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategy;
    use tokio::io::AsyncReadExt;

    /// Loopback has no routers, so nothing is lost: what the server reads must
    /// be the same handshake. Decoys need a real route, see the network test.
    #[tokio::test]
    async fn the_server_gets_the_whole_hello() {
        let data = hello::tests::client_hello("www.youtube.com");
        for s in strategy::ALL.iter().filter(|s| {
            !s.cuts
                .iter()
                .any(|(_, how)| matches!(how, Send::Fake { .. } | Send::Urgent))
        }) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (mut server, _) = listener.accept().await.unwrap();
            let before = ttl(client.as_raw_fd()).unwrap();
            send_hello(&client, &data, s).await.unwrap();
            assert_eq!(ttl(client.as_raw_fd()).unwrap(), before, "{}", s.id);
            drop(client);
            let mut got = Vec::new();
            server.read_to_end(&mut got).await.unwrap();
            let mut body = Vec::new();
            let mut rest = &got[..];
            while let Some(len) = hello::record_len(rest) {
                body.extend_from_slice(&rest[5..len]);
                rest = &rest[len..];
            }
            assert_eq!(body, data[5..], "{}", s.id);
        }
    }
}
