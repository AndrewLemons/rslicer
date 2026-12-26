//! Setting up a connection to a printer, or changing one: what is needed, what is kept, and whom to trust.

use rslicer_device::{Credentials, Error, HostKind, PrinterConfig, Secret, login};

use super::tone::Tone;

/// Printers of Bambu Lab whose screens have the same menus.
enum Family {
    P1,
    X1,
    A1,
    Newer,
    Unknown,
}

/// What was entered so far. It lives while the page is on show.
pub struct ConnectionForm {
    pub config: PrinterConfig,
    pub api_key: String,
    pub password: String,
    pub access_code: String,
    pub is_new: bool,
    /// Whether the printer said that it can be reached without a cloud.
    pub lan_only: Option<bool>,
    /// It announced itself, so all but its secret is known.
    pub is_found: bool,
    /// As it was before, of one that is being changed.
    pub(super) before: PrinterConfig,
}

impl ConnectionForm {
    pub(super) fn new(config: PrinterConfig) -> Self {
        let [api_key, password, access_code] = [const { String::new() }; 3];
        let before = config.clone();
        Self { config, api_key, password, access_code, is_new: true, lan_only: None, is_found: false, before }
    }

    pub fn title(&self) -> &str {
        match (self.is_new, self.config.name.as_str()) {
            (true, "") => "Add a printer",
            (_, name) => name,
        }
    }

    fn credentials(&self) -> Credentials {
        let trimmed = |text: &str| Secret::new(text.trim());
        let api_key = match self.config.kind {
            // What the user copies is the address the login ends on.
            HostKind::Obico => login::obico_token(self.api_key.trim()),
            _ => None,
        };
        Credentials {
            api_key: api_key.unwrap_or_else(|| trimmed(&self.api_key)),
            password: Secret::new(&*self.password),
            access_code: trimmed(&self.access_code),
        }
    }

    /// Takes over what a login brought.
    pub fn take_login(&mut self, user: String, key: &Secret) {
        self.config.user = user;
        match self.config.kind {
            HostKind::UltiMaker => self.password = key.expose().to_owned(),
            _ => self.api_key = key.expose().to_owned(),
        }
    }

    /// Whether the first step is to ask the printer for access.
    pub fn needs_login(&self) -> bool {
        self.config.kind.fields().login && self.is_new && self.api_key.is_empty() && self.password.is_empty()
    }

    /// Whether there is enough to try it. `is_elsewhere`: what is stored was for another address, see
    /// [`Workspace::is_elsewhere`](super::workspace::Workspace::is_elsewhere).
    pub fn is_complete(&self, is_elsewhere: bool) -> bool {
        let wanted = self.config.kind.fields();
        let keeps_secret = !self.is_new && !is_elsewhere;
        (!wanted.address || !self.config.address.trim().is_empty())
            && (!wanted.access_code || keeps_secret || !self.access_code.trim().is_empty())
    }

    /// Whether there is anything to save.
    pub fn is_changed(&self) -> bool {
        let secrets = [&self.api_key, &self.password, &self.access_code];
        self.is_new || self.config != self.before || secrets.iter().any(|secret| !secret.is_empty())
    }

