//! A small RTSP client for H.264 cameras, with the video interleaved in the control connection (RFC 2326, RFC 6184).
//!
//! It only separates the video into pictures. Decoding belongs to the interface, which can use the system's decoder.

use std::time::Duration;

use base64::Engine;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::camera::{CameraFrame, FrameSink, MAX_FRAME};
use crate::error::{Error, Result, excerpt};
use crate::net::Stream;
use crate::secret::Secret;

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(20);
/// Servers drop a session after 60 s unless they say otherwise.
const KEEP_ALIVE: Duration = Duration::from_secs(25);
const MAX_HEAD: usize = 64 << 10;
const START_CODE: &[u8] = &[0, 0, 0, 1];

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| &**value)
    }
}

enum Message {
    Reply(Reply),
    Media { channel: u8, packet: Bytes },
}

struct Rtsp<'a, S> {
    stream: S,
    input: BytesMut,
    host: &'a str,
    user: &'a str,
    password: &'a Secret,
    challenge: Option<digest_auth::WwwAuthenticateHeader>,
    basic: bool,
    sequence: u32,
}

/// Splits the first complete message off the input.
fn parse(input: &mut BytesMut) -> Result<Option<Message>> {
    if input.first() == Some(&b'$') {
        if input.len() < 4 {
            return Ok(None);
        }
        let length = u16::from_be_bytes([input[2], input[3]]) as usize;
        if input.len() < 4 + length {
            return Ok(None);
        }
        let channel = input[1];
        input.advance(4);
        return Ok(Some(Message::Media { channel, packet: input.split_to(length).freeze() }));
    }
    let Some(end) = input.windows(4).position(|window| window == b"\r\n\r\n") else {
        return if input.len() > MAX_HEAD { Err(Error::TooLarge { limit: MAX_HEAD }) } else { Ok(None) };
    };
    let head = String::from_utf8_lossy(&input[..end]).into_owned();
    let mut lines = head.trim_start().split("\r\n");
    let first = lines.next().unwrap_or_default();
    let headers: Vec<_> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    let status = first.strip_prefix("RTSP/1.0 ").and_then(|rest| rest.get(..3)?.parse().ok());
    // Requests from the server are not answered, but must be skipped like replies.
    let status = match status {
        Some(status) => status,
        None if first.ends_with("RTSP/1.0") => 0,
        None => return Err(Error::Malformed(format!("not an RTSP answer: {}", excerpt(first)))),
    };
    let mut reply = Reply { status, headers, body: Bytes::new() };
    let length = reply.header("content-length").map_or(Some(0), |length| length.parse::<usize>().ok());
    let length = length.filter(|length| *length <= MAX_HEAD).ok_or(Error::TooLarge { limit: MAX_HEAD })?;
    if input.len() < end + 4 + length {
        return Ok(None);
    }
    input.advance(end + 4);
    reply.body = input.split_to(length).freeze();
    Ok(Some(Message::Reply(reply)))
}

