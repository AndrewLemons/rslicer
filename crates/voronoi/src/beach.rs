//! The beach line: an ordered sequence with search, insertion and removal at a known node.
//!
//! Nodes live in small chunks of ids. Compared with a balanced tree this halves the memory per node, and a search touches
//! few cache lines.

use crate::site::SiteRef;

const CHUNK: usize = 32;

/// A break point between two neighbouring arcs, and the diagram edge it traces.
#[derive(Clone, Copy, Debug)]
pub struct Break {
    pub left: SiteRef,
    pub right: SiteRef,
    /// Half-edge whose origin is still open; [`NONE`] for the break inside a segment's own arc.
    pub edge: u32,
    /// Serial number of the pending circle event that ends the arc on the left of this break; zero when there is none.
    pub event: u32,
}

#[derive(Clone, Debug)]
struct Node {
    data: Break,
    prev: u32,
    next: u32,
    chunk: u32,
}

#[derive(Clone, Debug)]
struct Chunk {
    len: usize,
    ids: [u32; CHUNK],
}

pub const NONE: u32 = u32::MAX;

#[derive(Debug, Default)]
pub struct BeachLine {
    nodes: Vec<Node>,
    free_nodes: Vec<u32>,
    chunks: Vec<Chunk>,
    free_chunks: Vec<u32>,
    /// Chunk ids from left to right; none of them is empty.
    order: Vec<u32>,
}

impl BeachLine {
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.free_nodes.clear();
        self.chunks.clear();
        self.free_chunks.clear();
        self.order.clear();
    }

    pub fn get(&self, id: u32) -> &Break {
        &self.nodes[id as usize].data
    }

    pub fn get_mut(&mut self, id: u32) -> &mut Break {
        &mut self.nodes[id as usize].data
    }

    pub fn prev(&self, id: u32) -> u32 {
        self.nodes[id as usize].prev
    }

    pub fn next(&self, id: u32) -> u32 {
        self.nodes[id as usize].next
    }

    pub fn last(&self) -> u32 {
        self.order.last().map_or(NONE, |&c| {
            let chunk = &self.chunks[c as usize];
            chunk.ids[chunk.len - 1]
        })
    }

    /// The first node for which `is_before` is false; [`NONE`] past the end.
    pub fn search(&self, mut is_before: impl FnMut(&Break) -> bool) -> u32 {
        let first = |c: &u32| self.chunks[*c as usize].ids[0];
        let chunks = self.order.partition_point(|c| is_before(self.get(first(c))));
        let Some(c) = chunks.checked_sub(1) else {
            return self.order.first().map_or(NONE, first);
        };
        let chunk = &self.chunks[self.order[c] as usize];
        let i = 1 + chunk.ids[1..chunk.len].partition_point(|&id| is_before(self.get(id)));
        if i < chunk.len { chunk.ids[i] } else { self.order.get(chunks).map_or(NONE, first) }
    }

    /// Inserts in front of `position`, or at the end for [`NONE`].
    pub fn insert_before(&mut self, position: u32, data: Break) -> u32 {
        let prev = if position == NONE { self.last() } else { self.prev(position) };
        let neighbour = if position == NONE { prev } else { position };
        let (mut chunk, mut at) = if neighbour == NONE {
            let c = self.new_chunk();
            self.order.push(c);
            (c, 0)
        } else {
            let c = self.nodes[neighbour as usize].chunk;
            (c, self.index_in_chunk(c, neighbour) + usize::from(position == NONE))
        };
        if self.chunks[chunk as usize].len == CHUNK {
            let right = self.split(chunk);
            if at > CHUNK / 2 {
                (chunk, at) = (right, at - CHUNK / 2);
            }
        }

        let node = Node { data, prev, next: position, chunk };
        let id = if let Some(id) = self.free_nodes.pop() {
            self.nodes[id as usize] = node;
            id
        } else {
            self.nodes.push(node);
            self.nodes.len() as u32 - 1
        };
        if prev != NONE {
            self.nodes[prev as usize].next = id;
        }
        if position != NONE {
            self.nodes[position as usize].prev = id;
        }
        let chunk = &mut self.chunks[chunk as usize];
        chunk.ids.copy_within(at..chunk.len, at + 1);
        chunk.ids[at] = id;
        chunk.len += 1;
        id
    }

    pub fn remove(&mut self, id: u32) {
        let Node { prev, next, chunk: c, .. } = self.nodes[id as usize];
        if prev != NONE {
            self.nodes[prev as usize].next = next;
        }
        if next != NONE {
            self.nodes[next as usize].prev = prev;
        }
        self.free_nodes.push(id);
        let at = self.index_in_chunk(c, id);
        let chunk = &mut self.chunks[c as usize];
        chunk.ids.copy_within(at + 1..chunk.len, at);
        chunk.len -= 1;
        if chunk.len == 0 {
            self.order.retain(|&other| other != c);
            self.free_chunks.push(c);
        }
    }

    fn index_in_chunk(&self, chunk: u32, id: u32) -> usize {
        let chunk = &self.chunks[chunk as usize];
        chunk.ids[..chunk.len].iter().position(|&other| other == id).expect("node is listed in its chunk")
    }

    fn new_chunk(&mut self) -> u32 {
        let empty = Chunk { len: 0, ids: [NONE; CHUNK] };
        if let Some(c) = self.free_chunks.pop() {
            self.chunks[c as usize] = empty;
            c
        } else {
            self.chunks.push(empty);
            self.chunks.len() as u32 - 1
        }
    }

    /// Moves the right half of a full chunk to a new one.
    fn split(&mut self, left: u32) -> u32 {
        let right = self.new_chunk();
        let mut ids = [NONE; CHUNK];
        ids[..CHUNK / 2].copy_from_slice(&self.chunks[left as usize].ids[CHUNK / 2..]);
        self.chunks[left as usize].len = CHUNK / 2;
        self.chunks[right as usize] = Chunk { len: CHUNK / 2, ids };
        for &id in &ids[..CHUNK / 2] {
            self.nodes[id as usize].chunk = right;
        }
        let place = self.order.iter().position(|&c| c == left).expect("chunk is listed");
        self.order.insert(place + 1, right);
        right
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(edge: u32) -> Break {
        Break { left: SiteRef::new(0), right: SiteRef::new(0), edge, event: 0 }
    }

    #[test]
    fn behaves_like_a_sorted_vector() {
        let (mut line, mut model) = (BeachLine::default(), Vec::<u32>::new());
        let mut state = 5u32;
        for step in 0..20_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let key = state >> 12;
            let at = model.partition_point(|&k| k < key);
            let found = line.search(|b| b.edge < key);
            assert_eq!(model.get(at).copied(), (found != NONE).then(|| line.get(found).edge));
            // Grow, then shrink to nothing.
            if (state >> 5) % 100 < if step < 8000 { 80 } else { 20 } {
                line.insert_before(found, numbered(key));
                model.insert(at, key);
            } else if found != NONE {
                line.remove(found);
                model.remove(at);
            }
        }
        let mut walked = Vec::new();
        let mut id = line.last();
        while id != NONE {
            walked.push(line.get(id).edge);
            id = line.prev(id);
        }
        walked.reverse();
        assert_eq!(walked, model);
    }
}
