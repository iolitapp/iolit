//! Reading and rewriting a TLS ClientHello: where the site name sits, how to
//! cut the record in two and how to make a decoy of the same length.
use std::ops::Range;

/// Names a decoy may carry: short and open on Russian networks.
const DECOYS: [&str; 3] = ["vk.com", "ya.ru", "ok.ru"];

/// Length of the first TLS record with its header, once the header is there.
pub fn record_len(data: &[u8]) -> Option<usize> {
    (data.len() >= 5).then(|| 5 + usize::from(u16::from_be_bytes([data[3], data[4]])))
}

pub fn looks_like_hello(data: &[u8]) -> bool {
    data.first() == Some(&22) && data.get(1).is_none_or(|v| *v == 3)
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([
        *data.get(at)?,
        *data.get(at + 1)?,
    ])))
}

/// Where the server name is in a ClientHello that fits one TLS record.
pub fn sni(data: &[u8]) -> Option<Range<usize>> {
    if !looks_like_hello(data) || data.get(5) != Some(&1) {
        return None;
    }
    // Record 5, handshake 4, version 2, random 32.
    let mut at = 43;
    at += 1 + usize::from(*data.get(at)?);
    at += 2 + u16_at(data, at)?;
    at += 1 + usize::from(*data.get(at)?);
    let end = at + 2 + u16_at(data, at)?;
    at += 2;
    while at + 4 <= end {
        let (kind, len) = (u16_at(data, at)?, u16_at(data, at + 2)?);
        at += 4;
        if kind == 0 {
            // List length 2, name type 1, name length 2.
            let name = at + 5..at + 5 + u16_at(data, at + 3)?;
            return (name.end <= data.len() && name.end <= at + len && !name.is_empty())
                .then_some(name);
        }
        at += len;
    }
    None
}

/// The session id of a ClientHello or a ServerHello: in TLS 1.3 the site
/// repeats the one it was sent.
pub fn session(data: &[u8]) -> &[u8] {
    if !looks_like_hello(data) || !matches!(data.get(5), Some(1 | 2)) {
        return &[];
    }
    let len = data.get(43).map_or(0, |len| usize::from(*len));
    data.get(44..44 + len).unwrap_or_default()
}

/// The same bytes as two TLS records, cut at `at` of the original.
pub fn split_record(data: &[u8], at: usize) -> Option<Vec<u8>> {
    let len = record_len(data)?;
    if at <= 5 || at >= len || len > data.len() {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() + 5);
    for part in [&data[5..at], &data[at..len]] {
        out.extend_from_slice(&data[..3]);
        out.extend_from_slice(&(part.len() as u16).to_be_bytes());
        out.extend_from_slice(part);
    }
    out.extend_from_slice(&data[len..]);
    Some(out)
}

/// A decoy of exactly the same length: another site name, other random bytes.
pub fn decoy(data: &[u8], name: &Range<usize>) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut noise = [0u8; 32 + 256 + 32];
    let _ = getrandom::fill(&mut noise);
    if out.len() >= 43 {
        out[11..43].copy_from_slice(&noise[..32]);
    }
    // Another session id tells an answer to the decoy from a real one.
    let id = 44..44 + session(data).len().min(32);
    out[id.clone()].copy_from_slice(&noise[288..][..id.len()]);
    let base = DECOYS[usize::from(noise[0]) % DECOYS.len()].as_bytes();
    let slot = &mut out[name.clone()];
    for (i, byte) in slot.iter_mut().enumerate() {
        *byte = b'a' + noise[32 + i % 256] % 26;
    }
    if slot.len() >= base.len() {
        let from = slot.len() - base.len();
        slot[from..].copy_from_slice(base);
        if from > 0 {
            slot[from - 1] = b'.';
        }
        if from == 1 {
            // ".vk.com" is not a name.
            slot[0] = b'w';
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    pub(crate) fn client_hello(host: &str) -> Vec<u8> {
        let mut client = rustls::ClientConnection::new(
            Arc::new(crate::probe::tls_config()),
            host.to_owned().try_into().unwrap(),
        )
        .unwrap();
        let mut out = Vec::new();
        client.write_tls(&mut out).unwrap();
        out
    }

    #[test]
    fn finds_the_site_name() {
        let hello = client_hello("www.youtube.com");
        assert_eq!(&hello[sni(&hello).unwrap()], b"www.youtube.com");
        assert_eq!(record_len(&hello), Some(hello.len()));
    }

    #[test]
    fn broken_hellos_never_panic() {
        let hello = client_hello("discord.com");
        for cut in 0..hello.len() {
            let _ = sni(&hello[..cut]);
            let _ = split_record(&hello[..cut], cut / 2);
        }
        for at in 0..hello.len() {
            let mut bad = hello.clone();
            bad[at] = 0xff;
            let _ = sni(&bad);
        }
    }

    #[test]
    fn two_records_hold_the_same_handshake() {
        let hello = client_hello("www.youtube.com");
        let at = crate::strategy::At::NameMiddle.place(&hello, &sni(&hello).unwrap());
        let two = split_record(&hello, at).unwrap();
        let first = record_len(&two).unwrap();
        let second = record_len(&two[first..]).unwrap();
        assert_eq!(first + second, two.len());
        assert_eq!([&two[5..first], &two[first + 5..]].concat(), hello[5..]);
        assert!(!two.windows(11).any(|w| w == &b"youtube.com"[..]));
    }

    #[test]
    fn decoy_keeps_the_length_and_hides_the_name() {
        for host in ["www.youtube.com", "youtu.be", "a.co", "x.youtube.com"] {
            let hello = client_hello(host);
            let name = sni(&hello).unwrap();
            let fake = decoy(&hello, &name);
            assert_eq!(fake.len(), hello.len());
            assert_eq!(sni(&fake), Some(name.clone()));
            assert_ne!(&fake[name.clone()], host.as_bytes());
            assert_eq!(session(&fake).len(), 32);
            assert_ne!(session(&fake), session(&hello));
            assert!(fake[name.start] != b'.');
        }
    }
}
