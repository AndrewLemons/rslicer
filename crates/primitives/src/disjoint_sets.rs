/// Numbers from zero that are sorted into groups by saying which of them belong together.
#[derive(Clone, Debug)]
pub struct DisjointSets {
    /// Another member of the group with a lower number, or itself for the lowest.
    parents: Vec<u32>,
}

impl DisjointSets {
    /// Each number starts in a group of its own.
    pub fn new(count: usize) -> Self {
        Self { parents: (0..u32::try_from(count).expect("more than 4 billion items")).collect() }
    }

    /// The lowest number of a group.
    pub fn root(&mut self, item: usize) -> usize {
        let mut item = item as u32;
        while self.parents[item as usize] != item {
            // Shortens the way for the next one who asks.
            let parent = self.parents[item as usize];
            self.parents[item as usize] = self.parents[parent as usize];
            item = self.parents[item as usize];
        }
        item as usize
    }

    /// Makes one group of those that two numbers are in. Tells whether they were apart.
    pub fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.root(a), self.root(b));
        self.parents[a.max(b)] = a.min(b) as u32;
        a != b
    }

    /// The numbers in each group, in the order of [`Self::groups`].
    pub fn members(&mut self) -> Vec<Vec<usize>> {
        let mut members = vec![Vec::new(); self.parents.len()];
        for item in 0..members.len() {
            members[self.root(item)].push(item);
        }
        members.retain(|group| !group.is_empty());
        members
    }

    /// Numbers the groups from zero, in the order of their lowest members: the group of each number, and how many there are.
    pub fn groups(mut self) -> (Vec<u32>, usize) {
        let roots: Vec<usize> = (0..self.parents.len()).map(|item| self.root(item)).collect();
        let (mut groups, mut count) = (self.parents, 0);
        for (item, root) in roots.into_iter().enumerate() {
            // The lowest member of a group comes first, and the others ask for its number.
            groups[item] = if root == item { count } else { groups[root] };
            count += u32::from(root == item);
        }
        (groups, count as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_numbers_are_in_a_group() {
        let mut sets = DisjointSets::new(9);
        let pairs = [(7, 3), (8, 1), (3, 5), (1, 8), (4, 4), (5, 8)];
        assert_eq!(pairs.map(|(a, b)| sets.join(a, b)), [true, true, true, false, false, true]);
        assert_eq!(sets.members(), [vec![0], vec![1, 3, 5, 7, 8], vec![2], vec![4], vec![6]]);
        assert_eq!((sets.root(7), sets.root(6)), (1, 6));
        assert_eq!(sets.groups(), (vec![0, 1, 2, 1, 3, 1, 4, 1, 1], 5));
        assert_eq!(DisjointSets::new(0).groups(), (vec![], 0));
    }
}
