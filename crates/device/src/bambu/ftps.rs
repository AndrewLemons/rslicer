//! Uploads over FTP with implicit TLS, as far as Bambu Lab printers support it.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::error::{Error, Result, excerpt};
use crate::http::FileSlice;
use crate::net::Stream;
use crate::secret::Secret;
use crate::tls::Tls;
use crate::transfer::Transfer;

const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// The printer confirms a file after it has written it to a slow memory card.
const STORE_TIMEOUT: Duration = Duration::from_secs(120);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REPLY: usize = 16 << 10;
const CHUNK: usize = 64 << 10;

pub struct Ftps {
    control: Box<dyn Stream>,
    input: Vec<u8>,
    host: String,
    tls: Tls,
}

struct Reply {
    code: u16,
    text: String,
}

impl Reply {
    /// Any answer of the 200 or 300 kind.
    fn expect_ok(self) -> Result<Self> {
        match self.code {
            200..=399 => Ok(self),
            530 => Err(Error::Unauthorized("the access code is wrong".into())),
            452 | 552 => Err(Error::Rejected("the printer's storage is full".into())),
            _ => Err(Error::Rejected(format!("{} {}", self.code, self.text))),
        }
    }
}

impl Ftps {
    pub async fn connect(host: &str, port: u16, user: &str, code: &Secret, tls: &Tls) -> Result<Self> {
        // The data connection has to resume the session of this control connection, not that of the camera or MQTT.
        let tls = tls.isolated();
        let stream = tls.connect(host, crate::net::connect(host, port).await?).await?;
        let mut ftp = Self { control: Box::new(stream), input: Vec::new(), host: host.to_owned(), tls };
        ftp.reply(REPLY_TIMEOUT).await?.expect_ok()?;
        if ftp.command(&format!("USER {user}")).await?.expect_ok()?.code == 331 {
            ftp.command(&format!("PASS {}", code.expose())).await?.expect_ok()?;
        }
        for command in ["TYPE I", "PBSZ 0", "PROT P"] {
            ftp.command(command).await?.expect_ok()?;
        }
        Ok(ftp)
    }

    async fn send(&mut self, command: &str) -> Result<()> {
        if command.contains(['\r', '\n']) {
            return Err(Error::InvalidConfig("a name or code contains a line break".into()));
        }
        let line = format!("{command}\r\n");
        let sending = async {
            self.control.write_all(line.as_bytes()).await?;
            self.control.flush().await
        };
        let sent = timeout(REPLY_TIMEOUT, sending).await.map_err(|_| Error::Timeout(REPLY_TIMEOUT))?;
        sent.map_err(|error| Error::network(&self.host, error))
    }

    async fn command(&mut self, command: &str) -> Result<Reply> {
        self.send(command).await?;
        self.reply(REPLY_TIMEOUT).await
    }

    async fn reply(&mut self, limit: Duration) -> Result<Reply> {
        let reading = async {
            loop {
                let line = self.line().await?;
                // The last line of an answer has a space after the code, the others a dash or no code.
                let code = line.get(..3).and_then(|code| code.parse().ok());
                if let Some(code) = code.filter(|_| line.as_bytes().get(3).is_none_or(|&byte| byte == b' ')) {
                    return Ok(Reply { code, text: excerpt(&line[3..]) });
                }
            }
        };
        timeout(limit, reading).await.map_err(|_| Error::Timeout(limit))?
    }

