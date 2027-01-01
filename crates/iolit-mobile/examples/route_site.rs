//! The far end of `scripts/check_android_route.sh`: prints the site name it
//! was asked for and answers like a TLS 1.3 server.
//! Usage: `route_site <address:port>`.
#[cfg(unix)]
mod unix {
    use iolit_mobile::hello;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    /// The handshake put back together from one or more TLS records.
    fn handshake(data: &[u8]) -> Option<Vec<u8>> {
        let (mut body, mut rest) = (Vec::new(), data);
        loop {
            let len = hello::record_len(rest).filter(|len| *len <= rest.len() && *len > 5)?;
            body.extend_from_slice(&rest[5..len]);
            rest = &rest[len..];
            let want = 4 + usize::from(u16::from_be_bytes([*body.get(2)?, *body.get(3)?]));
            if body.len() >= want {
                let mut whole = vec![22, 3, 1];
                whole.extend_from_slice(&(want as u16).to_be_bytes());
                whole.extend_from_slice(&body[..want]);
                return Some(whole);
            }
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let site = TcpListener::bind(&args[1]).expect("bind");
        for peer in site.incoming().flatten() {
            std::thread::spawn(move || {
                let mut peer = peer;
                let _ = peer.set_read_timeout(Some(Duration::from_secs(5)));
                let (mut got, mut part) = (Vec::new(), [0; 4096]);
                while let Ok(n @ 1..) = peer.read(&mut part) {
                    got.extend_from_slice(&part[..n]);
                    if let Some(whole) = handshake(&got) {
                        let seen = hello::sni(&whole)
                            .map(|at| String::from_utf8_lossy(&whole[at]).into_owned());
                        println!("site got {seen:?}");
                        let id = hello::session(&whole);
                        let mut answer = vec![
                            22,
                            3,
                            3,
                            0,
                            (41 + id.len()) as u8,
                            2,
                            0,
                            0,
                            (37 + id.len()) as u8,
                            3,
                            3,
                        ];
                        answer.extend_from_slice(&[7; 32]);
                        answer.push(id.len() as u8);
                        answer.extend_from_slice(id);
                        answer.extend_from_slice(&[0x13, 1, 0]);
                        let _ = peer.write_all(&answer);
                        std::thread::sleep(Duration::from_secs(1));
                        return;
                    }
                }
            });
        }
    }
}

#[cfg(unix)]
fn main() {
    unix::main();
}

#[cfg(not(unix))]
fn main() {}
