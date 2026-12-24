//! OctoPrint, PrusaLink and Moonraker, which announce themselves with DNS-SD. Orca: Bonjour.cpp, BonjourDialog.cpp

use std::io;

use futures_util::StreamExt;
use futures_util::stream::SelectAll;
use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent, instance_name_unescaped};
use tokio::sync::mpsc;

use super::Found;
use crate::net::url_host;
use crate::printer::HostKind;
use crate::status::device_text;

const OCTOPRINT: &str = "_octoprint._tcp.local.";
const MOONRAKER: &str = "_moonraker._tcp.local.";

/// Stops the daemon's thread when the search is dropped.
struct Daemon(ServiceDaemon);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub async fn run(sender: mpsc::Sender<Found>) -> io::Result<()> {
    let daemon = Daemon(ServiceDaemon::new().map_err(io::Error::other)?);
    let mut events = SelectAll::new();
    for service in [OCTOPRINT, MOONRAKER] {
        events.push(daemon.0.browse(service).map_err(io::Error::other)?.into_stream());
    }
    while let Some(event) = events.next().await {
        if let ServiceEvent::ServiceResolved(service) = event
            && let Some(found) = read(&service)
            && sender.send(found).await.is_err()
        {
            break;
        }
    }
    Ok(())
}

fn read(service: &ResolvedService) -> Option<Found> {
    let text = |key: &str| service.get_property_val_str(key).map(device_text).unwrap_or_default();
    // IPv4 first: many firmwares do not listen on the IPv6 address their system announces.
    let v4 = service.get_addresses_v4().into_iter().min().map(|ip| ip.to_string());
    let host = v4.or_else(|| service.get_addresses().iter().map(|ip| ip.to_ip_addr().to_string()).min())?;
    let path = if service.ty_domain == MOONRAKER { text("route_prefix") } else { text("path") };
    Some(Found {
        model: text("model"),
        firmware: text("version"),
        ..Found::new(
            if service.ty_domain == MOONRAKER { HostKind::Moonraker } else { HostKind::OctoPrint },
            device_text(&instance_name_unescaped(&service.fullname)),
            address(&host, service.port, &path),
        )
    })
}

/// Orca: Bonjour.cpp::BonjourReply::BonjourReply
fn address(host: &str, port: u16, path: &str) -> String {
    let mut address = if port == 443 { "https://".to_owned() } else { String::new() };
    address += &url_host(host);
    if port != 80 && port != 443 {
        address += &format!(":{port}");
    }
    let path = path.trim_matches('/');
    if !path.is_empty() {
        address += &format!("/{path}");
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_as_short_as_possible() {
        assert_eq!(address("10.0.0.2", 80, "/"), "10.0.0.2");
        assert_eq!(address("10.0.0.2", 5000, "/octo/"), "10.0.0.2:5000/octo");
        assert_eq!(address("fe80::1", 443, ""), "https://[fe80::1]");
    }

    #[test]
    fn announcements_become_printers() {
        let properties = [("path", "/"), ("version", "1.10\n"), ("model", "MK4")];
        let service = |ty, port| {
            mdns_sd::ServiceInfo::new(ty, "Prusa MK4", "mk4.local.", "10.0.0.9", port, &properties[..])
                .unwrap()
                .as_resolved_service()
        };
        let found = read(&service(OCTOPRINT, 80)).unwrap();
        assert_eq!((found.name.as_str(), found.address.as_str()), ("Prusa MK4", "10.0.0.9"));
        assert_eq!((found.model.as_str(), found.firmware.as_str()), ("MK4", "1.10"));
        let found = read(&service(MOONRAKER, 7125)).unwrap();
        assert_eq!((found.kind, found.address.as_str()), (HostKind::Moonraker, "10.0.0.9:7125"));
    }
}
