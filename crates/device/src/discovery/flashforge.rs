//! Flashforge printers answer a broadcast. Orca: Flashforge.cpp::discover_printers

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::sync::mpsc;

use super::Found;
use crate::printer::HostKind;
use crate::status::device_text;

const PORT: u16 = 48899;
/// Printers answer to this port, whatever port the question came from.
const LISTEN_PORT: u16 = 18007;
const REPEAT: Duration = Duration::from_secs(3);
const QUESTION: [u8; 20] =
    [0x77, 0x77, 0x77, 0x2e, 0x75, 0x73, 0x72, 0x22, 0x65, 0x36, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const ANSWER_LENGTH: usize = 0xc4;
const SERIAL_AT: usize = 0x92;

pub async fn run(sender: mpsc::Sender<Found>) -> io::Result<()> {
    let socket = super::shared_socket(Ipv4Addr::UNSPECIFIED, LISTEN_PORT)?;
    socket.set_broadcast(true)?;
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for address in super::local_addresses() {
        let [a, b, c, _] = address.octets();
        targets.push(Ipv4Addr::new(a, b, c, 255));
    }
    targets.sort();
    targets.dedup();
    let mut buffer = vec![0; 2048];
    let mut repeat = tokio::time::interval(REPEAT);
    loop {
        tokio::select! {
            _ = repeat.tick() => for target in &targets {
                let _ = socket.send_to(&QUESTION, (*target, PORT)).await;
            },
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, from)) = received else { continue };
                if let Some(found) = read(&buffer[..length], from)
                    && sender.send(found).await.is_err()
                {
                    return Ok(());
                }
            }
        }
    }
}

/// Orca: Flashforge.cpp::parse_discovery_response
fn read(packet: &[u8], from: SocketAddr) -> Option<Found> {
    let text = |start: usize| {
        let field = packet.get(start..start + 32)?;
        Some(device_text(&String::from_utf8_lossy(field.split(|byte| *byte == 0).next()?)))
    };
    if packet.len() < ANSWER_LENGTH {
        return None;
    }
    let (name, serial) = (text(0)?, text(SERIAL_AT)?);
    if name.is_empty() && serial.is_empty() {
        return None;
    }
    let address = from.ip().to_string();
    let name = if name.is_empty() { format!("Flashforge {address}") } else { name };
    Some(Found { serial, ..Found::new(HostKind::Flashforge, name, address) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        let from = "10.0.0.7:48899".parse().unwrap();
        let mut packet = vec![0; ANSWER_LENGTH];
        assert_eq!(read(&packet, from), None);
        packet[..12].copy_from_slice(b"Adventurer 5");
        packet[SERIAL_AT..SERIAL_AT + 6].copy_from_slice(b"SN1234");
        let found = read(&packet, from).unwrap();
        assert_eq!((found.name.as_str(), found.serial.as_str()), ("Adventurer 5", "SN1234"));
        assert_eq!(found.address, "10.0.0.7");
        assert_eq!(read(&packet[..ANSWER_LENGTH - 1], from), None);
    }
}
