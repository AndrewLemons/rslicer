//! Bambu Lab printers announce themselves with SSDP messages on a port of their own.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::Found;
use crate::bambu::Model;
use crate::printer::HostKind;
use crate::status::device_text;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
/// Printers broadcast to 2021; older firmware used 1990.
const PORTS: [u16; 2] = [2021, 1990];
const SERVICE: &str = "urn:bambulab-com:device:3dprinter:1";
const REPEAT: Duration = Duration::from_secs(3);

pub async fn run(sender: mpsc::Sender<Found>) -> io::Result<()> {
    let addresses = super::local_addresses();
    let mut tasks = JoinSet::new();
    let mut failure = None;
    for port in PORTS {
        match super::shared_socket(Ipv4Addr::UNSPECIFIED, port) {
            Ok(socket) => {
                for address in &addresses {
                    let _ = socket.join_multicast_v4(GROUP, *address);
                }
                tasks.spawn(listen(socket, None, sender.clone()));
            }
            Err(error) => failure = Some(error),
        }
    }
    for address in addresses {
        if let Ok(socket) = UdpSocket::bind((address, 0)).await {
            tasks.spawn(listen(socket, Some(REPEAT), sender.clone()));
        }
    }
    if let Some(error) = failure.filter(|_| tasks.is_empty()) {
        return Err(error);
    }
    tasks.join_all().await;
    Ok(())
}

/// Reads announcements and, with `ask`, also requests them.
async fn listen(socket: UdpSocket, ask: Option<Duration>, sender: mpsc::Sender<Found>) {
    let mut buffer = vec![0; 2048];
    let mut repeat = tokio::time::interval(ask.unwrap_or(REPEAT));
    loop {
        tokio::select! {
            _ = repeat.tick(), if ask.is_some() => for port in PORTS {
                let question = format!(
                    "M-SEARCH * HTTP/1.1\r\nHOST: {GROUP}:{port}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {SERVICE}\r\n\r\n"
                );
                let _ = socket.send_to(question.as_bytes(), SocketAddrV4::new(GROUP, port)).await;
            },
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, from)) = received else { continue };
                if let Some(found) = read(&buffer[..length], &from.ip().to_string())
                    && sender.send(found).await.is_err()
                {
                    return;
                }
            }
        }
    }
}

fn read(packet: &[u8], from: &str) -> Option<Found> {
    let text = String::from_utf8_lossy(packet);
    let header = |name: &str| {
        let lines = text.lines().filter_map(|line| line.split_once(':'));
        let mut values =
            lines.filter(|(key, _)| key.trim().eq_ignore_ascii_case(name)).map(|(_, value)| value);
        values.next().map(device_text).unwrap_or_default()
    };
    if text.starts_with("M-SEARCH") || ![header("NT"), header("ST")].iter().any(|service| service == SERVICE)
    {
        return None;
    }
    let serial = header("USN");
    if serial.is_empty() {
        return None;
    }
    // The printer's own idea of its address wins, unless it is not an address.
    let location = header("Location");
    let address = if location.parse::<Ipv4Addr>().is_ok() { location } else { from.to_owned() };
    let model = header("DevModel.bambu.com");
    let name = header("DevName.bambu.com");
    Some(Found {
        kind: HostKind::BambuLan,
        name: if name.is_empty() { Model::new(&model).name().to_owned() } else { name },
        address,
        serial,
        model,
        firmware: header("DevVersion.bambu.com"),
        lan_only: match header("DevConnect.bambu.com").as_str() {
            "lan" | "farm" => Some(true),
            "cloud" => Some(false),
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTIFY: &str = "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nServer: UPnP/1.0\r\n\
        Location: 192.168.1.40\r\nNT: urn:bambulab-com:device:3dprinter:1\r\nUSN: 01P00A000000000\r\n\
        DevModel.bambu.com: C12\r\nDevName.bambu.com: Workshop\r\nDevSignal.bambu.com: -52\r\n\
        DevConnect.bambu.com: lan\r\nDevVersion.bambu.com: 01.07.00.00\r\n\r\n";

    #[test]
    fn announcements_become_printers() {
        let found = read(NOTIFY.as_bytes(), "192.168.1.9").unwrap();
        assert_eq!(
            found,
            Found {
                kind: HostKind::BambuLan,
                name: "Workshop".into(),
                address: "192.168.1.40".into(),
                serial: "01P00A000000000".into(),
                model: "C12".into(),
                firmware: "01.07.00.00".into(),
                lan_only: Some(true),
            }
        );
        let elsewhere = NOTIFY.replace("192.168.1.40", "http://evil/").replace("Workshop", "");
        let found = read(elsewhere.as_bytes(), "192.168.1.9").unwrap();
        assert_eq!((found.address.as_str(), found.name.as_str()), ("192.168.1.9", "Bambu Lab P1S"));
    }

    #[test]
    fn other_devices_are_ignored() {
        for text in ["", "NOTIFY * HTTP/1.1\r\nNT: upnp:rootdevice\r\nUSN: x\r\n", "M-SEARCH * HTTP/1.1\r\n"]
        {
            assert_eq!(read(text.as_bytes(), "10.0.0.1"), None);
        }
        assert_eq!(read(NOTIFY.replace("USN", "X").as_bytes(), "10.0.0.1"), None);
        assert_eq!(read(&[0xff; 100], "10.0.0.1"), None);
    }

    #[tokio::test]
    async fn announcements_are_received() {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let (sender, mut found) = mpsc::channel(4);
        let task = tokio::spawn(listen(socket, None, sender));
        let printer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        printer.send_to(b"noise", address).await.unwrap();
        printer.send_to(NOTIFY.as_bytes(), address).await.unwrap();
        assert_eq!(found.recv().await.unwrap().serial, "01P00A000000000");
        task.abort();
    }
}
