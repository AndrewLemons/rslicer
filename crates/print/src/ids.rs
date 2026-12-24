use std::fmt;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident($repr:ty);)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(pub $repr);

        impl $name {
            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }

            /// Panics if `index` does not fit, which takes more items than a print can hold.
            #[inline]
            pub fn from_index(index: usize) -> Self {
                Self(<$repr>::try_from(index).expect("id out of range"))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )*};
}

ids! {
    /// An object of the print. Copies of an object share the id, because they share all slicing results.
    ObjectId(u32);
    /// A region of an object: a part of its volume with one [`RegionConfig`](rslicer_config::RegionConfig).
    RegionId(u16);
    /// An object layer, counted from the bottom of the object. Raft layers are not object layers.
    LayerId(u32);
    /// An island of a layer: an index into the layer's [`IslandLayer`](crate::IslandLayer).
    IslandId(u32);
    /// A nozzle, from zero.
    ToolId(u8);
    /// A loaded filament, from zero. Settings count from one: see [`FilamentId::from_config`].
    FilamentId(u16);
}

impl LayerId {
    pub const FIRST: Self = Self(0);

    pub fn below(self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }

    pub const fn above(self) -> Self {
        Self(self.0 + 1)
    }
}

impl FilamentId {
    /// Reads a filament setting, where 1 is the first filament and 0 means "whichever is loaded".
    pub fn from_config(value: i32) -> Option<Self> {
        u16::try_from(value.checked_sub(1)?).ok().map(Self)
    }
}
