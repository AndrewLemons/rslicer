//! Shapes that are triangles already, from AP242.

use std::sync::Arc;

use rslicer_geometry::glam::DVec3;
use rustc_hash::FxHashMap;

use crate::budget::Budget;
use crate::error::{Problem, StepError, What};
use crate::limits;
use crate::p21::{Arg, File, Id, Kind};

/// Triangles with the face that each is from.
#[derive(Default)]
pub struct Triangles {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    pub face_of: Vec<Id>,
    pub problems: Vec<Problem>,
    lists: FxHashMap<Id, Arc<Vec<u32>>>,
}

impl Triangles {
    pub fn add(&mut self, file: &File, id: Id, length: f64, budget: &Budget) -> Result<(), StepError> {
        let result = self.shape(file, id, length, budget, limits::NESTING);
        match result {
            Err(Failure::Problem(problem)) => self.lose(problem),
            Err(Failure::Stop(error)) => return Err(error),
            Ok(()) => {}
        }
        Ok(())
    }

    /// Leaves out a face that is damaged somewhere in the middle.
    fn lose(&mut self, problem: Problem) {
        self.triangles.truncate(self.face_of.len());
        self.problems.push(problem);
    }

    fn shape(
        &mut self,
        file: &File,
        id: Id,
        length: f64,
        budget: &Budget,
        depth: usize,
    ) -> Result<(), Failure> {
        let depth = depth.checked_sub(1).ok_or(What::TooDeep.at(id))?;
        let kind = file.kind(id)?;
        let args = file.args(id)?;
        budget.work(64).map_err(Failure::Stop)?;
        if matches!(kind, Kind::TessellatedSolid | Kind::TessellatedShell) {
            for face in args.get(1).references()? {
                match self.shape(file, face, length, budget, depth) {
                    Err(Failure::Problem(problem)) => self.lose(problem),
                    other => other?,
                }
            }
            return Ok(());
        }
        let (at, is_simple) = match kind {
            Kind::TriangulatedFace => (5, true),
            Kind::ComplexTriangulatedFace => (5, false),
            Kind::TriangulatedSurfaceSet => (4, true),
            Kind::ComplexTriangulatedSurfaceSet => (4, false),
            _ => return Err(What::Unsupported(file.keyword(id)).at(id).into()),
        };
        let points = self.list(file, args.get(1).reference()?, length)?;
        // Which points of the list are meant. All in order if there are none.
        let chosen = args.get(at).counts()?;
        let wrong = What::Invalid("a triangle has a corner that does not exist").at(id);
        let corner = |index: usize| {
            let index = index.checked_sub(1)?;
            let index = if chosen.is_empty() { index } else { chosen.get(index)?.checked_sub(1)? };
            points.get(index).copied()
        };
        if is_simple {
            let corners = args.get(at + 1).counts()?;
            budget.triangles(corners.len() / 3).map_err(Failure::Stop)?;
            for t in corners.as_chunks::<3>().0 {
                let t = [corner(t[0]), corner(t[1]), corner(t[2])];
                let [Some(a), Some(b), Some(c)] = t else { return Err(wrong.into()) };
                self.triangles.push([a, b, c]);
            }
        } else {
            for (list, is_strip) in [(args.get(at + 1), true), (args.get(at + 2), false)] {
                if list.is_null() {
                    continue;
                }
                let lists: Vec<Arg> = list.list()?.iter().collect();
                for list in lists {
                    let corners = list.counts()?;
                    budget.triangles(corners.len().saturating_sub(2)).map_err(Failure::Stop)?;
                    for i in 2..corners.len() {
                        let t = match (is_strip, i % 2 == 0) {
                            (false, _) => [corners[0], corners[i - 1], corners[i]],
                            (true, true) => [corners[i - 2], corners[i - 1], corners[i]],
                            (true, false) => [corners[i - 1], corners[i - 2], corners[i]],
                        };
                        let [Some(a), Some(b), Some(c)] = t.map(corner) else { return Err(wrong.into()) };
                        self.triangles.push([a, b, c]);
                    }
                }
            }
        }
        self.face_of.resize(self.triangles.len(), id);
        Ok(())
    }

    /// Numbers of the points of a list, which many faces share.
    fn list(&mut self, file: &File, id: Id, length: f64) -> Result<Arc<Vec<u32>>, Failure> {
        if let Some(list) = self.lists.get(&id) {
            return Ok(list.clone());
        }
        if file.kind(id)? != Kind::CoordinatesList {
            return Err(What::Expected("a list of coordinates").at(id).into());
        }
        let args = file.args(id)?;
        let numbers = args.get(args.len().saturating_sub(1)).reals()?;
        let (all, rest) = numbers.as_chunks::<3>();
        if !rest.is_empty() {
            return Err(What::Expected("three coordinates for each point").at(id).into());
        }
        if self.points.len() + all.len() > 2 * limits::TRIANGLES {
            return Err(Failure::Stop(StepError::TooLarge("the number of points")));
        }
        let first = self.points.len() as u32;
        self.points.extend(all.iter().map(|p| DVec3::from_array(*p) * length));
        let list = Arc::new((first..self.points.len() as u32).collect::<Vec<u32>>());
        self.lists.insert(id, list.clone());
        Ok(list)
    }
}

enum Failure {
    Problem(Problem),
    Stop(StepError),
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}
