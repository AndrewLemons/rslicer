//! Values an option can hold.

use std::fmt;
use std::sync::Arc;

pub use glam::DVec2;

/// A share of something else, stored as written: `Percent(15.0)` is 15 %.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Percent(pub f64);

impl Percent {
    /// 15 % is 0.15.
    pub fn fraction(self) -> f64 {
        self.0 / 100.0
    }

    pub fn of(self, base: f64) -> f64 {
        base * self.fraction()
    }
}

/// An absolute amount, or a share of another setting (see [`OptionDef::ratio_over`](crate::OptionDef::ratio_over)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloatOrPercent {
    Value(f64),
    Percent(f64),
}

impl FloatOrPercent {
    /// The absolute amount, given what a percentage refers to.
    pub fn over(self, base: f64) -> f64 {
        match self {
            Self::Value(v) => v,
            Self::Percent(p) => base * p / 100.0,
        }
    }

    /// The number as written, without its unit.
    pub fn number(self) -> f64 {
        match self {
            Self::Value(v) | Self::Percent(v) => v,
        }
    }

    pub fn is_percent(self) -> bool {
        matches!(self, Self::Percent(_))
    }
}

impl Default for FloatOrPercent {
    fn default() -> Self {
        Self::Value(0.0)
    }
}

/// A value per extruder, filament, or variant of either.
///
/// Nearly all lists hold one element, which is stored inline; longer ones are shared between clones.
#[derive(Clone, Default)]
pub enum List<T> {
    #[default]
    Empty,
    One(T),
    Many(Arc<[T]>),
}

impl<T> List<T> {
    pub fn as_slice(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::One(v) => std::slice::from_ref(v),
            Self::Many(v) => v,
        }
    }
}

impl<T> std::ops::Deref for List<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T: Element> List<T> {
    /// The element for `index`. Lists shorter than the number of extruders apply their first element to the rest, and
    /// an empty list reads as zero.
    pub fn at(&self, index: usize) -> T {
        self.get(index).or_else(|| self.first()).cloned().unwrap_or_else(T::fallback)
    }
}

impl<T> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::from(Vec::from_iter(iter))
    }
}

impl<T> From<Vec<T>> for List<T> {
    fn from(mut v: Vec<T>) -> Self {
        match v.len() {
            0 => Self::Empty,
            1 => Self::One(v.remove(0)),
            _ => Self::Many(v.into()),
        }
    }
}

impl<T, const N: usize> From<[T; N]> for List<T> {
    fn from(v: [T; N]) -> Self {
        Self::from_iter(v)
    }
}

impl<'a, T> IntoIterator for &'a List<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<T: PartialEq> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: fmt::Debug> fmt::Debug for List<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_slice().fmt(f)
    }
}

/// The names of an enumeration, for code that handles options generically.
#[derive(Debug)]
pub struct EnumInfo {
    pub type_name: &'static str,
    /// Spellings in Orca's files, by variant index.
    pub orca_names: &'static [&'static str],
    /// Spellings in our own files, the interface and the command line, by variant index: lower case with `_`.
    pub names: &'static [&'static str],
}

impl EnumInfo {
    pub fn index_of_orca_name(&self, name: &str) -> Option<u8> {
        self.orca_names.iter().position(|n| *n == name).map(|i| i as u8)
    }

    /// As [`index_of_orca_name`](Self::index_of_orca_name) for our own spelling.
    pub fn index_of(&self, name: &str) -> Option<u8> {
        self.names.iter().position(|n| *n == name).map(|i| i as u8)
    }
}

/// Implemented by everything in [`enums`](crate::enums).
pub trait ConfigEnum: Copy + PartialEq + fmt::Debug + Send + Sync + 'static {
    const INFO: &'static EnumInfo;

    fn index(self) -> u8;
    fn from_index(index: u8) -> Option<Self>;

    /// The spelling in Orca's files.
    fn orca_name(self) -> &'static str {
        Self::INFO.orca_names[self.index() as usize]
    }

    fn from_orca_name(name: &str) -> Option<Self> {
        Self::from_index(Self::INFO.index_of_orca_name(name)?)
    }

    /// The spelling in our own files.
    fn name(self) -> &'static str {
        Self::INFO.names[self.index() as usize]
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::from_index(Self::INFO.index_of(name)?)
    }
}

