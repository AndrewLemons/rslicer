//! The connected bodies of an object.

use rslicer_config::Step;
use rslicer_geometry::{AreaOps, ExPolygonRef, Point, Rect, mm_to_units_f64};
use rslicer_print::{IslandId, IslandLayer, Job, LayerId, Layered, SliceError};

/// Which islands belong together. Those that lie on each other are one body.
#[derive(Clone, Debug)]
pub(crate) struct Bodies {
    of_islands: Layered<Vec<u32>>,
    bounds: Vec<Rect>,
}

impl Bodies {
    /// Returns nothing if there is just one body.
    // Orca: ConnectedBodies.cpp::connected_bodies
    pub fn new(job: &Job, islands: &Layered<IslandLayer>) -> Result<Option<Self>, SliceError> {
        let touching = job.par_layers(Step::Shells, islands.len(), |layer| {
            let mut pairs = Vec::new();
            let (upper, Some(lower)) = (&islands[layer], islands.below(layer)) else { return Ok(pairs) };
            for (i, a) in upper.areas().iter().enumerate() {
                for (j, b) in lower.areas().iter().enumerate() {
                    if overlap((a, upper.bounds(id(i))), (b, lower.bounds(id(j)))) {
                        pairs.push((i as u32, j as u32));
                    }
                }
            }
            Ok(pairs)
        })?;
        let mut starts = Vec::with_capacity(islands.len());
        let mut count = 0;
        for (_, layer) in islands.iter() {
            starts.push(count);
            count += layer.areas().len() as u32;
        }
        let mut sets: Vec<u32> = (0..count).collect();
        for (layer, pairs) in touching.iter().skip(1) {
            let (upper, lower) = (starts[layer.index()], starts[layer.index() - 1]);
            for (i, j) in pairs {
                let (a, b) = (find(&mut sets, upper + i), find(&mut sets, lower + j));
                sets[a.max(b) as usize] = a.min(b);
            }
        }
        // Roots are the first islands of their bodies.
        let mut numbers = vec![u32::MAX; count as usize];
        let mut bounds: Vec<Rect> = Vec::new();
        let mut of_layer = |layer: LayerId| {
            let of_island = |i: usize| {
                let root = find(&mut sets, starts[layer.index()] + i as u32) as usize;
                let own = islands[layer].bounds(id(i));
                if numbers[root] == u32::MAX {
                    numbers[root] = bounds.len() as u32;
                    bounds.push(own);
                }
                let body = numbers[root];
                bounds[body as usize] = bounds[body as usize].union(own);
                body
            };
            (0..islands[layer].areas().len()).map(of_island).collect::<Vec<_>>()
        };
        let of_islands = islands.iter().map(|(layer, _)| of_layer(layer)).collect();
        Ok((bounds.len() > 1).then_some(Self { of_islands, bounds }))
    }

    pub fn len(&self) -> usize {
        self.bounds.len()
    }

    pub fn bounds(&self, body: usize) -> Rect {
        self.bounds[body]
    }

    /// The body that an area covers most.
    // Orca: Fill.cpp::infill_body
    pub fn under(&self, layer: LayerId, islands: &IslandLayer, area: &ExPolygonRef<'_>) -> Option<usize> {
        let bounds = area.bounds();
        let mut candidates = (0..islands.areas().len()).filter(|&i| islands.bounds(id(i)).intersects(bounds));
        let first = candidates.next()?;
        let Some(second) = candidates.next() else { return Some(self.of_islands[layer][first] as usize) };
        let shared =
            |i: &usize| islands.areas().get(*i).map_or(0.0, |island| island.intersection(area).area());
        let all = [first, second].into_iter().chain(candidates).map(|i| (i, shared(&i)));
        let most = all.reduce(|a, b| if b.1 > a.1 { b } else { a }).filter(|m| m.1 > 0.0);
        most.map(|(i, _)| self.of_islands[layer][i] as usize)
    }

    /// The body at a point, or no farther from it than a millimeter.
    // Orca: PrintObject.cpp::separated_body_at
    pub fn at(&self, layer: LayerId, islands: &IslandLayer, p: Point) -> Option<usize> {
        let nearest = islands.at(p).or_else(|| {
            let limit = mm_to_units_f64(1.0);
            let near = islands.areas().iter().enumerate().filter_map(|(i, area)| {
                islands.bounds(id(i)).inflated(limit).contains(p).then_some(())?;
                Some((i, area.closest_point(p)?.distance(p))).filter(|(_, distance)| *distance < limit)
            });
            near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| id(i))
        });
        nearest.map(|island| self.of_islands[layer][island.index()] as usize)
    }
}

fn id(island: usize) -> IslandId {
    IslandId::from_index(island)
}

fn find(sets: &mut [u32], mut i: u32) -> u32 {
    while sets[i as usize] != i {
        sets[i as usize] = sets[sets[i as usize] as usize];
        i = sets[i as usize];
    }
    i
}

fn overlap((a, a_bounds): (ExPolygonRef<'_>, Rect), (b, b_bounds): (ExPolygonRef<'_>, Rect)) -> bool {
    a_bounds.intersects(b_bounds) && !a.intersection(&b).is_empty()
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{MultiPolygon, Polygon};

    use super::*;

    fn islands(layers: &[&[i32]]) -> Layered<IslandLayer> {
        let square = |x: &i32| {
            let corner = |x, y| Point::new(x * 100_000, y * 100_000);
            Polygon::from(Rect::new(corner(*x, 0), corner(x + 3, 2)))
        };
        layers.iter().map(|xs| IslandLayer::new(xs.iter().map(square).collect::<Vec<_>>().merged())).collect()
    }

    #[test]
    fn islands_on_each_other_are_one_body() {
        let job = Job::default();
        // The first two grow together above. The last one never touches them, and one floats over it.
        let layers = islands(&[&[0, 4, 10], &[2, 10], &[10], &[], &[10]]);
        let bodies = Bodies::new(&job, &layers).unwrap().unwrap();
        assert_eq!(bodies.len(), 3);
        let at = |layer: usize, x: i32| {
            bodies.at(
                LayerId::from_index(layer),
                &layers[LayerId::from_index(layer)],
                Point::new(x * 100_000, 100_000),
            )
        };
        assert_eq!(
            [at(0, 1), at(0, 5), at(1, 3), at(0, 11), at(2, 11), at(4, 11)],
            [0, 0, 0, 1, 1, 2].map(Some)
        );
        assert_eq!(at(3, 1), None);
        assert_eq!(bodies.bounds(0), Rect::new(Point::ZERO, Point::new(700_000, 200_000)));
        let area = MultiPolygon::from(layers[LayerId::FIRST].areas().clone());
        assert_eq!(bodies.under(LayerId::FIRST, &layers[LayerId::FIRST], &area.get(2).unwrap()), Some(1));
        assert!(Bodies::new(&job, &islands(&[&[0], &[1]])).unwrap().is_none());
    }
}