impl<S: Stream> Rtsp<'_, S> {
    /// Can be cancelled without losing data.
    async fn next(&mut self) -> Result<Message> {
        loop {
            if let Some(message) = parse(&mut self.input)? {
                return Ok(message);
            }
            self.input.reserve(16 << 10);
            let read = self
                .stream
                .read_buf(&mut self.input)
                .await
                .map_err(|error| Error::network(self.host, error))?;
            if read == 0 {
                return Err(Error::Disconnected("the camera closed the connection".into()));
            }
        }
    }

    async fn send(&mut self, method: &'static str, url: &str, headers: &str) -> Result<()> {
        self.sequence += 1;
        let mut request = format!("{method} {url} RTSP/1.0\r\nCSeq: {}\r\n{headers}", self.sequence);
        if let Some(challenge) = &mut self.challenge {
            let method = digest_auth::HttpMethod(method.into());
            let context = digest_auth::AuthContext::new_with_method(
                self.user,
                self.password.expose(),
                url,
                None::<&[u8]>,
                method,
            );
            let answer =
                challenge.respond(&context).map_err(|error| Error::malformed(format!("login: {error}")))?;
            request += &format!("Authorization: {answer}\r\n");
        } else if self.basic {
            let login = format!("{}:{}", self.user, self.password.expose());
            request +=
                &format!("Authorization: Basic {}\r\n", base64::prelude::BASE64_STANDARD.encode(login));
        }
        request += &format!("User-Agent: {}\r\n\r\n", crate::USER_AGENT);
        let sending = async {
            self.stream.write_all(request.as_bytes()).await?;
            self.stream.flush().await
        };
        let sent = timeout(REPLY_TIMEOUT, sending).await.map_err(|_| Error::Timeout(REPLY_TIMEOUT))?;
        sent.map_err(|error| Error::network(self.host, error))
    }

    async fn request(&mut self, method: &'static str, url: &str, headers: &str) -> Result<Reply> {
        let answer = async {
            let mut authenticated = self.challenge.is_some() || self.basic;
            loop {
                self.send(method, url, headers).await?;
                let sequence = self.sequence.to_string();
                let reply = loop {
                    match self.next().await? {
                        Message::Reply(reply)
                            if reply.status != 0
                                && reply.header("cseq").is_none_or(|value| value == sequence) =>
                        {
                            break reply;
                        }
                        _ => {}
                    }
                };
                match reply.status {
                    200 => return Ok(reply),
                    401 if !authenticated => {
                        authenticated = true;
                        self.accept_challenge(&reply)?;
                    }
                    401 | 403 => {
                        return Err(Error::Unauthorized("the camera refused the access code".into()));
                    }
                    status => {
                        return Err(Error::Http { status, message: "the camera refused the request".into() });
                    }
                }
            }
        };
        timeout(REPLY_TIMEOUT, answer).await.map_err(|_| Error::Timeout(REPLY_TIMEOUT))?
    }

    fn accept_challenge(&mut self, reply: &Reply) -> Result<()> {
        let offers =
            || reply.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("www-authenticate"));
        let starts = |value: &str, scheme: &str| {
            value.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        };
        if let Some((_, digest)) = offers().find(|(_, value)| starts(value, "digest")) {
            let challenge =
                digest_auth::parse(digest).map_err(|error| Error::malformed(format!("login: {error}")))?;
            self.challenge = Some(challenge);
        } else if offers().any(|(_, value)| starts(value, "basic")) {
            // Only used inside TLS.
            self.basic = true;
        } else {
            return Err(Error::Unauthorized("the camera asks for an unknown kind of login".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Default, PartialEq)]
struct Track {
    control: String,
    payload_type: u8,
    parameter_sets: Vec<Vec<u8>>,
}

/// Finds the H.264 track in a session description.
fn video_track(sdp: &str) -> Result<Track> {
    let mut track = None;
    for line in sdp.lines().map(str::trim) {
        if let Some(media) = line.strip_prefix("m=") {
            if track.as_ref().is_some_and(|(_, h264)| *h264) {
                break;
            }
            let payload_type = media.split_whitespace().nth(3).and_then(|number| number.parse().ok());
            track = match payload_type {
                Some(payload_type) if media.starts_with("video ") => {
                    Some((Track { payload_type, ..Track::default() }, false))
                }
                _ => None,
            };
            continue;
        }
        let Some((track, h264)) = &mut track else { continue };
        if let Some(control) = line.strip_prefix("a=control:") {
            track.control = control.to_owned();
        } else if let Some(map) = line.strip_prefix("a=rtpmap:") {
            *h264 |= map.to_ascii_uppercase().contains("H264/90000");
        } else if let Some((_, sets)) = line.split_once("sprop-parameter-sets=") {
            let sets = sets.split(';').next().unwrap_or_default();
            let decode = |set: &str| base64::prelude::BASE64_STANDARD.decode(set.trim()).ok();
            track.parameter_sets =
                sets.split(',').take(8).filter_map(decode).filter(|set| !set.is_empty()).collect();
        }
    }
    match track {
        Some((track, true)) => Ok(track),
        _ => Err(Error::Unsupported("the video format of the camera")),
    }
}

/// Joins RTP packets into pictures.
#[derive(Default)]
struct Assembler {
    parameter_sets: Vec<Vec<u8>>,
    picture: BytesMut,
    timestamp: u32,
    sequence: Option<u16>,
    keyframe: bool,
    has_parameters: bool,
    /// Something is missing in the current picture.
    damaged: bool,
    /// Pictures refer to the previous one, so after a loss only a key frame helps.
    waiting: bool,
}

impl Assembler {
    fn new(parameter_sets: Vec<Vec<u8>>) -> Self {
        Self { parameter_sets, waiting: true, ..Self::default() }
    }

    fn packet(&mut self, packet: &[u8], sink: &FrameSink) {
        let Some((marker, sequence, timestamp, payload)) = rtp(packet) else { return };
        if self.sequence.is_some_and(|last| last.wrapping_add(1) != sequence) {
            self.damaged = true;
        }
        self.sequence = Some(sequence);
        if timestamp != self.timestamp {
            self.finish(sink);
            self.timestamp = timestamp;
        }
        self.payload(payload);
        if marker {
            self.finish(sink);
        }
    }

    fn payload(&mut self, payload: &[u8]) {
        let Some(&first) = payload.first() else { return };
        match first & 0x1f {
            1..=23 => self.unit(payload),
            // Several units in one packet, each after its length.
            24 => {
                let mut rest = &payload[1..];
                while rest.len() > 2 {
                    let length = u16::from_be_bytes([rest[0], rest[1]]) as usize;
                    let Some(unit) = rest.get(2..2 + length) else {
                        self.damaged = true;
                        return;
                    };
                    self.unit(unit);
                    rest = &rest[2 + length..];
                }
            }
            // One unit in several packets.
            28 if payload.len() > 2 => {
                if payload[1] & 0x80 != 0 {
                    self.begin((first & 0xe0) | (payload[1] & 0x1f));
                }
                self.append(&payload[2..]);
            }
            _ => self.damaged = true,
        }
    }

    fn unit(&mut self, unit: &[u8]) {
        if let Some((&header, data)) = unit.split_first() {
            self.begin(header);
            self.append(data);
        }
    }

    fn begin(&mut self, header: u8) {
        match header & 0x1f {
            5 => self.keyframe = true,
            7 => self.has_parameters = true,
            _ => {}
        }
        self.append(START_CODE);
        self.append(&[header]);
    }

    fn append(&mut self, data: &[u8]) {
        if self.picture.len() + data.len() > MAX_FRAME {
            self.damaged = true;
        } else {
            self.picture.extend_from_slice(data);
        }
    }

    fn finish(&mut self, sink: &FrameSink) {
        let picture = self.picture.split().freeze();
        let (keyframe, has_parameters) =
            (std::mem::take(&mut self.keyframe), std::mem::take(&mut self.has_parameters));
        if std::mem::take(&mut self.damaged) {
            self.waiting = true;
            return;
        }
        if picture.is_empty() || (self.waiting && !keyframe) {
            return;
        }
        self.waiting = false;
        let data = if keyframe && !has_parameters && !self.parameter_sets.is_empty() {
            let sets: usize = self.parameter_sets.iter().map(|set| set.len() + START_CODE.len()).sum();
            let mut data = BytesMut::with_capacity(sets + picture.len());
            for set in &self.parameter_sets {
                data.put_slice(START_CODE);
                data.put_slice(set);
            }
            data.put_slice(&picture);
            data.freeze()
        } else {
            picture
        };
        sink.push(CameraFrame::H264 { data, keyframe, timestamp: self.timestamp });
    }
}

/// Marker, sequence number, timestamp and payload of an RTP packet.
fn rtp(packet: &[u8]) -> Option<(bool, u16, u32, &[u8])> {
    let head = packet.get(..12)?;
    if head[0] >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * (head[0] & 0x0f) as usize;
    if head[0] & 0x10 != 0 {
        let words = packet.get(start + 2..start + 4)?;
        start += 4 + 4 * u16::from_be_bytes([words[0], words[1]]) as usize;
    }
    let padding = if head[0] & 0x20 != 0 { *packet.last()? as usize } else { 0 };
    let payload = packet.get(start..packet.len().checked_sub(padding)?)?;
    let sequence = u16::from_be_bytes([head[2], head[3]]);
    let timestamp = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
    Some((head[1] & 0x80 != 0, sequence, timestamp, payload))
}

/// Plays `url` until the connection ends.
pub(crate) async fn run(
    stream: impl Stream,
    host: &str,
    url: &str,
    user: &str,
    password: &Secret,
    sink: FrameSink,
) -> Result<()> {
    let mut rtsp = Rtsp {
        stream,
        input: BytesMut::new(),
        host,
        user,
        password,
        challenge: None,
        basic: false,
        sequence: 0,
    };
    let description = rtsp.request("DESCRIBE", url, "Accept: application/sdp\r\n").await?;
    let base = description.header("content-base").unwrap_or(url).trim_end_matches('/').to_owned();
    let track = video_track(&String::from_utf8_lossy(&description.body))?;
    let control = match track.control.as_str() {
        "" | "*" => base.clone(),
        control if control.starts_with("rtsp") => control.to_owned(),
        control => format!("{base}/{control}"),
    };
    // Both come from the server and end up in request lines.
    if [&base, &control].iter().any(|url| url.chars().any(|c| c.is_control() || c == ' ')) {
        return Err(Error::Malformed("the camera sent an address that is not valid".into()));
    }
    let setup = rtsp.request("SETUP", &control, "Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n").await?;
    let session = setup.header("session").unwrap_or_default();
    let mut attributes = session.split(';').map(str::trim);
    let session = format!("Session: {}\r\n", attributes.next().unwrap_or_default());
    let expires = attributes.find_map(|attribute| attribute.strip_prefix("timeout=")?.parse().ok());
    let keep_alive =
        expires.map_or(KEEP_ALIVE, |seconds: u64| Duration::from_secs((seconds / 2).clamp(1, 60)));
    rtsp.request("PLAY", &base, &format!("{session}Range: npt=0.000-\r\n")).await?;

    let mut assembler = Assembler::new(track.parameter_sets);
    let mut tick = tokio::time::interval(keep_alive);
    tick.tick().await;
    let mut last = tokio::time::Instant::now();
    loop {
        tokio::select! {
            message = rtsp.next() => {
                if let Message::Media { channel: 0, packet } = message? {
                    last = tokio::time::Instant::now();
                    if packet.get(1).is_some_and(|second| second & 0x7f == track.payload_type) {
                        assembler.packet(&packet, &sink);
                    }
                }
            }
            _ = tick.tick() => rtsp.send("GET_PARAMETER", &base, &session).await?,
            () = tokio::time::sleep_until(last + SILENCE) => return Err(Error::Timeout(SILENCE)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CameraStream;

    const SDP: &str = "v=0\r\nm=audio 0 RTP/AVP 97\r\na=control:track1\r\nm=video 0 RTP/AVP 96\r\n\
        a=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1;sprop-parameter-sets=Z0I=,aM4=;x=1\r\na=control:track2\r\n";

    fn media(marker: bool, sequence: u16, timestamp: u32, payload: &[u8]) -> Vec<u8> {
        let mut packet = vec![b'$', 0];
        packet.extend((12 + payload.len() as u16).to_be_bytes());
        packet.extend([0x80, 96 | if marker { 0x80 } else { 0 }]);
        packet.extend(sequence.to_be_bytes());
        packet.extend(timestamp.to_be_bytes());
        packet.extend([0; 4]);
        packet.extend(payload);
        packet
    }

    #[test]
    fn the_video_track_is_found() {
        let track = video_track(SDP).unwrap();
        assert_eq!((track.control.as_str(), track.payload_type), ("track2", 96));
        assert_eq!(track.parameter_sets, [b"gB".to_vec(), b"h\xce".to_vec()]);
        assert!(matches!(video_track(&SDP.replace("H264", "H265")), Err(Error::Unsupported(_))));
        assert!(video_track("").is_err());
    }

    #[test]
    fn hostile_packets_are_ignored() {
        let mut assembler = Assembler::new(Vec::new());
        let sink = FrameSink::default();
        for packet in [
            vec![],
            vec![0x80; 11],
            vec![0xff; 12],
            [vec![0x90; 12], vec![0, 0, 0xff, 0xff]].concat(),
            [vec![0xa0], vec![0; 10], vec![0xff]].concat(),
            [vec![0x80, 96], vec![0; 10], vec![24, 0xff, 0xff, 1]].concat(),
            [vec![0x80, 96], vec![0; 10], vec![28]].concat(),
        ] {
            assembler.packet(&packet, &sink);
        }
    }

    /// Asks for a login, then sends a key frame in two parts, a lost picture and what depends on it.
    async fn serve(mut server: tokio::io::DuplexStream, password: &'static str) {
        let mut input = Vec::new();
        loop {
            let end = loop {
                if let Some(end) = input.windows(4).position(|window| window == b"\r\n\r\n") {
                    break end;
                }
                if server.read_buf(&mut input).await.unwrap() == 0 {
                    return;
                }
            };
            let head = String::from_utf8(input.drain(..end + 4).collect()).unwrap();
            let method = head.split(' ').next().unwrap().to_owned();
            let field = |name: &str| {
                head.lines().find_map(|line| line.strip_prefix(&format!("{name}: "))).map(str::to_owned)
            };
            let sequence = field("CSeq").unwrap();
            let accepted = field("Authorization").is_some_and(|answer| {
                let uri = head.split(' ').nth(1).unwrap();
                let mut prompt = digest_auth::parse(r#"Digest realm="cam", nonce="abc""#).unwrap();
                let method = digest_auth::HttpMethod(method.clone().into());
                let context =
                    digest_auth::AuthContext::new_with_method("bblp", password, uri, None::<&[u8]>, method);
                prompt.respond(&context).unwrap().to_string() == answer
            });
            let answer = match method.as_str() {
                _ if !accepted => format!(
                    "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Digest realm=\"cam\", nonce=\"abc\"\r\n\r\n"
                ),
                "DESCRIBE" => format!(
                    "RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nContent-Base: rtsps://p/live/\r\nContent-Length: {}\r\n\r\n{SDP}",
                    SDP.len()
                ),
                "SETUP" => {
                    assert!(head.starts_with("SETUP rtsps://p/live/track2 RTSP/1.0\r\n"), "{head}");
                    format!("RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nSession: 42;timeout=60\r\n\r\n")
                }
                _ => {
                    assert_eq!(field("Session").as_deref(), Some("42"));
                    format!("RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\n\r\n")
                }
            };
            server.write_all(answer.as_bytes()).await.unwrap();
            if method == "PLAY" {
                for packet in [
                    media(true, 9, 50, &[0x41, 0]),
                    media(false, 10, 100, &[0x7c, 0x85, 1, 2]),
                    media(true, 11, 100, &[0x7c, 0x45, 3]),
                ] {
                    server.write_all(&packet).await.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                for packet in
                    [media(true, 12, 200, &[24, 0, 2, 0x41, 7, 0, 1, 0x41]), media(true, 14, 300, &[0x41, 9])]
                {
                    server.write_all(&packet).await.unwrap();
                }
                return;
            }
        }
    }

    fn open(password: &'static str) -> CameraStream {
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(server, password));
        CameraStream::spawn(|sink| async move {
            run(client, "p", "rtsps://p/live", "bblp", &"12345678".into(), sink).await
        })
    }

    #[tokio::test]
    async fn pictures_are_joined_and_start_at_a_key_frame() {
        let mut stream = open("12345678");
        let expected = b"\0\0\0\x01gB\0\0\0\x01h\xce\0\0\0\x01\x65\x01\x02\x03".as_slice();
        let frame = stream.next().await.unwrap();
        assert_eq!(frame, CameraFrame::H264 { data: expected.into(), keyframe: true, timestamp: 100 });
        let frame = stream.next().await.unwrap();
        let expected = b"\0\0\0\x01\x41\x07\0\0\0\x01\x41".as_slice();
        assert_eq!(frame, CameraFrame::H264 { data: expected.into(), keyframe: false, timestamp: 200 });
        assert!(
            matches!(stream.next().await, Err(Error::Disconnected(_))),
            "a picture after a gap is not shown"
        );
    }

    #[tokio::test]
    async fn a_wrong_code_is_reported() {
        assert!(matches!(open("other").next().await, Err(Error::Unauthorized(_))));
    }
}
