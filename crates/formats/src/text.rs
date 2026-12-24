//! Reading text line by line on several threads.

use rayon::prelude::*;

use crate::error::Result;

const CHUNK: usize = 1 << 20;

fn is_break(c: &u8) -> bool {
    matches!(c, b'\n' | b'\r')
}

/// Splits text into pieces of about a megabyte that end with a line, and reads them in parallel.
pub(crate) fn in_chunks<'a, T: Send>(
    text: &'a [u8],
    read: impl Fn(&'a [u8]) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    let mut chunks = Vec::with_capacity(text.len() / CHUNK + 1);
    let mut rest = text;
    while rest.len() > CHUNK {
        let end = rest[CHUNK..].iter().position(is_break).map_or(rest.len(), |at| CHUNK + at + 1);
        let (chunk, after) = rest.split_at(end);
        chunks.push(chunk);
        rest = after;
    }
    chunks.push(rest);
    chunks.into_par_iter().map(read).collect()
}

/// Lines without space around them, whichever kind of line break the file has.
pub(crate) fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(is_break).map(<[u8]>::trim_ascii).filter(|line| !line.is_empty())
}

/// Reads numbers at the start of text that have space between them. Returns what comes after them.
pub(crate) fn numbers<const N: usize>(mut text: &[u8]) -> Option<([f32; N], &[u8])> {
    let mut numbers = [0.0; N];
    for number in &mut numbers {
        text = text.trim_ascii_start();
        let (value, length) = crate::number::f32_prefix(text)?;
        text = &text[length..];
        if !text.first().is_none_or(u8::is_ascii_whitespace) {
            return None;
        }
        *number = value;
    }
    Some((numbers, text))
}