/// An enumeration value whose type is only known at run time.
#[derive(Clone, Copy)]
pub struct EnumValue {
    info: &'static EnumInfo,
    index: u8,
}

impl EnumValue {
    pub fn new<E: ConfigEnum>(value: E) -> Self {
        Self { info: E::INFO, index: value.index() }
    }

    pub fn from_orca_name(info: &'static EnumInfo, name: &str) -> Option<Self> {
        info.index_of_orca_name(name).map(|index| Self { info, index })
    }

    pub fn from_name(info: &'static EnumInfo, name: &str) -> Option<Self> {
        info.index_of(name).map(|index| Self { info, index })
    }

    /// `None` if there are not that many choices.
    pub fn from_index(info: &'static EnumInfo, index: usize) -> Option<Self> {
        (index < info.names.len()).then_some(Self { info, index: index as u8 })
    }

    pub fn info(self) -> &'static EnumInfo {
        self.info
    }

    pub fn index(self) -> u8 {
        self.index
    }

    /// The spelling in Orca's files.
    pub fn orca_name(self) -> &'static str {
        self.info.orca_names[self.index as usize]
    }

    /// The spelling in our own files.
    pub fn name(self) -> &'static str {
        self.info.names[self.index as usize]
    }

    pub fn get<E: ConfigEnum>(self) -> Option<E> {
        (self.info.type_name == E::INFO.type_name).then(|| E::from_index(self.index)).flatten()
    }
}

impl PartialEq for EnumValue {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.info.type_name == other.info.type_name
    }
}

impl fmt::Debug for EnumValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}::{:?}", self.info.type_name, self.orca_name())
    }
}

/// The value of any option.
///
/// `None` inside a list is Orca's `nil`: the slot is not set and takes its value from elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Float(f64),
    Percent(Percent),
    FloatOrPercent(FloatOrPercent),
    Point(DVec2),
    Str(Arc<str>),
    Enum(EnumValue),
    Bools(List<Option<bool>>),
    Ints(List<Option<i32>>),
    Floats(List<Option<f64>>),
    Percents(List<Option<Percent>>),
    FloatsOrPercents(List<Option<FloatOrPercent>>),
    Points(List<DVec2>),
    Strs(List<Arc<str>>),
    Enums(List<Option<EnumValue>>),
    PointGroups(List<Arc<[DVec2]>>),
}

// Thousands of presets are kept in memory.
const _: () = assert!(size_of::<Value>() <= 32);

/// Runs `$body` with `$list` bound to the list inside `$value`, or evaluates `$other` for scalars.
macro_rules! with_list {
    ($value:expr, $list:ident => $body:expr, _ => $other:expr) => {
        match $value {
            Value::Bools($list) => $body,
            Value::Ints($list) => $body,
            Value::Floats($list) => $body,
            Value::Percents($list) => $body,
            Value::FloatsOrPercents($list) => $body,
            Value::Points($list) => $body,
            Value::Strs($list) => $body,
            Value::Enums($list) => $body,
            Value::PointGroups($list) => $body,
            _ => $other,
        }
    };
}

/// As [`with_list`], for the lists that can contain `nil`.
macro_rules! with_nullable {
    ($value:expr, $list:ident => $body:expr, _ => $other:expr) => {
        match $value {
            Value::Bools($list) => $body,
            Value::Ints($list) => $body,
            Value::Floats($list) => $body,
            Value::Percents($list) => $body,
            Value::FloatsOrPercents($list) => $body,
            Value::Enums($list) => $body,
            _ => $other,
        }
    };
}

