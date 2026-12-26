//! Setting up a connection to a printer, or changing one: what is needed, what is kept, and whom to trust.

use rslicer_device::{Credentials, Error, HostKind, PrinterConfig, Secret, login};

use super::tone::Tone;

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
}

impl ConnectionForm {
    pub(super) fn new(config: PrinterConfig) -> Self {
        let [api_key, password, access_code] = [const { String::new() }; 3];
        Self { config, api_key, password, access_code, is_new: true, lan_only: None, is_found: false }
    }

    pub fn title(&self) -> &str {
        match (self.is_new, self.config.name.as_str()) {
            (true, "") => "Connect a printer",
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
        let wanted = self.config.kind.fields();
        let some = |is_wanted: bool| Secret::new(if is_wanted { "any" } else { "" });
        let credentials = Credentials {
            api_key: some(wanted.api_key),
            password: some(wanted.password || wanted.user_password),
            access_code: some(wanted.access_code),
        };
        self.config.sends_credentials_in_clear(&credentials).then_some(match self.config.kind {
            HostKind::Flashforge => {
                "The check code is sent unencrypted: others in your network could read it."
            }
            _ => {
                "Unless the address begins with https://, keys and passwords are sent unencrypted: others in your network \
                 could read them."
            }
        })
    }

    /// What to try, without what slipped in while typing.
    pub fn filled_in(&self) -> (PrinterConfig, Credentials) {
        let mut config = self.config.clone();
        config.address = config.address.trim().into();
        config.serial = config.serial.trim().to_uppercase();
        (config, self.credentials())
    }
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
        let advice = match (matches, is_bambu) {
            (true, _) => "It is the number that the printer announced or that you entered.",
            (_, true) => {
                "Compare it with the serial number on the printer's screen or label. Your access code is only sent after \
                 you agree."
            }
            _ => "Go on only if you are on your own network. Your password is only sent after you agree.",
        };
        Some(Self {
            tone: if is_change || differs { Tone::Danger } else { Tone::Active },
            title,
            holder,
            holder_label: if is_bambu {
                "Its certificate is for the serial number"
            } else {
                "Its certificate is for"
            },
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
