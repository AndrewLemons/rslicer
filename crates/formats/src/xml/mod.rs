//! A small XML reader and writer.
//!
//! 3MF files hold their triangles as XML, often hundreds of megabytes of it. [`chunks`] therefore cuts a stream into pieces
//! at tags and has them read in parallel; since `<` only ever starts a tag, pieces can be read without knowing what came
//! before. Prefixes of names are not resolved: files in the wild use them without declaring them.

mod chunks;
mod read;
mod write;

pub(crate) use chunks::{Chunks, in_order};
pub(crate) use read::{Attributes, Element, Tag, Token, Tokens, local, parse, unescape};
pub(crate) use write::{HEADER, escape};
