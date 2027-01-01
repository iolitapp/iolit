//! What can be done to a connection without root: only ordinary socket calls.
//! Techniques of zapret2 that need raw packets (`seqovl`, `badseq`, `badsum`)
//! are impossible here.
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// From the start of the data.
    Byte(usize),
    /// The middle of the word a filter looks for: `goog|levideo` in
    /// `rr1---sn-abc.googlevideo.com`.
    NameMiddle,
    /// Right after the site name.
    NameEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Send {
    /// A separate TCP segment.
    Split,
    /// Lost on the first router and sent again after the rest.
    Disorder,
    /// A decoy that dies on the way; the kernel then repeats the real bytes.
    Fake { ttl: u8 },
    /// With one urgent byte that the server throws away.
    Urgent,
}

#[derive(Debug, Clone, Copy)]
pub struct Strategy {
    pub id: &'static str,
    /// Cut the TLS record itself in two here.
    pub record: Option<At>,
    /// The data up to each place goes out in the given way, the rest plainly.
    pub cuts: &'static [(At, Send)],
}

/// Tried in this order: cheap ones first, then decoys for longer routes.
pub const ALL: &[Strategy] = &[
    Strategy {
        id: "disorder",
        record: None,
        cuts: &[(At::Byte(1), Send::Split), (At::NameMiddle, Send::Disorder)],
    },
    Strategy {
        id: "record-disorder",
        record: Some(At::NameMiddle),
        cuts: &[(At::Byte(1), Send::Split), (At::NameMiddle, Send::Disorder)],
    },
    Strategy {
        id: "fake-4",
        record: None,
        cuts: &[(At::NameEnd, Send::Fake { ttl: 4 })],
    },
    Strategy {
        id: "fake-6",
        record: None,
        cuts: &[(At::NameEnd, Send::Fake { ttl: 6 })],
    },
    Strategy {
        id: "fake-8-record",
        record: Some(At::NameMiddle),
        cuts: &[(At::NameEnd, Send::Fake { ttl: 8 })],
    },
    Strategy {
        id: "fake-3",
        record: None,
        cuts: &[(At::NameEnd, Send::Fake { ttl: 3 })],
    },
    Strategy {
        id: "urgent-disorder",
        record: None,
        cuts: &[
            (At::Byte(1), Send::Urgent),
            (At::NameMiddle, Send::Disorder),
        ],
    },
    Strategy {
        id: "record-split",
        record: Some(At::NameMiddle),
        cuts: &[(At::Byte(1), Send::Split), (At::NameMiddle, Send::Split)],
    },
    Strategy {
        id: "plain",
        record: None,
        cuts: &[],
    },
];

pub fn index(id: &str) -> Option<usize> {
    ALL.iter().position(|s| s.id == id)
}

impl At {
    pub fn place(self, data: &[u8], name: &Range<usize>) -> usize {
        match self {
            At::Byte(n) => n,
            At::NameMiddle => {
                let host = &data[name.clone()];
                let dot = |before: usize| host[..before].iter().rposition(|b| *b == b'.');
                let end = dot(host.len()).unwrap_or(host.len());
                let start = dot(end).map_or(0, |at| at + 1);
                name.start + start + ((end - start) / 2).max(1)
            }
            At::NameEnd => name.end,
        }
    }
}

/// A service whose connections are changed; everything else passes untouched.
pub struct Service {
    pub id: &'static str,
    pub domains: &'static [&'static str],
}

pub const YOUTUBE: usize = 0;
pub const DISCORD: usize = 1;
pub const DNS: usize = 2;
pub const CUSTOM: usize = 3;

pub const SERVICES: [Service; 4] = [
    Service {
        id: "youtube",
        domains: &[
            "youtube.com",
            "youtu.be",
            "googlevideo.com",
            "ytimg.com",
            "ggpht.com",
            "youtube-nocookie.com",
            "youtubekids.com",
            "youtubei.googleapis.com",
            "youtube.googleapis.com",
            "jnn-pa.googleapis.com",
        ],
    },
    Service {
        id: "discord",
        domains: &[
            "discord.com",
            "discord.gg",
            "discordapp.com",
            "discordapp.net",
            "discord.media",
            "discordcdn.com",
            "discord.dev",
            "discordstatus.com",
        ],
    },
    Service {
        id: "dns",
        domains: &["cloudflare-dns.com", "dns.google"],
    },
    Service {
        id: "custom",
        domains: &[],
    },
];

fn within(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// The service `host` belongs to; `custom` are the user's own sites.
pub fn service_of(host: &str, custom: &[String]) -> Option<usize> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    SERVICES
        .iter()
        .position(|s| s.domains.iter().any(|d| within(&host, d)))
        .or_else(|| custom.iter().any(|d| within(&host, d)).then_some(CUSTOM))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdomains_match_and_lookalikes_do_not() {
        assert_eq!(
            service_of("rr1---sn-abc.googlevideo.com", &[]),
            Some(YOUTUBE)
        );
        assert_eq!(service_of("WWW.YouTube.com.", &[]), Some(YOUTUBE));
        assert_eq!(service_of("gateway.discord.gg", &[]), Some(DISCORD));
        assert_eq!(service_of("notyoutube.com", &[]), None);
        assert_eq!(service_of("youtube.com.evil.net", &[]), None);
        assert_eq!(
            service_of("a.example.org", &["example.org".into()]),
            Some(CUSTOM)
        );
    }

    #[test]
    fn the_cut_falls_into_the_word_filters_look_for() {
        let cut = |host: &str| {
            let at = At::NameMiddle.place(host.as_bytes(), &(0..host.len()));
            format!("{}|{}", &host[..at], &host[at..])
        };
        assert_eq!(
            cut("rr1---sn-abcdef-xyz.googlevideo.com"),
            "rr1---sn-abcdef-xyz.googl|evideo.com"
        );
        assert_eq!(cut("youtu.be"), "yo|utu.be");
        assert_eq!(cut("a.b"), "a|.b");
        assert_eq!(cut("localhost"), "loca|lhost");
    }

    #[test]
    fn ids_are_unique() {
        for (i, s) in ALL.iter().enumerate() {
            assert_eq!(index(s.id), Some(i));
        }
    }
}
