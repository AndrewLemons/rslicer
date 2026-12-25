//! The part of MQTT 3.1.1 that a printer needs: one login, one subscription, acknowledged commands.
//!
//! The established clients link C cryptography through their TLS support, and all this protocol needs here is a
//! handful of packets. Sizes are bounded before anything is stored.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::error::{Error, Result};
use crate::net::{CONNECT_TIMEOUT, Pace, Stream};
use crate::secret::Secret;

/// A full status of the largest printers has about 60 KB.
const MAX_PACKET: usize = 1 << 20;

pub enum Packet {
    /// The content of a message. There is only one subscription, so the topic does not matter.
    Message(Bytes),
    /// The broker has the command with this number.
    Acknowledged(u16),
    Subscribed {
        accepted: bool,
    },
    /// Anything else. It still proves that the printer is alive.
    Other,
}

pub struct Mqtt<S> {
    stream: S,
    input: BytesMut,
    pace: Pace,
    host: String,
    last_id: u16,
}

fn put_text(out: &mut BytesMut, text: &[u8]) {
    out.put_u16(text.len() as u16);
    out.put_slice(text);
}

fn packet(kind: u8, body: &[u8]) -> BytesMut {
    let mut out = BytesMut::with_capacity(body.len() + 5);
    out.put_u8(kind);
    let mut length = body.len();
    loop {
        let more = length > 0x7f;
        out.put_u8((length & 0x7f) as u8 | if more { 0x80 } else { 0 });
        length >>= 7;
        if !more {
            break;
        }
    }
    out.put_slice(body);
    out
}

/// Type byte and content of the first packet in `input`, once it is complete.
fn split(input: &mut BytesMut) -> Result<Option<(u8, Bytes)>> {
    let mut length = 0;
    for index in 0..4 {
        let Some(&byte) = input.get(1 + index) else { return Ok(None) };
        length |= ((byte & 0x7f) as usize) << (7 * index);
        if byte & 0x80 == 0 {
            if length > MAX_PACKET {
                return Err(Error::TooLarge { limit: MAX_PACKET });
            }
            let head = 2 + index;
            if input.len() < head + length {
                return Ok(None);
            }
            let kind = input[0];
            input.advance(head);
            return Ok(Some((kind, input.split_to(length).freeze())));
        }
    }
    Err(Error::Malformed("not an MQTT packet".into()))
}

fn read(kind: u8, mut body: Bytes) -> Result<Packet> {
    let short = || Error::Malformed("an MQTT packet is too short".into());
    Ok(match kind >> 4 {
        3 => {
            let topic = body.try_get_u16().map_err(|_| short())? as usize;
            let id = if kind & 0x06 != 0 { 2 } else { 0 };
            if body.len() < topic + id {
                return Err(short());
            }
            body.advance(topic + id);
            Packet::Message(body)
        }
        4 => Packet::Acknowledged(body.try_get_u16().map_err(|_| short())?),
        9 => Packet::Subscribed { accepted: *body.get(2).ok_or_else(short)? < 0x80 },
        _ => Packet::Other,
    })
}