/// As [`with_list`] for a pair of lists that must have the same type; `$wrap` rebuilds the value.
macro_rules! with_list_pair {
    ($a:expr, $b:expr, ($x:ident, $y:ident, $wrap:ident) => $body:expr, _ => $other:expr) => {
        match ($a, $b) {
            (Value::Bools($x), Value::Bools($y)) => {
                let $wrap = Value::Bools;
                $body
            }
            (Value::Ints($x), Value::Ints($y)) => {
                let $wrap = Value::Ints;
                $body
            }
            (Value::Floats($x), Value::Floats($y)) => {
                let $wrap = Value::Floats;
                $body
            }
            (Value::Percents($x), Value::Percents($y)) => {
                let $wrap = Value::Percents;
                $body
            }
            (Value::FloatsOrPercents($x), Value::FloatsOrPercents($y)) => {
                let $wrap = Value::FloatsOrPercents;
                $body
            }
            (Value::Points($x), Value::Points($y)) => {
                let $wrap = Value::Points;
                $body
            }
            (Value::Strs($x), Value::Strs($y)) => {
                let $wrap = Value::Strs;
                $body
            }
            (Value::Enums($x), Value::Enums($y)) => {
                let $wrap = Value::Enums;
                $body
            }
            (Value::PointGroups($x), Value::PointGroups($y)) => {
                let $wrap = Value::PointGroups;
                $body
            }
            _ => $other,
        }
    };
}

impl Value {
    /// Number of elements of a list; `None` for scalars.
    pub fn list_len(&self) -> Option<usize> {
        with_list!(self, l => Some(l.len()), _ => None)
    }

    pub fn is_list(&self) -> bool {
        self.list_len().is_some()
    }

    /// Whether every slot is `nil`. Scalars and empty lists are not.
    pub fn is_nil(&self) -> bool {
        with_nullable!(self, l => !l.is_empty() && l.iter().all(Option::is_none), _ => false)
    }

    /// Whether the slot that [`List::at`] reads for `index` is `nil`.
    pub fn is_nil_at(&self, index: usize) -> bool {
        with_nullable!(self, l => matches!(l.get(index).or_else(|| l.first()), Some(None)), _ => false)
    }

    pub fn has_nil(&self) -> bool {
        with_nullable!(self, l => l.iter().any(Option::is_none), _ => false)
    }

    /// Builds a list of the same type from elements of this one and `other`: `pick` names the source of each slot.
    /// Out-of-range indices read the first element. Returns `None` unless both are lists of one type, or when a
    /// source is empty.
    pub fn assemble(&self, other: &Value, pick: impl IntoIterator<Item = Source>) -> Option<Value> {
        with_list_pair!(self, other, (a, b, wrap) => {
            pick.into_iter()
                .map(|source| {
                    let (list, index) = match source {
                        Source::This(i) => (a, i),
                        Source::Other(i) => (b, i),
                    };
                    list.get(index).or_else(|| list.first()).cloned()
                })
                .collect::<Option<Vec<_>>>()
                .map(|v| wrap(v.into()))
        }, _ => None)
    }

    /// The elements at `indices`, with out-of-range indices reading the first element. Scalars are returned as is.
    pub fn select(&self, indices: impl IntoIterator<Item = usize>) -> Value {
        self.assemble(self, indices.into_iter().map(Source::This)).unwrap_or_else(|| self.clone())
    }

