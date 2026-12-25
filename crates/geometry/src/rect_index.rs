use std::ops::ControlFlow;

use crate::Rect;
use crate::bvh::Bvh;

/// Finds the boxes that meet a place without a look at all of them.
#[derive(Clone, Debug)]
pub struct RectIndex {
    boxes: Vec<Rect>,
    tree: Bvh<Rect>,
}

impl RectIndex {
    pub fn new(boxes: Vec<Rect>) -> Self {
        let tree = Bvh::build(&boxes);
        Self { boxes, tree }
    }

    pub fn boxes(&self) -> &[Rect] {
        &self.boxes
    }

    /// The indices of the boxes that intersect `place`, in ascending order.
    pub fn near(&self, place: Rect) -> Vec<usize> {
        let mut found = Vec::new();
        let _ = self.tree.visit(
            |bounds| bounds.intersects(place),
            |slot| {
                let item = self.tree.item(slot) as usize;
                if self.boxes[item].intersects(place) {
                    found.push(item);
                }
                ControlFlow::Continue(())
            },
        );
        found.sort_unstable();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    #[test]
    fn it_finds_what_a_look_at_all_boxes_finds() {
        let boxes: Vec<Rect> = (0..500)
            .map(|i: i32| {
                let corner = Point::new(i * 7919 % 1000, i * 104_729 % 1000);
                Rect::new(corner, Point::new(corner.x + i % 40, corner.y + i % 60))
            })
            .chain([Rect::EMPTY])
            .collect();
        let index = RectIndex::new(boxes.clone());
        for place in &boxes {
            let all: Vec<usize> = (0..boxes.len()).filter(|&i| boxes[i].intersects(*place)).collect();
            assert_eq!(index.near(*place), all);
        }
        assert!(RectIndex::new(Vec::new()).near(boxes[0]).is_empty());
    }
}
