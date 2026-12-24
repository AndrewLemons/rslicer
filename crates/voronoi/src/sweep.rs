//! Fortune's sweep line for points and segments, after `boost::polygon::voronoi_builder`.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use rslicer_primitives::Point;
use rslicer_primitives::glam::DVec2;

use crate::beach::{BeachLine, Break, NONE};
use crate::circle::{TOLERANCE, circle, right_beyond};
use crate::diagram::Assembler;
use crate::search::break_is_before;
use crate::site::{SiteRecord, SiteRef};

/// The moment an arc shrinks to nothing: its neighbours meet in the centre of a circle.
#[derive(Clone, Copy, Debug)]
struct Vanishing {
    sites: [SiteRef; 3],
    center: DVec2,
    /// Sweep position, with the bound of its error.
    right: f64,
    error: f64,
}

/// Queue entry for the event with this serial number at the break `node`.
#[derive(Clone, Copy, Debug)]
struct Queued {
    /// The earliest sweep position at which the event can be.
    earliest: f64,
    node: u32,
    serial: u32,
}

impl Ord for Queued {
    /// Reversed, because `BinaryHeap` pops the greatest first.
    fn cmp(&self, other: &Self) -> Ordering {
        other.earliest.total_cmp(&self.earliest).then_with(|| other.serial.cmp(&self.serial))
    }
}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Queued {}

/// Working memory of the sweep, reusable between diagrams.
#[derive(Debug, Default)]
pub struct Sweep {
    beach: BeachLine,
    queue: BinaryHeap<Queued>,
    /// The pending event of each break, indexed by node.
    events: Vec<Vanishing>,
    /// Breaks inside the arcs of segments, removed when the sweep reaches the end of the segment.
    open_segments: BinaryHeap<Reverse<(Point, u32)>>,
    serial: u32,
}

impl Sweep {
    /// Runs the sweep over distinct sites in sweep order.
    pub fn run(&mut self, sites: &[SiteRecord], out: &mut Assembler) {
        self.beach.clear();
        self.queue.clear();
        self.open_segments.clear();
        self.serial = 0;

        let mut next = self.start(sites, out);
        loop {
            while self.queue.peek().is_some_and(|q| self.beach.get(q.node).event != q.serial) {
                self.queue.pop();
            }
            let site = sites.get(next).map(|s| f64::from(s.start.x));
            match (site, self.queue.peek()) {
                (None, None) => break,
                (Some(x), Some(q)) if q.earliest <= x => {
                    let node = q.node;
                    let event = self.events[node as usize];
                    if event.error > 0.0 && event.right + event.error >= x {
                        let beyond = self.beyond(sites, node, x as i64);
                        if beyond > 0.0 {
                            self.postpone(node, (x + beyond).max(x.next_up()));
                            continue;
                        }
                    }
                    self.close_first(sites, node, out);
                }
                (None, Some(q)) => {
                    let node = q.node;
                    self.close_first(sites, node, out);
                }
                (Some(_), _) => next = self.add_sites(sites, next, out),
            }
        }
    }

    /// Replaces the position of the event at the head of the queue by a better one.
    fn postpone(&mut self, node: u32, right: f64) {
        let event = &mut self.events[node as usize];
        event.right = right;
        event.error = right.abs() * f64::EPSILON;
        if let Some(mut head) = self.queue.peek_mut() {
            head.earliest = right;
        }
    }

    /// Sets up the first arcs and returns the index of the next site.
    fn start(&mut self, sites: &[SiteRecord], out: &mut Assembler) -> usize {
        if sites.len() < 2 {
            return sites.len();
        }
        let x = sites[0].start.x;
        let aligned = sites.iter().take_while(|s| s.start.x == x && s.end.x == x).count();
        if aligned == 1 {
            let (first, second) = (SiteRef::new(0), SiteRef::new(1));
            self.split_arc(sites, first, first, second, NONE, out);
            return 2;
        }
        // Everything on the first vertical line has a horizontal bisector with its neighbour.
        for i in 1..aligned {
            let (left, right) = (SiteRef::new(i - 1), SiteRef::new(i));
            let edge = out.add_bisector(sites, left, right);
            self.beach.insert_before(NONE, Break { left, right, edge, event: 0 });
        }
        aligned
    }

    /// Handles the site at `first`, together with all segments that start in the same point if it is a segment.
    fn add_sites(&mut self, sites: &[SiteRecord], first: usize, out: &mut Assembler) -> usize {
        let p = sites[first].start;
        let mut last = first + 1;
        if sites[first].is_segment() {
            last += sites[last..].iter().take_while(|s| s.is_segment() && s.start == p).count();
        } else {
            while let Some(&Reverse((end, node))) = self.open_segments.peek()
                && end == p
            {
                self.open_segments.pop();
                self.beach.remove(node);
            }
        }

        let mut right = self.beach.search(|b| break_is_before(sites, b.left, b.right, p));
        for site in (first..last).map(SiteRef::new) {
            // The side of the new arc that faces upwards along the beach line sees a segment from its end.
            let upper = if sites[site.index() as usize].is_segment() { site.reversed() } else { site };
            if right == NONE {
                let left = self.beach.last();
                let Break { left: l, right: arc, .. } = *self.beach.get(left);
                right = self.split_arc(sites, arc, arc, site, NONE, out);
                self.schedule(sites, l, arc, site, right);
            } else {
                let Break { left: arc_right, right: r, .. } = *self.beach.get(right);
                let left = self.beach.prev(right);
                let new = if left == NONE {
                    self.split_arc(sites, arc_right, arc_right, site, right, out)
                } else {
                    self.beach.get_mut(right).event = 0;
                    let Break { left: l, right: arc_left, .. } = *self.beach.get(left);
                    let new = self.split_arc(sites, arc_left, arc_right, site, right, out);
                    self.schedule(sites, l, arc_left, site, new);
                    new
                };
                self.schedule(sites, upper, arc_right, r, right);
                right = new;
            }
        }
        last
    }

