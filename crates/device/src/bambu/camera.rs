//! The camera of printers without RTSP (P1 and A1 series): JPEG pictures over TLS on port 6000.

use std::time::Duration;

use bytes::{BufMut, BytesMut};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::camera::{CameraFrame, FrameSink, MAX_FRAME};
use crate::error::{Error, Result};
use crate::net::Stream;
use crate::secret::Secret;

pub const PORT: u16 = 6000;
/// These cameras send a picture every one to two seconds.
const FRAME_TIMEOUT: Duration = Duration::from_secs(30);

fn login(user: &str, code: &Secret) -> Result<BytesMut> {
    if code.expose().len() > 32 {
        return Err(Error::InvalidConfig("the access code is too long".into()));
    }
    let mut packet = BytesMut::with_capacity(80);
    for word in [0x40, 0x3000, 0, 0] {
        packet.put_u32_le(word);
    }
    for text in [user, code.expose()] {
        packet.put_slice(text.as_bytes());
        packet.put_bytes(0, 32 - text.len());
    }
    Ok(packet)
}

pub async fn run(
    mut stream: impl Stream,
    host: &str,
    user: &str,
    code: &Secret,
    sink: FrameSink,
) -> Result<()> {
    let network = |error| Error::network(host, error);
    stream.write_all(&login(user, code)?).await.map_err(network)?;
    stream.flush().await.map_err(network)?;
    let mut received = false;
    loop {
        let picture = async {
            let mut header = [0; 16];
            stream.read_exact(&mut header).await?;
            let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
            if length > MAX_FRAME {
                return Ok(Err(Error::TooLarge { limit: MAX_FRAME }));
            }
            let mut data = BytesMut::with_capacity(length);
            while data.len() < length {
                let missing = (length - data.len()) as u64;
                if (&mut stream).take(missing).read_buf(&mut data).await? == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
            }
            Ok(Ok(data))
        };
        let data = match timeout(FRAME_TIMEOUT, picture).await.map_err(|_| Error::Timeout(FRAME_TIMEOUT))? {
            Ok(data) => data?,
            Err(error) => {
                let error = network(error);
                // A refused login is not answered, the connection just ends.
                return Err(match error {
                    Error::Disconnected(_) if !received => Error::Unauthorized(
                        "the camera closed the connection; check the access code and that LAN live view is enabled on \
                         the printer"
                            .into(),
                    ),
                    error => error,
                });
            }
        };
        received = true;
        if !(data.starts_with(&[0xff, 0xd8]) && data.ends_with(&[0xff, 0xd9])) {
            // The length still leads to the next picture, so one that is cut off is only skipped.
            tracing::debug!(length = data.len(), "skipped an incomplete picture of the camera");
            continue;
        }
        sink.push(CameraFrame::Jpeg(data.freeze()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CameraStream;

    fn picture(content: &[u8]) -> Vec<u8> {
        let data = [&[0xff, 0xd8][..], content, &[0xff, 0xd9]].concat();
        [&(data.len() as u32).to_le_bytes()[..], &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0], &data].concat()
    }

    fn open(answer: Vec<u8>) -> CameraStream {
        let (client, mut server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut login = [0; 80];
            server.read_exact(&mut login).await.unwrap();
            assert_eq!(&login[..8], &[0x40, 0, 0, 0, 0, 0x30, 0, 0]);
            assert_eq!(&login[16..21], b"bblp\0");
            assert_eq!(&login[48..57], b"12345678\0");
            server.write_all(&answer).await.unwrap();
        });
        CameraStream::spawn(
            |sink| async move { run(client, "printer", "bblp", &"12345678".into(), sink).await },
        )
    }

    #[tokio::test]
    async fn pictures_are_separated() {
        let mut stream = open(picture(b"one"));
        assert_eq!(stream.next().await.unwrap(), CameraFrame::Jpeg(b"\xff\xd8one\xff\xd9".as_slice().into()));
        assert!(matches!(stream.next().await, Err(Error::Disconnected(_))));
    }

    #[tokio::test]
    async fn bad_streams_end_with_an_error() {
        assert!(matches!(open(Vec::new()).next().await, Err(Error::Unauthorized(_))));
        assert!(matches!(open(vec![0xff; 16]).next().await, Err(Error::TooLarge { .. })));
        let mut text = vec![4, 0, 0, 0];
        text.extend([0; 12]);
        text.extend(b"text");
        text.extend(picture(b"two"));
        assert!(matches!(open(text).next().await, Ok(CameraFrame::Jpeg(data)) if data[2..5] == *b"two"));
    }
}