    async fn line(&mut self) -> Result<String> {
        loop {
            if let Some(end) = self.input.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = self.input.drain(..=end).collect();
                return Ok(String::from_utf8_lossy(&line).trim_end().to_owned());
            }
            if self.input.len() > MAX_REPLY {
                return Err(Error::TooLarge { limit: MAX_REPLY });
            }
            let read = self.control.read_buf(&mut self.input).await;
            if read.map_err(|error| Error::network(&self.host, error))? == 0 {
                return Err(Error::Disconnected("the file transfer connection ended".into()));
            }
        }
    }

    /// The port of the next data connection. The address in the answer is ignored: it is wrong behind NAT, and
    /// following it would let the device direct us elsewhere.
    async fn passive(&mut self) -> Result<u16> {
        let answer = self.command("PASV").await?;
        if answer.code == 227 {
            return passive_port(&answer.text)
                .ok_or_else(|| Error::Malformed("no port in the PASV answer".into()));
        }
        let answer = self.command("EPSV").await?.expect_ok()?;
        let port = answer.text.split("|||").nth(1).and_then(|rest| rest.split('|').next()?.parse().ok());
        port.ok_or_else(|| Error::Malformed("no port in the EPSV answer".into()))
    }

    /// Stores a file under `path`. When cancelled, the incomplete file is removed again.
    pub async fn store(&mut self, path: &str, file: &FileSlice, transfer: &Transfer) -> Result<()> {
        if let Some((folders, _)) = path.trim_start_matches('/').rsplit_once('/') {
            // Existing folders are refused, which is fine; a real problem shows up when the file is stored.
            for (end, _) in folders.match_indices('/').chain([(folders.len(), "")]) {
                self.command(&format!("MKD /{}", &folders[..end])).await?;
            }
        }
        let outcome = transfer.guard(self.send_file(path, file, transfer)).await;
        if matches!(outcome, Err(Error::Cancelled)) {
            let cleanup = async {
                self.reply(CLEANUP_TIMEOUT).await?;
                self.command(&format!("DELE {path}")).await
            };
            let _ = timeout(CLEANUP_TIMEOUT, cleanup).await;
        }
        outcome
    }

    async fn send_file(&mut self, path: &str, file: &FileSlice, transfer: &Transfer) -> Result<()> {
        let host = self.host.clone();
        let network = |error| Error::network(&host, error);
        let port = self.passive().await?;
        let data = crate::net::connect(&host, port).await?;
        self.send(&format!("STOR {path}")).await?;
        let opening = self.reply(REPLY_TIMEOUT).await?;
        if !(100..200).contains(&opening.code) {
            opening.expect_ok()?;
            return Err(Error::Malformed("the printer did not open the file".into()));
        }
        // The same TLS settings resume the session of the control connection, which some servers insist on.
        let mut data = self.tls.connect(&host, data).await?;
        let mut source = tokio::fs::File::open(&file.path).await.map_err(Error::File)?.take(file.len);
        let mut buffer = vec![0; CHUNK];
        loop {
            let read = source.read(&mut buffer).await.map_err(Error::File)?;
            if read == 0 {
                break;
            }
            let written = timeout(STALL_TIMEOUT, data.write_all(&buffer[..read])).await;
            if let Err(error) = written.map_err(|_| Error::Timeout(STALL_TIMEOUT))?.map_err(network) {
                // The printer says on the control connection why it stopped, for example that the card is full.
                return match self.reply(CLEANUP_TIMEOUT).await.and_then(Reply::expect_ok) {
                    Err(reason @ Error::Rejected(_)) => Err(reason),
                    _ => Err(error),
                };
            }
            transfer.advance(read as u64);
        }
        timeout(STALL_TIMEOUT, data.flush())
            .await
            .map_err(|_| Error::Timeout(STALL_TIMEOUT))?
            .map_err(network)?;
        // Some printers close without an orderly end; the answer below tells whether the file is complete.
        let _ = timeout(CLEANUP_TIMEOUT, data.shutdown()).await;
        self.reply(STORE_TIMEOUT).await?.expect_ok()?;
        // Closing earlier could reset the connection and lose what the printer has not read yet.
        drop(data);
        Ok(())
    }

    pub async fn quit(mut self) {
        let _ = timeout(CLEANUP_TIMEOUT, self.command("QUIT")).await;
    }
}

/// Reads `(h1,h2,h3,h4,p1,p2)`.
fn passive_port(text: &str) -> Option<u16> {
    let numbers = text.split_once('(')?.1.split_once(')')?.0;
    let mut numbers = numbers.split(',').map(|number| number.trim().parse::<u8>());
    let (high, low) = (numbers.nth(4)?.ok()?, numbers.next()?.ok()?);
    Some(u16::from_be_bytes([high, low])).filter(|port| *port != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_answers_are_read() {
        assert_eq!(passive_port("Entering Passive Mode (192,168,1,5,195,80)."), Some(50_000));
        for text in ["", "(1,2,3,4,5)", "(1,2,3,4,0,0)", "(1,2,3,4,300,1)", "(1,2,3,4,1,1"] {
            assert_eq!(passive_port(text), None, "{text}");
        }
    }
}
