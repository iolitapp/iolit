//! Iolit for Android without root. `VpnService` hands over the packets of the
//! phone, a small TCP/IP stack turns them into connections, and the engine
//! opens the real ones itself, changing only the first message to blocked
//! services. Nothing goes to our servers.
#![cfg(unix)]
pub mod desync;
pub mod dns;
pub mod engine;
pub mod hello;
#[cfg(target_os = "android")]
mod jni;
pub mod probe;
pub mod strategy;
pub mod tun;