    /// One list with the slots of all `parts`. `None` unless they are lists of one type.
    pub fn concat<'a>(parts: impl IntoIterator<Item = &'a Value>) -> Option<Value> {
        let slots = |v: &Value| v.list_len().map(|len| 0..len);
        let mut parts = parts.into_iter();
        let first = parts.next()?;
        slots(first)?;
        parts.try_fold(first.clone(), |all, part| {
            all.assemble(part, slots(&all)?.map(Source::This).chain(slots(part)?.map(Source::Other)))
        })
    }

    /// Truncates the list or repeats its first element (the first of `default` when empty) up to `len` elements.
    pub fn resized(&self, len: usize, default: &Value) -> Value {
        if self.list_len().is_none_or(|l| l == len) {
            return self.clone();
        }
        let empty = self.list_len() == Some(0);
        self.assemble(default, (0..len).map(|i| if empty { Source::Other(0) } else { Source::This(i) }))
            .unwrap_or_else(|| self.clone())
    }

    /// Replaces `nil` slots by the value `base` has for them.
    pub fn or_from(&self, base: &Value) -> Value {
        if !self.has_nil() {
            return self.clone();
        }
        let len = self.list_len().unwrap_or(0);
        self.assemble(
            base,
            (0..len).map(|i| if self.is_nil_at(i) { Source::Other(i) } else { Source::This(i) }),
        )
        .unwrap_or_else(|| self.clone())
    }

    /// The list with the slots that `unset` picks turned to `nil`. Lists that cannot hold `nil` stay as they are.
    pub fn with_nil(&self, unset: impl Fn(usize) -> bool) -> Value {
        fn cut<T: Clone>(list: &List<Option<T>>, unset: impl Fn(usize) -> bool) -> List<Option<T>> {
            list.iter().enumerate().map(|(i, v)| v.clone().filter(|_| !unset(i))).collect()
        }
        match self {
            Self::Bools(v) => Self::Bools(cut(v, unset)),
            Self::Ints(v) => Self::Ints(cut(v, unset)),
            Self::Floats(v) => Self::Floats(cut(v, unset)),
            Self::Percents(v) => Self::Percents(cut(v, unset)),
            Self::FloatsOrPercents(v) => Self::FloatsOrPercents(cut(v, unset)),
            Self::Enums(v) => Self::Enums(cut(v, unset)),
            _ => self.clone(),
        }
    }

    /// Equality that ignores the noise a trip through text or a UI field adds to numbers.
    pub fn is_close(&self, other: &Value) -> bool {
        fn close(a: f64, b: f64) -> bool {
            (a - b).abs() < 1e-4
        }
        fn all<T>(a: &[Option<T>], b: &[Option<T>], eq: impl Fn(&T, &T) -> bool) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|pair| match pair {
                    (Some(a), Some(b)) => eq(a, b),
                    (None, None) => true,
                    _ => false,
                })
        }
        fn amount(a: &FloatOrPercent, b: &FloatOrPercent) -> bool {
            a.is_percent() == b.is_percent() && close(a.number(), b.number())
        }
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => close(*a, *b),
            (Self::Percent(a), Self::Percent(b)) => close(a.0, b.0),
            (Self::FloatOrPercent(a), Self::FloatOrPercent(b)) => amount(a, b),
            (Self::Floats(a), Self::Floats(b)) => all(a, b, |a, b| close(*a, *b)),
            (Self::Percents(a), Self::Percents(b)) => all(a, b, |a, b| close(a.0, b.0)),
            (Self::FloatsOrPercents(a), Self::FloatsOrPercents(b)) => all(a, b, amount),
            _ => self == other,
        }
    }

    /// Feeds the value to a hasher; equal values feed equal bytes.
    pub(crate) fn hash_into(&self, h: &mut Fingerprint) {
        fn list<T>(h: &mut Fingerprint, items: &[T], each: impl Fn(&mut Fingerprint, &T)) {
            h.u64(items.len() as u64);
            items.iter().for_each(|item| each(h, item));
        }
        fn opt<T>(h: &mut Fingerprint, item: &Option<T>, each: impl Fn(&mut Fingerprint, &T)) {
            h.u64(item.is_some() as u64);
            if let Some(item) = item {
                each(h, item);
            }
        }
        fn amount(h: &mut Fingerprint, v: &FloatOrPercent) {
            h.u64(v.is_percent() as u64);
            h.f64(v.number());
        }
        fn points(h: &mut Fingerprint, v: &[DVec2]) {
            list(h, v, |h, p| {
                h.f64(p.x);
                h.f64(p.y);
            });
        }
        match self {
            Self::Bool(v) => h.u64(*v as u64),
            Self::Int(v) => h.u64(*v as u64),
            Self::Float(v) => h.f64(*v),
            Self::Percent(v) => h.f64(v.0),
            Self::FloatOrPercent(v) => amount(h, v),
            Self::Point(v) => points(h, &[*v]),
            Self::Str(v) => h.bytes(v.as_bytes()),
            Self::Enum(v) => h.u64(v.index as u64),
            Self::Bools(v) => list(h, v, |h, v| opt(h, v, |h, v| h.u64(*v as u64))),
            Self::Ints(v) => list(h, v, |h, v| opt(h, v, |h, v| h.u64(*v as u64))),
            Self::Floats(v) => list(h, v, |h, v| opt(h, v, |h, v| h.f64(*v))),
            Self::Percents(v) => list(h, v, |h, v| opt(h, v, |h, v| h.f64(v.0))),
            Self::FloatsOrPercents(v) => list(h, v, |h, v| opt(h, v, amount)),
            Self::Points(v) => points(h, v),
            Self::Strs(v) => list(h, v, |h, v| h.bytes(v.as_bytes())),
            Self::Enums(v) => list(h, v, |h, v| opt(h, v, |h, v| h.u64(v.index as u64))),
            Self::PointGroups(v) => list(h, v, |h, v| points(h, v)),
        }
    }
}

