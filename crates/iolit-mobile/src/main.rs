//! Tries every strategy on a site from a terminal, without root:
//! `iolit-mobile-probe www.youtube.com [address:port]`.
#[cfg(unix)]
mod unix {
    use iolit_mobile::{
        engine::{Config, Engine},
        probe,
        strategy::ALL,
    };
    use std::{net::SocketAddr, sync::Arc};

    #[tokio::main]
    pub async fn main() -> anyhow::Result<()> {
        let mut args = std::env::args().skip(1);
        let engine = Engine::new(Config::default());
        let Some(host) = args.next() else {
            for r in probe::run(&engine).await {
                println!(
                    "{:<14} {} {} мс {}",
                    r.name,
                    if r.ok { "да " } else { "нет" },
                    r.ms,
                    r.detail
                );
            }
            engine.status().log.iter().for_each(|l| println!("{l}"));
            return Ok(());
        };
        let to: SocketAddr = match args.next() {
            Some(address) => address.parse()?,
            None => (
                probe::resolve(&engine, &host)
                    .await
                    .ok_or_else(|| anyhow::anyhow!("адрес не найден"))?,
                443,
            )
                .into(),
        };
        for (i, s) in ALL.iter().enumerate() {
            let mut tls = rustls::ClientConnection::new(
                Arc::new(probe::tls_config()),
                host.clone().try_into()?,
            )?;
            let mut hello = Vec::new();
            tls.write_tls(&mut hello)?;
            match engine.try_one(i, to, &hello).await {
                Ok(first) => println!("{:<16} ответил, {} байт", s.id, first.len()),
                Err(why) => println!("{:<16} {why}", s.id),
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    unix::main()
}

#[cfg(not(unix))]
fn main() {}
