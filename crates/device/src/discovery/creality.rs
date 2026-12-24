//! Creality printers announce a service type of their own, `_Creality-<id>._udp.local`, which has to be found by
//! asking for all types. Orca: CrealityHostDiscovery.cpp, cxmdns.cpp

use std::collections::HashSet;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::Found;
use crate::hosts::creality::cfs_model_name;
use crate::http::{Http, Request};
use crate::printer::HostKind;
use crate::status::device_text;
use crate::tls::{Tls, Trust};

const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const REPEAT: Duration = Duration::from_secs(3);
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// "Which service types are there?", asking for answers to our own port.
const QUESTION: &[u8] =
    b"\0\0\0\0\0\x01\0\0\0\0\0\0\x09_services\x07_dns-sd\x04_udp\x05local\0\0\x0c\x80\x01";

pub async fn run(sender: mpsc::Sender<Found>) -> io::Result<()> {
    let http = Http::new(Tls::new(&Trust::default()).map_err(io::Error::other)?).map_err(io::Error::other)?;
    let (answers, mut received) = mpsc::channel(16);
    let mut tasks = JoinSet::new();
    for address in super::local_addresses() {
        // One socket per network, since a multicast leaves through one interface only.
        if let Ok(socket) = UdpSocket::bind((address, 0)).await {
            tasks.spawn(ask(socket, answers.clone()));
        }
    }
    drop(answers);
    let mut seen = HashSet::new();
    let mut probes = JoinSet::new();
    while let Some((ip, id)) = received.recv().await {
        if seen.len() < super::MAX_FOUND && seen.insert(ip) {
            let (http, sender) = (http.clone(), sender.clone());
            probes.spawn(async move {
                let _ = sender.send(probe(&http, &ip.to_string(), &id).await).await;
            });
        }
    }
    Ok(())
}

async fn ask(socket: UdpSocket, answers: mpsc::Sender<(Ipv4Addr, String)>) {
    let mut buffer = vec![0; 9000];
    let mut repeat = tokio::time::interval(REPEAT);
    loop {
        tokio::select! {
            _ = repeat.tick() => {
                let _ = socket.send_to(QUESTION, MDNS).await;
            }
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, std::net::SocketAddr::V4(from))) = received else { continue };
                if let Some(id) = service_id(&buffer[..length])
                    && answers.send((*from.ip(), id)).await.is_err()
                {
                    return;
                }
            }
        }
    }
}

/// The part after the dash of a service type `_Creality-…` in a DNS answer.
fn service_id(packet: &[u8]) -> Option<String> {
    // Only answers count, not other programs' questions.
    if packet.len() < 12 || packet[2] & 0x80 == 0 {
        return None;
    }
    // Names are stored as length and text, so there is no need to understand the records around them.
    const PREFIX: usize = "_creality".len();
    let at = packet.windows(PREFIX).position(|window| window.eq_ignore_ascii_case(b"_creality"))?;
    let label = packet.get(at..at + *packet.get(at.checked_sub(1)?)? as usize)?;
    let id = std::str::from_utf8(label.get(PREFIX..)?).ok()?;
    Some(device_text(id.trim_start_matches('-')))
}

async fn probe(http: &Http, address: &str, id: &str) -> Found {
    let info = http.send(Request::get(format!("http://{address}/info")).timeout(PROBE_TIMEOUT)).await;
    let info = info.and_then(|answer| answer.json()).unwrap_or_default();
    let field =
        |name: &str| info.get(name).and_then(|value| value.as_str()).map(device_text).unwrap_or_default();
    let model = field("model");
    let suffix = id.char_indices().rev().nth(3).map_or(id, |(start, _)| &id[start..]);
    let name = cfs_model_name(&model).unwrap_or(if model.is_empty() { "Creality" } else { &model });
    let name = if suffix.is_empty() { name.to_owned() } else { format!("{name}-{suffix}") };
    Found { serial: field("mac"), model, ..Found::new(HostKind::CrealityPrint, name, address.to_owned()) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mock::{HttpMock, Reply};

    #[test]
    fn service_types_are_found_in_answers() {
        let mut answer = QUESTION.to_vec();
        assert_eq!(service_id(&answer), None);
        answer[2] = 0x84;
        assert_eq!(service_id(&answer), None);
        answer.extend(b"\x18_Creality-543324280CDB19\x04_udp\xc0\x20");
        assert_eq!(service_id(&answer).as_deref(), Some("543324280CDB19"));
        // A length that points outside of the packet.
        answer.truncate(QUESTION.len() + 12);
        assert_eq!(service_id(&answer), None);
    }

    #[tokio::test]
    async fn the_model_is_asked_for() {
        let info = serde_json::json!({"model": "F008", "mac": "AABB"});
        let http_mock = HttpMock::start(Arc::new(move |_| Reply::json(info.clone()))).await;
        let http = Http::new(Tls::new(&Trust::default()).unwrap()).unwrap();
        let found = probe(&http, &http_mock.address(), "543324280CDB19").await;
        assert_eq!(
            (found.name.as_str(), found.model.as_str(), found.serial.as_str()),
            ("K2 Plus-DB19", "F008", "AABB")
        );
        assert_eq!(http_mock.requests()[0].target, "/info");
        // An unreachable web interface does not hide the printer.
        let broken = HttpMock::start(Arc::new(|_| Reply::Drop)).await;
        assert_eq!(probe(&http, &broken.address(), "19").await.name, "Creality-19");
    }
}
