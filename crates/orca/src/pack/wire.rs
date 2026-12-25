//! Numbers and strings in the pack.

use super::PackError;

pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8], PackError> {
        let (head, tail) = self.0.split_at_checked(len).ok_or(PackError::Corrupt)?;
        self.0 = tail;
        Ok(head)
    }

    pub fn u8(&mut self) -> Result<u8, PackError> {
        Ok(self.bytes(1)?[0])
    }

    /// Seven bits per byte, the lowest first.
    pub fn int(&mut self) -> Result<usize, PackError> {
        let mut value = 0;
        for shift in (0..5).map(|i| i * 7) {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value as usize);
            }
        }
        Err(PackError::Corrupt)
    }

    /// The number of items that follow, each of at least one byte.
    pub fn count(&mut self) -> Result<usize, PackError> {
        self.int().and_then(|n| if n <= self.0.len() { Ok(n) } else { Err(PackError::Corrupt) })
    }

    pub fn str(&mut self) -> Result<&'a str, PackError> {
        let len = self.int()?;
        std::str::from_utf8(self.bytes(len)?).map_err(|_| PackError::Corrupt)
    }

    /// Ascending numbers below `limit`.
    pub fn ascending(&mut self, limit: usize) -> Result<Vec<u32>, PackError> {
        let count = self.count()?;
        let mut last = 0;
        (0..count)
            .map(|_| {
                last += self.int()?;
                if last < limit { Ok(last as u32) } else { Err(PackError::Corrupt) }
            })
            .collect()
    }
}

#[cfg(feature = "pack")]
#[derive(Default)]
pub(super) struct Writer(pub Vec<u8>);

#[cfg(feature = "pack")]
impl Writer {
    pub fn int(&mut self, mut value: usize) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    pub fn str(&mut self, text: &str) {
        self.int(text.len());
        self.0.extend(text.as_bytes());
    }

    pub fn ascending(&mut self, sorted: impl ExactSizeIterator<Item = usize>) {
        self.int(sorted.len());
        let mut last = 0;
        for value in sorted {
            self.int(value - last);
            last = value;
        }
    }

    /// A record that can be skipped.
    pub fn sized(&mut self, record: Writer) {
        self.int(record.0.len());
        self.0.extend(record.0);
    }
}
