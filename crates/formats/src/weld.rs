//! Joins the corners of loose triangles.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use rayon::prelude::*;
use rslicer_geometry::glam::Vec3;
use rslicer_mesh::MeshBuilder;
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::error::{FormatError, Result};

/// Triangles of a [`Piece`]. Most corners that belong together are close to each other in files, so nearly all are joined
/// within a piece, which then takes a third of the memory.
pub(crate) const PIECE: usize = 1 << 16;

/// Some consecutive triangles of a file. Corners at the same place are joined within the piece only.
pub(crate) struct Piece {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
}

impl Piece {
    pub fn new(corners: impl ExactSizeIterator<Item = [Vec3; 3]>) -> Result<Self> {
        let mut builder = MeshBuilder::with_capacity(corners.len());
        corners.for_each(|triangle| builder.triangle(triangle));
        let (vertices, triangles) = builder.build()?.into_parts();
        Ok(Self { vertices, triangles })
    }
}

/// Finds corners at the same place. Vertices are in order of first use, whatever the number of threads.
pub(crate) fn weld(corners: &[[Vec3; 3]]) -> Result<(Vec<Vec3>, Vec<[u32; 3]>)> {
    let pieces = corners.par_chunks(PIECE).map(|corners| Piece::new(corners.iter().copied()));
    join(pieces.collect::<Result<_>>()?)
}

/// Puts pieces together, in their order.
pub(crate) fn join(mut pieces: Vec<Piece>) -> Result<(Vec<Vec3>, Vec<[u32; 3]>)> {
    const SHARDS: usize = 64;
    let count: usize = pieces.iter().map(|piece| piece.triangles.len()).sum();
    if count >= (u32::MAX / 3) as usize {
        return Err(FormatError::TooLarge("the mesh".into()));
    }
    if pieces.len() <= 1 {
        return Ok(pieces.pop().map(|piece| (piece.vertices, piece.triangles)).unwrap_or_default());
    }
    // Vertices are numbered through all pieces at first.
    let mut starts = vec![0u32];
    for piece in &pieces {
        starts.push(starts[starts.len() - 1] + piece.vertices.len() as u32);
    }
    let total = starts[pieces.len()] as usize;
    let key = |v: Vec3| v.to_array().map(f32::to_bits);
    let shard = |key: [u32; 3]| {
        let mixed =
            key.iter().fold(0u64, |h, k| (h.rotate_left(21) ^ *k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        (mixed >> 58) as usize
    };
    // The vertices of each piece by shard, and where each shard ends.
    let sorted: Vec<(Vec<u32>, [u32; SHARDS + 1])> = pieces
        .par_iter()
        .map(|piece| {
            let mut ends = [0; SHARDS + 1];
            piece.vertices.iter().for_each(|v| ends[shard(key(*v)) + 1] += 1);
            for i in 0..SHARDS {
                ends[i + 1] += ends[i];
            }
            let (mut next, mut order) = (ends, vec![0; piece.vertices.len()]);
            for (i, v) in piece.vertices.iter().enumerate() {
                let next = &mut next[shard(key(*v))];
                order[*next as usize] = i as u32;
                *next += 1;
            }
            (order, ends)
        })
        .collect();
    let zeros = || -> Vec<AtomicU32> { (0..total).into_par_iter().map(|_| AtomicU32::new(0)).collect() };
    // For each vertex the first one at the same place.
    let first = zeros();
    (0..SHARDS).into_par_iter().for_each(|shard| {
        let part = |piece: usize| {
            let (order, ends) = &sorted[piece];
            &order[ends[shard] as usize..ends[shard + 1] as usize]
        };
        let count = (0..pieces.len()).map(|piece| part(piece).len()).sum();
        let mut known = FxHashMap::with_capacity_and_hasher(count, FxBuildHasher);
        for piece in 0..pieces.len() {
            for &v in part(piece) {
                let number = starts[piece] + v;
                let place = key(pieces[piece].vertices[v as usize]);
                first[number as usize].store(*known.entry(place).or_insert(number), Relaxed);
            }
        }
    });
    drop(sorted);
    let first: Vec<u32> = first.into_par_iter().map(AtomicU32::into_inner).collect();
    let mut numbers = vec![0u32; total];
    let mut vertices = Vec::new();
    let is_first = |v: usize| first[v] as usize == v;
    vertices.reserve_exact((0..total).into_par_iter().filter(|v| is_first(*v)).count());
    for (piece, &start) in pieces.iter_mut().zip(&starts) {
        for (v, position) in (start as usize..).zip(std::mem::take(&mut piece.vertices)) {
            if is_first(v) {
                numbers[v] = vertices.len() as u32;
                vertices.push(position);
            }
        }
    }
    pieces.par_iter_mut().zip(&starts).for_each(|(piece, start)| {
        for v in piece.triangles.as_flattened_mut() {
            *v = numbers[first[(*v + start) as usize] as usize];
        }
    });
    drop((first, numbers));
    let mut triangles = Vec::with_capacity(count);
    // Each piece goes as soon as it is copied.
    pieces.into_iter().for_each(|piece| triangles.extend(piece.triangles));
    Ok((vertices, triangles))
}

#[cfg(test)]
mod tests {
    use rslicer_mesh::{Mesh, shapes};

    use super::*;

    #[test]
    fn welding_in_parallel_gives_the_same_as_one_by_one() {
        let sphere = shapes::sphere(10.0, 600);
        let mut corners: Vec<_> = (0..sphere.triangles().len()).map(|t| sphere.corners(t)).collect();
        assert!(corners.len() > 2 * PIECE);
        let check = |corners: &[[Vec3; 3]]| {
            let (vertices, triangles) = weld(corners).unwrap();
            assert_eq!(Mesh::new(vertices, triangles).unwrap(), Mesh::from_soup(corners).unwrap());
        };
        check(&corners);
        // Neighbours in different pieces.
        let count = corners.len();
        corners = (0..count).map(|i| corners[i * 7919 % count]).collect();
        check(&corners);
        check(&[]);
        check(&corners[..1]);
        corners[PIECE + 5][1].y = f32::NAN;
        assert!(weld(&corners).is_err());
    }
}