/// Where a slot built by [`Value::assemble`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    This(usize),
    Other(usize),
}

/// A 64-bit hash that is the same in every run and on every platform, so that cached slicing results can be keyed by it.
pub(crate) struct Fingerprint(u64);

impl Fingerprint {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub fn u64(&mut self, v: u64) {
        // The finalizer of MurmurHash3 applied to a running state.
        let mut x = self.0.rotate_left(23) ^ v.wrapping_mul(0x9FB2_1C65_1E98_DF25);
        x = (x ^ (x >> 33)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x = (x ^ (x >> 33)).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        self.0 = x ^ (x >> 33);
    }

    pub fn f64(&mut self, v: f64) {
        // -0.0 equals 0.0.
        self.u64(if v == 0.0 { 0 } else { v.to_bits() });
    }

    pub fn bytes(&mut self, v: &[u8]) {
        self.u64(v.len() as u64);
        for chunk in v.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.u64(u64::from_le_bytes(word));
        }
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

/// A Rust type that one kind of option is read and written as.
pub trait Setting: Clone + PartialEq + fmt::Debug + Send + Sync + 'static {
    /// Whether the type can represent `nil` slots.
    const NULLABLE: bool = false;

    /// `None` if the value has another type.
    fn from_value(value: &Value) -> Option<Self>;
    fn to_value(&self) -> Value;
}

/// An element of a [`List`].
pub trait Element: Clone + PartialEq + fmt::Debug + Send + Sync + 'static {
    /// What reading an empty list gives.
    fn fallback() -> Self;
}

macro_rules! scalar {
    ($($type:ty => $variant:ident, $fallback:expr;)+) => {$(
        impl Setting for $type {
            fn from_value(value: &Value) -> Option<Self> {
                match value {
                    Value::$variant(v) => Some(v.clone()),
                    _ => None,
                }
            }

            fn to_value(&self) -> Value {
                Value::$variant(self.clone())
            }
        }

        impl Element for $type {
            fn fallback() -> Self {
                $fallback
            }
        }
    )+};
}

scalar! {
    bool => Bool, false;
    i32 => Int, 0;
    f64 => Float, 0.0;
    Percent => Percent, Percent(0.0);
    FloatOrPercent => FloatOrPercent, FloatOrPercent::Value(0.0);
    DVec2 => Point, DVec2::ZERO;
    Arc<str> => Str, Arc::from("");
}

impl<E: ConfigEnum> Setting for E {
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Enum(v) => v.get(),
            _ => None,
        }
    }

    fn to_value(&self) -> Value {
        Value::Enum(EnumValue::new(*self))
    }
}

impl<E: ConfigEnum> Element for E {
    fn fallback() -> Self {
        E::from_index(0).expect("enumerations are not empty")
    }
}

impl Element for Arc<[DVec2]> {
    fn fallback() -> Self {
        Arc::from([])
    }
}

impl<T: Element> Element for Option<T> {
    fn fallback() -> Self {
        None
    }
}

/// Types that lists of nullable elements can hold.
pub trait NullableElement: Element {
    fn list(value: &Value) -> Option<List<Option<Self>>>;
    fn wrap(list: List<Option<Self>>) -> Value;
}