impl<S: Stream> Mqtt<S> {
    pub async fn connect(
        stream: S,
        host: &str,
        user: &str,
        password: &Secret,
        keep_alive: u16,
    ) -> Result<Self> {
        let mut mqtt =
            Self { stream, input: BytesMut::new(), pace: Pace::new(), host: host.to_owned(), last_id: 0 };
        let mut body = BytesMut::new();
        put_text(&mut body, b"MQTT");
        // Version 3.1.1; user name, password and a clean session.
        body.put_slice(&[4, 0xc2]);
        body.put_u16(keep_alive);
        // Two clients with the same name throw each other out, so every connection has its own.
        put_text(
            &mut body,
            format!("rslicer-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]).as_bytes(),
        );
        put_text(&mut body, user.as_bytes());
        put_text(&mut body, password.expose().as_bytes());
        mqtt.write(&packet(0x10, &body)).await?;
        let answer = async {
            loop {
                if let Some((kind, body)) = split(&mut mqtt.input)? {
                    return if kind == 0x20 {
                        Ok(body)
                    } else {
                        Err(Error::Malformed("no MQTT login answer".into()))
                    };
                }
                mqtt.fill().await?;
            }
        };
        let answer =
            timeout(CONNECT_TIMEOUT, answer).await.map_err(|_| Error::Timeout(CONNECT_TIMEOUT))??;
        match answer.get(1) {
            Some(0) => Ok(mqtt),
            Some(4 | 5) => Err(Error::Unauthorized("the access code is wrong".into())),
            Some(3) => Err(Error::Busy("it accepts no more connections".into())),
            code => Err(Error::Malformed(format!("the MQTT login failed with {code:?}"))),
        }
    }

    pub async fn subscribe(&mut self, topic: &str) -> Result<()> {
        let mut body = BytesMut::new();
        body.put_u16(self.next_id());
        put_text(&mut body, topic.as_bytes());
        body.put_u8(0);
        self.write(&packet(0x82, &body)).await
    }

    /// Sends a message that the broker has to acknowledge with the returned number.
    pub async fn publish(&mut self, topic: &str, message: &[u8]) -> Result<u16> {
        let id = self.next_id();
        let mut body = BytesMut::with_capacity(topic.len() + 4 + message.len());
        put_text(&mut body, topic.as_bytes());
        body.put_u16(id);
        body.put_slice(message);
        self.write(&packet(0x32, &body)).await?;
        Ok(id)
    }

    pub async fn ping(&mut self) -> Result<()> {
        self.write(&[0xc0, 0]).await
    }

    pub async fn disconnect(mut self) {
        let _ = self.write(&[0xe0, 0]).await;
        let _ = timeout(std::time::Duration::from_secs(1), self.stream.shutdown()).await;
    }

    /// The next packet. Can be cancelled without losing data.
    pub async fn next(&mut self) -> Result<Packet> {
        self.pace.wait().await;
        loop {
            if let Some((kind, body)) = split(&mut self.input)? {
                self.pace.count(body.len());
                return read(kind, body);
            }
            self.fill().await?;
        }
    }

    async fn fill(&mut self) -> Result<()> {
        self.input.reserve(4 << 10);
        match self.stream.read_buf(&mut self.input).await {
            Ok(0) => Err(Error::Disconnected("the MQTT connection ended".into())),
            Ok(_) => Ok(()),
            Err(error) => Err(Error::network(&self.host, error)),
        }
    }

    async fn write(&mut self, data: &[u8]) -> Result<()> {
        let sending = async {
            self.stream.write_all(data).await?;
            self.stream.flush().await
        };
        let sent = timeout(CONNECT_TIMEOUT, sending).await.map_err(|_| Error::Timeout(CONNECT_TIMEOUT))?;
        sent.map_err(|error| Error::network(&self.host, error))
    }

    fn next_id(&mut self) -> u16 {
        // Zero is not a valid number.
        self.last_id = self.last_id.checked_add(1).unwrap_or(1);
        self.last_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_split_at_their_length() {
        for size in [0, 1, 127, 128, 16_383, 16_384, 300_000] {
            let whole = packet(0x30, &vec![7; size]);
            let mut input = whole.clone();
            input.put_u8(0xd0);
            let (kind, body) = split(&mut input).unwrap().unwrap();
            assert_eq!((kind, body.len(), &input[..]), (0x30, size, &[0xd0][..]));
            let mut partial = BytesMut::from(&whole[..whole.len() - 1]);
            assert!(split(&mut partial).unwrap().is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn floods_of_messages_have_to_wait() {
        let (stream, mut printer) = tokio::io::duplex(1 << 20);
        for _ in 0..2000 {
            printer.write_all(&packet(0x30, &[0, 0, b'{', b'}'])).await.unwrap();
        }
        let input = BytesMut::new();
        let mut mqtt = Mqtt { stream, input, pace: Pace::new(), host: String::new(), last_id: 0 };
        let started = tokio::time::Instant::now();
        for _ in 0..400 {
            mqtt.next().await.unwrap();
        }
        assert!(started.elapsed().as_secs() < 1);
        for _ in 400..2000 {
            mqtt.next().await.unwrap();
        }
        assert!((25..40).contains(&started.elapsed().as_secs()), "{:?}", started.elapsed());
    }

    #[test]
    fn bad_lengths_are_refused() {
        let split = |bytes: &[u8]| split(&mut BytesMut::from(bytes));
        assert!(matches!(split(&[0x30, 0xff, 0xff, 0xff, 0x7f]), Err(Error::TooLarge { .. })));
        assert!(matches!(split(&[0x30, 0xff, 0xff, 0xff, 0xff]), Err(Error::Malformed(_))));
        for (kind, body) in
            [(0x30, &[0, 9, 1][..]), (0x30, &[0]), (0x32, &[0, 1, 1, 0]), (0x40, &[1]), (0x90, &[0, 1])]
        {
            assert!(read(kind, Bytes::copy_from_slice(body)).is_err());
        }
    }
}
