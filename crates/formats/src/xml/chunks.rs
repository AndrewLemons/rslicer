use std::io::Read;

use memchr::{memmem, memrchr};
use rayon::prelude::*;

use crate::error::{FormatError, Result};

/// No tag or section of text in a sensible file is longer.
const MAX_TAG: usize = 64 << 20;

const CHUNK: usize = 1 << 20;

/// Cuts a stream of XML into pieces that start with a tag. Leaves out comments and processing instructions, and turns
/// CDATA sections into escaped text.
pub(crate) struct Chunks<R> {
    source: R,
    size: usize,
    buffer: Vec<u8>,
    /// Up to where the buffer has been cleaned.
    clean: usize,
    has_begun: bool,
    has_ended: bool,
}

impl<R: Read> Chunks<R> {
    pub fn of(source: R) -> Self {
        Self::new(source, CHUNK)
    }

    pub(super) fn new(source: R, size: usize) -> Self {
        Self { source, size: size.max(16), buffer: Vec::new(), clean: 0, has_begun: false, has_ended: false }
    }

    pub fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if !self.has_ended {
                self.buffer.reserve(self.size.min(CHUNK) + 1);
                let count = self.source.by_ref().take(self.size as u64).read_to_end(&mut self.buffer)?;
                self.has_ended = count < self.size;
                if !self.has_begun {
                    self.has_begun = true;
                    self.begin()?;
                }
                self.strip()?;
            }
            // The last tag may not be complete, and may turn out to be a comment.
            let end = match self.has_ended {
                true => self.buffer.len(),
                false => memrchr(b'<', &self.buffer[..self.clean]).unwrap_or(0),
            };
            if end > 0 {
                let rest = self.buffer.split_off(end);
                self.clean = 0;
                return Ok(Some(std::mem::replace(&mut self.buffer, rest)));
            }
            if self.has_ended {
                return Ok(None);
            }
            if self.buffer.len() > MAX_TAG {
                return Err(FormatError::TooLarge("a tag".into()));
            }
        }
    }

    fn begin(&mut self) -> Result<()> {
        if self.buffer.starts_with(b"\xef\xbb\xbf") {
            self.buffer.drain(..3);
        }
        if self.buffer.starts_with(b"\xff\xfe") || self.buffer.starts_with(b"\xfe\xff") {
            return Err(FormatError::Unsupported("XML in UTF-16".into()));
        }
        Ok(())
    }

    /// Cleans what was read last.
    fn strip(&mut self) -> Result<()> {
        // Copied to only if there is anything to leave out, which is rare.
        let mut out = Vec::new();
        let (mut from, mut at) = (0, self.clean);
        let text = &self.buffer;
        self.clean = loop {
            let marks = [b"<!".as_slice(), b"<?"].map(|mark| memmem::find(&text[at..], mark));
            let Some(start) = marks.into_iter().flatten().min().map(|offset| at + offset) else {
                break out.len() + text.len() - from;
            };
            let mark = &text[start..];
            let (skip, end) = match mark {
                _ if mark.starts_with(b"<?") => (2, "?>"),
                _ if mark.starts_with(b"<!--") => (4, "-->"),
                _ if mark.starts_with(b"<![CDATA[") => (9, "]]>"),
                _ if !self.has_ended && mark.len() < 9 => break out.len() + start - from,
                _ => return Err(FormatError::Unsupported("XML with a document type".into())),
            };
            let Some(length) = memmem::find(&mark[skip..], end.as_bytes()) else {
                if self.has_ended {
                    return Err(FormatError::damaged("", "a comment does not end"));
                }
                break out.len() + start - from;
            };
            out.extend_from_slice(&text[from..start]);
            if skip == 9 {
                for c in &mark[skip..skip + length] {
                    match c {
                        b'<' => out.extend_from_slice(b"&lt;"),
                        b'&' => out.extend_from_slice(b"&amp;"),
                        c => out.push(*c),
                    }
                }
            }
            from = start + skip + length + end.len();
            at = from;
        };
        if from > 0 {
            out.extend_from_slice(&text[from..]);
            self.buffer = out;
        }
        Ok(())
    }
}

/// Reads the pieces of a stream in parallel and passes the results on in their order.
pub(crate) fn in_order<T: Send>(
    mut chunks: Chunks<impl Read + Send>,
    read: impl Fn(&[u8]) -> Result<T> + Sync,
    mut take: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    let count = rayon::current_num_threads().clamp(1, 16);
    let mut batch = || -> Result<Vec<Vec<u8>>> {
        let mut batch = Vec::with_capacity(count);
        while batch.len() < count
            && let Some(chunk) = chunks.next()?
        {
            batch.push(chunk);
        }
        Ok(batch)
    };
    let mut current = batch()?;
    while !current.is_empty() {
        // Unpacking cannot be split up, so it goes on during the reading.
        let is_last = current.len() < count;
        let (next, results) = rayon::join(
            || if is_last { Ok(Vec::new()) } else { batch() },
            || current.into_par_iter().map(|chunk| read(&chunk)).collect::<Vec<_>>(),
        );
        results.into_iter().try_for_each(|result| take(result?))?;
        current = next?;
    }
    Ok(())
}