macro_rules! nullable {
    ($($type:ty => $variant:ident;)+) => {$(
        impl NullableElement for $type {
            fn list(value: &Value) -> Option<List<Option<Self>>> {
                match value {
                    Value::$variant(v) => Some(v.clone()),
                    _ => None,
                }
            }

            fn wrap(list: List<Option<Self>>) -> Value {
                Value::$variant(list)
            }
        }
    )+};
}

nullable! {
    bool => Bools;
    i32 => Ints;
    f64 => Floats;
    Percent => Percents;
    FloatOrPercent => FloatsOrPercents;
}

impl<E: ConfigEnum> NullableElement for E {
    fn list(value: &Value) -> Option<List<Option<Self>>> {
        let Value::Enums(list) = value else { return None };
        list.iter()
            .map(|v| v.map_or(Some(None), |v| v.get().map(Some)))
            .collect::<Option<Vec<_>>>()
            .map(Into::into)
    }

    fn wrap(list: List<Option<Self>>) -> Value {
        Value::Enums(list.iter().map(|v| v.map(EnumValue::new)).collect())
    }
}

impl<T: NullableElement> Setting for List<Option<T>> {
    const NULLABLE: bool = true;

    fn from_value(value: &Value) -> Option<Self> {
        T::list(value)
    }

    fn to_value(&self) -> Value {
        T::wrap(self.clone())
    }
}

impl<T: NullableElement> Setting for List<T> {
    fn from_value(value: &Value) -> Option<Self> {
        Some(T::list(value)?.iter().map(|v| v.clone().unwrap_or_else(T::fallback)).collect())
    }

    fn to_value(&self) -> Value {
        T::wrap(self.iter().cloned().map(Some).collect())
    }
}

macro_rules! plain_list {
    ($($type:ty => $variant:ident;)+) => {$(
        impl Setting for List<$type> {
            fn from_value(value: &Value) -> Option<Self> {
                match value {
                    Value::$variant(v) => Some(v.clone()),
                    _ => None,
                }
            }

            fn to_value(&self) -> Value {
                Value::$variant(self.clone())
            }
        }
    )+};
}

plain_list! {
    DVec2 => Points;
    Arc<str> => Strs;
    Arc<[DVec2]> => PointGroups;
}

macro_rules! into_value {
    ($($type:ty => $variant:ident;)+) => {$(
        impl From<$type> for Value {
            fn from(v: $type) -> Self {
                Self::$variant(v.into())
            }
        }

        impl From<&[$type]> for Value {
            fn from(v: &[$type]) -> Self {
                v.iter().cloned().collect::<Vec<$type>>().into()
            }
        }
    )+};
}

into_value! {
    bool => Bool;
    i32 => Int;
    f64 => Float;
    &str => Str;
    String => Str;
    Arc<str> => Str;
}

impl From<DVec2> for Value {
    fn from(v: DVec2) -> Self {
        Self::Point(v)
    }
}

impl From<Vec<bool>> for Value {
    fn from(v: Vec<bool>) -> Self {
        Self::Bools(v.into_iter().map(Some).collect())
    }
}

impl From<Vec<i32>> for Value {
    fn from(v: Vec<i32>) -> Self {
        Self::Ints(v.into_iter().map(Some).collect())
    }
}

impl From<Vec<f64>> for Value {
    fn from(v: Vec<f64>) -> Self {
        Self::Floats(v.into_iter().map(Some).collect())
    }
}

impl From<Vec<DVec2>> for Value {
    fn from(v: Vec<DVec2>) -> Self {
        Self::Points(v.into())
    }
}

impl From<Vec<&str>> for Value {
    fn from(v: Vec<&str>) -> Self {
        Self::Strs(v.into_iter().map(Arc::from).collect())
    }
}

impl From<Vec<String>> for Value {
    fn from(v: Vec<String>) -> Self {
        Self::Strs(v.into_iter().map(Arc::from).collect())
    }
}

impl From<Vec<Arc<str>>> for Value {
    fn from(v: Vec<Arc<str>>) -> Self {
        Self::Strs(v.into())
    }
}