    /// What an empty field for a secret stands for.
    pub fn kept(&self, is_elsewhere: bool) -> &'static str {
        match (self.is_new, is_elsewhere) {
            (true, _) => "",
            (_, true) => "Enter it again",
            _ => "Unchanged",
        }
    }

    /// Whether the user has to be told that stored secrets do not go to the new address.
    pub fn loses_secret(&self, is_elsewhere: bool) -> bool {
        let wanted = self.config.kind.fields();
        is_elsewhere && (wanted.access_code || wanted.user_password || wanted.password || wanted.api_key)
    }

    /// Whether the user can choose what kind of files the printer gets.
    pub fn chooses_files(&self) -> bool {
        !self.is_new && self.config.kind != HostKind::BambuLan && !self.config.kind.fields().login
    }

    /// LAN Only Mode is off, without which nothing works.
    pub fn is_shut(&self) -> bool {
        self.config.kind == HostKind::BambuLan && self.lan_only == Some(false)
    }

    /// Warns about printers that get their key or password without encryption.
    pub fn readable_by_others(&self) -> Option<&'static str> {
        readable_by_others(&self.config)
    }

    /// The way to the access code and to what has to be switched on, at the screen of this very model as far as it is known.
    pub fn directions(&self) -> Vec<&'static str> {
        if self.config.kind != HostKind::BambuLan {
            return Vec::new();
        }
        let family = match self.config.model.as_str() {
            "C11" | "C12" => Family::P1,
            "BL-P001" | "BL-P002" | "C13" => Family::X1,
            "N1" | "N2S" => Family::A1,
            "" => Family::Unknown,
            _ => Family::Newer,
        };
        let place = match family {
            Family::P1 => {
                "On the printer, open Settings and then Wi-Fi, which its screen calls WLAN. With newer firmware, it is \
                 Settings and then LAN Only Mode."
            }
            Family::X1 => {
                "On the printer, open Settings and then Network. With newer firmware, it is Settings and then LAN Only Mode."
            }
            Family::A1 | Family::Newer => "On the printer, open Settings and then LAN Only Mode.",
            Family::Unknown => {
                "On the printer, open Settings and then Wi-Fi (it may say WLAN), Network or LAN Only Mode, depending on the \
                 model."
            }
        };
        let mode = "Switch on LAN Only Mode, then Developer Mode. Only then the printer takes orders from rslicer. Bambu \
                    Handy and the cloud do not work in this mode.";
        let camera = "Switch on LAN Live View to see the camera.";
        let code = "The access code is on the same screen. Read it last: it can change with the mode.";
        let mut steps = vec![place, mode];
        // The others send video that cannot be shown yet.
        steps.extend(matches!(family, Family::P1 | Family::A1 | Family::Unknown).then_some(camera));
        steps.push(code);
        steps
    }

    /// What to try, without what slipped in while typing.
    pub fn filled_in(&self) -> (PrinterConfig, Credentials) {
        let mut config = self.config.clone();
        config.address = config.address.trim().into();
        config.serial = config.serial.trim().to_uppercase();
        (config, self.credentials())
    }
}

/// See [`ConnectionForm::readable_by_others`].
pub fn readable_by_others(config: &PrinterConfig) -> Option<&'static str> {
    let wanted = config.kind.fields();
    let some = |is_wanted: bool| Secret::new(if is_wanted { "any" } else { "" });
    let credentials = Credentials {
        api_key: some(wanted.api_key),
        password: some(wanted.password || wanted.user_password),
        access_code: some(wanted.access_code),
    };
    config.sends_credentials_in_clear(&credentials).then_some(match config.kind {
        HostKind::Flashforge => "The check code is sent unencrypted: others in your network could read it.",
        _ => {
            "Unless the address begins with https://, keys and passwords are sent unencrypted: others in your network \
             could read them."
        }
    })
}

/// Asks whether a printer is the one that the user means. This stands alone: it must not be overlooked or answered in passing.
#[derive(Clone, PartialEq, Debug)]
pub struct CertificateQuestion {
    pub tone: Tone,
    pub title: &'static str,
    /// Whom the certificate is for, with a word for what that is.
    pub holder: String,
    pub holder_label: &'static str,
    pub details: String,
    pub advice: &'static str,
    /// The button that agrees. Absent if it certainly is another printer.
    pub accept: Option<&'static str>,
    pub is_change: bool,
}

impl CertificateQuestion {
    /// `None` for errors that are not about a certificate.
    pub fn of(error: &Error, config: &PrinterConfig) -> Option<Self> {
        let (certificate, is_change) = match error {
            Error::UntrustedCertificate(certificate) => (certificate, false),
            Error::CertificateChanged(certificate) => (certificate, true),
            _ => return None,
        };
        // Bambu Lab's certificates are made out to the serial number.
        let holder = certificate.subject.split(',').find_map(|part| part.trim().strip_prefix("CN="));
        let holder = holder.unwrap_or(&certificate.subject).trim().to_owned();
        let is_bambu = config.kind == HostKind::BambuLan;
        let serial = config.serial.trim();
        let matches = is_bambu && !serial.is_empty() && serial.eq_ignore_ascii_case(&holder);
        let differs = is_bambu && !serial.is_empty() && !matches;
        let title = match (is_change, differs) {
            (_, true) => "This is another printer than the one you entered.",
            (true, _) => {
                "The printer identifies itself differently than before. That is normal after a repair or a reset. Otherwise \
                 someone could be intercepting the connection."
            }
            _ => "Is this your printer?",
        };
        let advice = match (differs, is_bambu) {
            (true, _) => "Go back and choose the right one, or correct the serial number.",
            (_, true) => {
                "Compare the serial number with the one on its screen or label. Your access code is only sent after you \
                 agree."
            }
            _ => "Go on only if you are on your own network. Your password is only sent after you agree.",
        };
        Some(Self {
            tone: if is_change || differs { Tone::Danger } else { Tone::Active },
            title,
            holder,
            holder_label: if is_bambu { "Serial number" } else { "It calls itself" },
            details: format!(
                "Valid from {} to {}\nSHA-256 {}",
                certificate.not_before, certificate.not_after, certificate.fingerprint
            ),
            advice,
            accept: (!differs).then_some(if is_change {
                "Trust the new certificate"
            } else {
                "Yes, connect"
            }),
            is_change,
        })
    }

