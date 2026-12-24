//! Shared values that are copied when they are changed.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// A number that no other call in this process returns.
pub(crate) fn unique() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A value shared between clones until one of them changes it.
pub struct Shared<T>(Arc<Versioned<T>>);

struct Versioned<T> {
    value: T,
    version: u64,
    hash: OnceLock<u64>,
}

impl<T: Clone> Clone for Versioned<T> {
    fn clone(&self) -> Self {
        Self::new(self.value.clone())
    }
}

impl<T> Versioned<T> {
    fn new(value: T) -> Self {
        Self { value, version: unique(), hash: OnceLock::new() }
    }
}

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Versioned::new(value)))
    }

    /// Whether both are the same value in memory. Equal values need not be.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Changes with every [`Shared::edit`] and is never used for another value, unlike an address.
    pub fn version(&self) -> u64 {
        self.0.version
    }

    /// Remembers the result of hashing the value.
    pub(crate) fn hashed(&self, hash: impl FnOnce(&T) -> u64) -> u64 {
        *self.0.hash.get_or_init(|| hash(self))
    }
}

impl<T: Clone> Shared<T> {
    /// The value for changing, which is copied first if others share it.
    pub fn edit(&mut self) -> &mut T {
        let node = Arc::make_mut(&mut self.0);
        node.version = unique();
        node.hash = OnceLock::new();
        &mut node.value
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0.value
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || **self == **other
    }
}

impl<T: fmt::Debug> fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// Something in a [`List`].
pub trait Node: Clone {
    type Id: Copy + Eq;

    fn id(&self) -> Self::Id;
}

/// A list of shared nodes. Changing one node copies that node and the list of pointers.
pub struct List<T>(Arc<Vec<Arc<T>>>);

impl<T> List<T> {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Arc<T>> {
        self.0.iter()
    }

    pub fn first(&self) -> Option<&Arc<T>> {
        self.0.first()
    }

    pub fn last(&self) -> Option<&Arc<T>> {
        self.0.last()
    }

    /// Whether both lists are the same in memory.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: Node> List<T> {
    pub fn get(&self, id: T::Id) -> Option<&Arc<T>> {
        self.0.iter().find(|n| n.id() == id)
    }

    /// A node for changing.
    pub fn get_mut(&mut self, id: T::Id) -> Option<&mut T> {
        self.index_of(id).map(|i| self.at_mut(i))
    }

    pub fn index_of(&self, id: T::Id) -> Option<usize> {
        self.0.iter().position(|n| n.id() == id)
    }

    pub fn contains(&self, id: T::Id) -> bool {
        self.index_of(id).is_some()
    }

    /// The node at an index for changing.
    ///
    /// # Panics
    ///
    /// If the index is out of range.
    pub fn at_mut(&mut self, index: usize) -> &mut T {
        Arc::make_mut(&mut Arc::make_mut(&mut self.0)[index])
    }

    pub fn push(&mut self, node: impl Into<Arc<T>>) {
        Arc::make_mut(&mut self.0).push(node.into());
    }

    pub fn insert(&mut self, index: usize, node: impl Into<Arc<T>>) {
        let index = index.min(self.len());
        Arc::make_mut(&mut self.0).insert(index, node.into());
    }

    pub fn remove(&mut self, id: T::Id) -> Option<Arc<T>> {
        self.index_of(id).map(|i| Arc::make_mut(&mut self.0).remove(i))
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        if !self.0.iter().all(|n| keep(n)) {
            Arc::make_mut(&mut self.0).retain(|n| keep(n));
        }
    }

    /// Moves a node to another place in the list; the ones between shift.
    pub fn relocate(&mut self, id: T::Id, to: usize) {
        if let Some(from) = self.index_of(id) {
            let to = to.min(self.len() - 1);
            if from != to {
                let list = Arc::make_mut(&mut self.0);
                let node = list.remove(from);
                list.insert(to, node);
            }
        }
    }

    pub fn sort_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        if !self.0.is_sorted_by_key(|n| key(n)) {
            Arc::make_mut(&mut self.0).sort_by_key(|n| key(n));
        }
    }

    /// Changes the nodes that need it and leaves the others shared.
    pub fn edit_where(&mut self, needs: impl Fn(&T) -> bool, mut change: impl FnMut(&mut T)) {
        for index in 0..self.len() {
            if needs(&self.0[index]) {
                change(self.at_mut(index));
            }
        }
    }
}

impl<T> std::ops::Index<usize> for List<T> {
    type Output = Arc<T>;

    fn index(&self, index: usize) -> &Arc<T> {
        &self.0[index]
    }
}

impl<'a, T> IntoIterator for &'a List<T> {
    type Item = &'a Arc<T>;
    type IntoIter = std::slice::Iter<'a, Arc<T>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().map(Arc::new).collect()))
    }
}

impl<T> FromIterator<Arc<T>> for List<T> {
    fn from_iter<I: IntoIterator<Item = Arc<T>>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().collect()))
    }
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: PartialEq> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        let same = |(a, b): (&Arc<T>, &Arc<T>)| Arc::ptr_eq(a, b) || a == b;
        self.is_same(other) || (self.len() == other.len() && self.iter().zip(other).all(same))
    }
}

impl<T: fmt::Debug> fmt::Debug for List<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Item(u32, &'static str);

    impl Node for Item {
        type Id = u32;

        fn id(&self) -> u32 {
            self.0
        }
    }

    #[test]
    fn edits_copy_only_what_changes() {
        let old: List<Item> = [Item(1, "a"), Item(2, "b")].into_iter().collect();
        let mut new = old.clone();
        assert!(new.is_same(&old));
        new.retain(|_| true);
        new.edit_where(|_| false, |_| ());
        assert!(new.is_same(&old), "nothing changed");
        new.get_mut(2).unwrap().1 = "c";
        assert!(Arc::ptr_eq(&old[0], &new[0]));
        assert_eq!((old[1].1, new[1].1), ("b", "c"));
        assert_ne!(old, new);
    }

    #[test]
    fn versions_follow_edits() {
        let mut a = Shared::new(1);
        let b = a.clone();
        assert_eq!(a.version(), b.version());
        *a.edit() = 2;
        assert_ne!(a.version(), b.version());
        assert_eq!((*a, *b), (2, 1));
    }

    #[test]
    fn relocating_shifts_the_others() {
        let mut list: List<Item> = (0..4).map(|i| Item(i, "")).collect();
        list.relocate(0, 2);
        assert_eq!(list.iter().map(|n| n.0).collect::<Vec<_>>(), [1, 2, 0, 3]);
        list.relocate(3, 0);
        assert_eq!(list.iter().map(|n| n.0).collect::<Vec<_>>(), [3, 1, 2, 0]);
    }
}