    /// Puts the arc of `site` inside the arc seen as `arc_left` from its left end and `arc_right` from its right end.
    /// Returns the left one of the new breaks, which go in front of `position`.
    fn split_arc(
        &mut self,
        sites: &[SiteRecord],
        arc_left: SiteRef,
        arc_right: SiteRef,
        site: SiteRef,
        mut position: u32,
        out: &mut Assembler,
    ) -> u32 {
        let record = &sites[site.index() as usize];
        let upper = if record.is_segment() { site.reversed() } else { site };
        let edge = out.add_bisector(sites, arc_right, site);
        position = self
            .beach
            .insert_before(position, Break { left: upper, right: arc_right, edge: edge ^ 1, event: 0 });
        if record.is_segment() {
            position =
                self.beach.insert_before(position, Break { left: site, right: upper, edge: NONE, event: 0 });
            self.open_segments.push(Reverse((record.end, position)));
        }
        self.beach.insert_before(position, Break { left: arc_left, right: site, edge, event: 0 })
    }

    /// Queues the end of the arc of `s2`, whose right break is `node`.
    fn schedule(&mut self, sites: &[SiteRecord], s1: SiteRef, s2: SiteRef, s3: SiteRef, node: u32) {
        if let Some(c) = circle(&s1.load(sites), &s2.load(sites), &s3.load(sites)) {
            self.serial += 1;
            self.beach.get_mut(node).event = self.serial;
            let event = Vanishing { sites: [s1, s2, s3], center: c.center, right: c.right, error: c.error };
            if self.events.len() <= node as usize {
                self.events.resize(node as usize + 1, event);
            }
            self.events[node as usize] = event;
            self.queue.push(Queued { earliest: c.right - c.error, node, serial: self.serial });
        }
    }

    /// The exact position of the event at `node`, relative to `base`.
    fn beyond(&self, sites: &[SiteRecord], node: u32, base: i64) -> f64 {
        let [s1, s2, s3] = self.events[node as usize].sites.map(|s| s.load(sites));
        right_beyond(&s1, &s2, &s3, base)
    }

    fn close_first(&mut self, sites: &[SiteRecord], node: u32, out: &mut Assembler) {
        let node = self.first_of_neighbours(sites, node);
        self.close_arc(sites, node, out);
    }

    /// Of the event at `node` and those of the arcs beside it, the one that happens first. Events further apart along the
    /// beach line do not affect each other, so their order is free.
    fn first_of_neighbours(&self, sites: &[SiteRecord], mut node: u32) -> u32 {
        // Each step goes to an earlier event, so this ends; the limit is for errors of the last ulp.
        for _ in 0..64 {
            let start = node;
            for other in [self.beach.prev(start), self.beach.next(start)] {
                if other == NONE || self.beach.get(other).event == 0 {
                    continue;
                }
                let (a, b) = (&self.events[node as usize], &self.events[other as usize]);
                let near = (a.right - b.right).abs() <= a.error + b.error;
                // Coinciding vertices are merged, whichever comes first.
                if near && (a.center - b.center).abs().max_element() <= TOLERANCE {
                    continue;
                }
                let earlier = if near && a.error + b.error > 0.0 {
                    let base = a.right.round() as i64;
                    self.beyond(sites, other, base) < self.beyond(sites, node, base)
                } else {
                    b.right < a.right
                };
                if earlier {
                    node = other;
                }
            }
            if node == start {
                break;
            }
        }
        node
    }

    fn close_arc(&mut self, sites: &[SiteRecord], node: u32, out: &mut Assembler) {
        let left = self.beach.prev(node);
        let Break { right: mut s3, edge: right_edge, .. } = *self.beach.get(node);
        // Only arcs between two traced breaks get an event.
        debug_assert!(left != NONE && right_edge != NONE && self.beach.get(left).edge != NONE);
        if left == NONE {
            return;
        }
        let Break { left: s1, edge: left_edge, .. } = *self.beach.get(left);
        let (r1, r3) = (&sites[s1.index() as usize], s3.load(sites));
        if !r1.is_segment() && r3.is_segment() && r3.b == r1.start {
            s3 = s3.reversed();
        }
        let edge = out.join(sites, s1, s3, self.events[node as usize].center, left_edge, right_edge);
        self.beach.get_mut(node).event = 0;
        self.beach.remove(node);
        *self.beach.get_mut(left) = Break { left: s1, right: s3, edge, event: 0 };

        let before = self.beach.prev(left);
        if before != NONE {
            let outer = self.beach.get(before).left;
            self.schedule(sites, outer, s1, s3, left);
        }
        let after = self.beach.next(left);
        if after != NONE {
            let outer = self.beach.get(after).right;
            self.beach.get_mut(after).event = 0;
            self.schedule(sites, s1, s3, outer, after);
        }
    }
}
