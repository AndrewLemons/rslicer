//! Number formatting and tolerant parsing for G-code and Orca's text files.
//!
//! | Need | Use | `1.50` gives | C equivalent |
//! | --- | --- | --- | --- |
//! | G-code words, shortest text | [`gcode`], [`push_gcode`] | `1.5` | — (`0.5` gives `.5`) |
//! | a fixed number of decimals | [`fixed`], [`push_fixed`] | `1.500` | `%.3f` |
//! | config values, G-code comments | [`general`], [`push_general`] | `1.5` | `%g`, C++ streams, `boost::to_string` |
//! | the same with more digits | [`general_with`] | `1.5` | `%.*g` |
//!
//! The functions without a prefix return a [`Display`](std::fmt::Display) value, which honours width, `+` and `0` flags:
//! `format!("{:8}", fixed(v, 2))` is `%8.2f`. The `push_` forms append to a `String` and are the ones for hot loops.
//!
//! `fixed` and `general` round the exact binary value, ties to even, like the C library. For text that must read back to
//! the same `f64`, use Rust's own `{}`.

mod format;
mod parse;

pub use format::{Number, fixed, gcode, general, general_with, push_fixed, push_gcode, push_general};
pub use parse::{parse_f64, parse_f64_prefix, parse_i64, parse_i64_prefix};