    /// Whether something is not as it should be, beyond the question itself.
    pub fn is_risky(&self) -> bool {
        self.tone == Tone::Danger
    }

    /// Trusts the certificate in question from now on.
    pub fn agree(error: &Error, config: &mut PrinterConfig) {
        if let Error::UntrustedCertificate(certificate) | Error::CertificateChanged(certificate) = error {
            config.trust.pins = vec![certificate.fingerprint];
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_device::CertificateInfo;

    use super::*;
    use crate::printers::pretend;

    fn form(kind: HostKind, address: &str) -> ConnectionForm {
        ConnectionForm::new(PrinterConfig { kind, address: address.into(), ..PrinterConfig::default() })
    }

    #[test]
    fn the_form_says_who_sends_keys_unencrypted() {
        let warning = |kind, address: &str| form(kind, address).readable_by_others();
        assert!(warning(HostKind::OctoPrint, "printer.invalid").is_some());
        assert!(warning(HostKind::OctoPrint, "https://printer.invalid").is_none());
        assert!(warning(HostKind::Flashforge, "printer.invalid").is_some());
        assert!(warning(HostKind::BambuLan, "printer.invalid").is_none(), "always encrypted");
    }

    #[test]
    fn what_is_stored_counts_only_for_the_same_address() {
        let mut new = form(HostKind::BambuLan, "p1s.example ");
        assert!(!new.is_complete(false), "the code is missing");
        new.access_code = " 12345678 ".into();
        assert!(new.is_complete(false));
        let (config, credentials) = new.filled_in();
        assert_eq!((&*config.address, credentials.access_code.expose()), ("p1s.example", "12345678"));
        let known = ConnectionForm { is_new: false, ..form(HostKind::BambuLan, "p1s.example") };
        assert!(known.is_complete(false) && known.kept(false) == "Unchanged");
        assert!(!known.is_complete(true) && known.loses_secret(true));
    }

    #[test]
    fn directions_are_for_the_model() {
        let of = |kind, model: &str| {
            let mut form = form(kind, "");
            form.config.model = model.into();
            form.directions().join(" ")
        };
        assert!(of(HostKind::BambuLan, "C12").contains("WLAN"));
        assert!(of(HostKind::BambuLan, "BL-P001").contains("Network"));
        assert!(!of(HostKind::BambuLan, "BL-P001").contains("Live View"), "its camera cannot be shown");
        assert!(!of(HostKind::BambuLan, "N1").contains("WLAN"));
        assert!(of(HostKind::OctoPrint, "").is_empty());
    }

    #[test]
    fn another_printer_cannot_be_agreed_to() {
        let config = pretend::config("p1s", "Workshop");
        let certificate = |subject: &str| {
            Box::new(CertificateInfo {
                host: "p1s.example".into(),
                fingerprint: config.trust.pins[0],
                subject: subject.into(),
                issuer: String::new(),
                not_before: "2024".into(),
                not_after: "2034".into(),
            })
        };
        let mine = format!("CN={}", pretend::SERIAL);
        let question =
            CertificateQuestion::of(&Error::UntrustedCertificate(certificate(&mine)), &config).unwrap();
        assert_eq!((question.accept, question.tone), (Some("Yes, connect"), Tone::Active));
        assert_eq!(question.holder, pretend::SERIAL);
        let error = Error::CertificateChanged(certificate(&mine));
        let question = CertificateQuestion::of(&error, &config).unwrap();
        assert_eq!((question.accept, question.tone), (Some("Trust the new certificate"), Tone::Danger));
        let mut fresh = PrinterConfig::default();
        CertificateQuestion::agree(&error, &mut fresh);
        assert_eq!(fresh.trust.pins, config.trust.pins);
        let other = Error::UntrustedCertificate(certificate("CN=ANOTHER"));
        assert_eq!(CertificateQuestion::of(&other, &config).unwrap().accept, None);
        assert!(CertificateQuestion::of(&Error::Unsupported("x"), &config).is_none());
    }
}
