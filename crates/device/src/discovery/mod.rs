//! Finds printers on the local network.
//!
//! Every maker announces its printers differently, so several searches run side by side. All of them only listen
//! and send the makers' own broadcast questions; no address range is scanned.

mod bambu;
mod creality;
mod flashforge;
mod zeroconf;

use std::collections::HashSet;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket as StdUdpSocket};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::printer::{HostKind, PrinterConfig};

/// More printers than this on one network are not listed, whatever claims to be there.
const MAX_FOUND: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: HostKind,
    pub name: String,
    /// Ready to be used as [`PrinterConfig::address`].
    pub address: String,
    pub serial: String,
    /// Model name or code as announced.
    pub model: String,
    pub firmware: String,
    /// Bambu printers: LAN Only Mode is on, so the printer is not bound to the maker's cloud.
    pub lan_only: Option<bool>,
}

impl Found {
    fn new(kind: HostKind, name: String, address: String) -> Self {
        let [serial, model, firmware] = [const { String::new() }; 3];
        Self { kind, name, address, serial, model, firmware, lan_only: None }
    }

    /// A connection with everything the announcement tells. Credentials are still missing.
    pub fn to_config(&self) -> PrinterConfig {
        PrinterConfig {
            name: self.name.clone(),
            kind: self.kind,
            address: self.address.clone(),
            serial: self.serial.clone(),
            model: self.model.clone(),
            ..PrinterConfig::default()
        }
    }
}

/// A running search. Dropping it stops all of its sockets.
pub struct Scan {
    found: mpsc::Receiver<Found>,
    seen: HashSet<(HostKind, String)>,
    _searches: JoinSet<()>,
}

impl Scan {
    /// The next printer, each reported once; `None` when the search is over.
    pub async fn next(&mut self) -> Option<Found> {
        while let Some(found) = self.found.recv().await {
            if self.seen.len() < MAX_FOUND && self.seen.insert((found.kind, found.address.clone())) {
                return Some(found);
            }
        }
        None
    }
}

/// Searches for `duration`; the slowest makers repeat their announcement every five seconds, so ten is a good value.
/// Must be called inside a tokio runtime.
pub fn scan(duration: Duration) -> Scan {
    let (sender, found) = mpsc::channel(64);
    let mut searches = JoinSet::new();
    fn search<F>(searches: &mut JoinSet<()>, name: &'static str, duration: Duration, work: F)
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        searches.spawn(async move {
            // One maker's port being taken by another program must not end the other searches.
            if let Ok(Err(error)) = tokio::time::timeout(duration, work).await {
                tracing::warn!(%error, name, "could not search for printers");
            }
        });
    }
    search(&mut searches, "mDNS", duration, zeroconf::run(sender.clone()));
    search(&mut searches, "Creality", duration, creality::run(sender.clone()));
    search(&mut searches, "Bambu Lab", duration, bambu::run(sender.clone()));
    search(&mut searches, "Flashforge", duration, flashforge::run(sender));
    Scan { found, seen: HashSet::new(), _searches: searches }
}

/// The computer's own IPv4 addresses on local networks.
fn local_addresses() -> Vec<Ipv4Addr> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let address = |interface: if_addrs::Interface| match interface.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    };
    interfaces.into_iter().filter_map(address).take(32).collect()
}

/// A UDP socket that shares its port with other programs, such as another slicer that is running.
fn shared_socket(address: Ipv4Addr, port: u16) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddrV4::new(address, port).into())?;
    UdpSocket::from_std(StdUdpSocket::from(socket))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn printers_are_reported_once() {
        let (sender, found) = mpsc::channel(8);
        let printer = |address: &str| Found::new(HostKind::OctoPrint, String::new(), address.into());
        for address in ["a", "b", "a"] {
            sender.send(printer(address)).await.unwrap();
        }
        drop(sender);
        let mut scan = Scan { found, seen: HashSet::new(), _searches: JoinSet::new() };
        assert_eq!(scan.next().await, Some(printer("a")));
        assert_eq!(scan.next().await, Some(printer("b")));
        assert_eq!(scan.next().await, None);
    }
}
