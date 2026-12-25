//! Which filaments print the colours of models.

use std::collections::BTreeSet;

use anyhow::Result;
use rslicer_config::color::Lab;
use rslicer_formats::{Scene, change_filaments};
use rslicer_mesh::MAX_STATE;
use rslicer_model::{Color, Object};

use crate::guard;
use crate::models::Models;

/// Patches of colour smaller than this, in mm, are not followed.
const DETAIL: f64 = 0.2;
/// Colours that differ less are hard to tell apart.
const SAME: f32 = 2.0;
/// How many colours are listed for each filament.
const LISTED: usize = 4;

/// What there is to print with.
#[derive(Clone, Copy)]
pub enum Filaments<'a> {
    Colored(&'a [Color]),
    /// So many, of which nobody said what colour they have.
    Any(usize),
}

/// Models that have their filaments.
#[derive(Default)]
pub struct Coloring {
    pub objects: Vec<Object>,
    /// The colours of the models, each with a filament counted from zero. Empty if there are not several.
    pub colors: Vec<(Color, usize)>,
    /// The colours that filaments of [`Filaments::Any`] should have.
    pub chosen: Option<Vec<Color>>,
    /// There are several colours, but just one filament.
    pub is_plain: bool,
}

/// The objects as if they had no colours.
pub fn ignore(files: Vec<Models>) -> Vec<Object> {
    let mut objects = Vec::new();
    for Models { scene, numbered } in files {
        let first = objects.len();
        objects.extend(scene.objects);
        if !numbered.is_empty() {
            clear(&mut objects[first..]);
        }
    }
    objects
}

fn clear(objects: &mut [Object]) {
    for object in objects {
        object.set_filament(0);
        object.parts.edit_where(|p| p.filament().is_some(), |p| p.set_filament(None));
        object.parts.edit_where(|p| !p.paint.color.is_empty(), |p| p.paint.color = Default::default());
    }
}

/// Gives each colour of the models the filament that looks most like it.
// Orca: OrcaSlicer.cpp::convert_obj_cluster_colors, which does this for OBJ files in assembly lists only.
pub fn assign(files: Vec<Models>, filaments: Filaments) -> Result<Coloring> {
    let count = match filaments {
        Filaments::Colored(colors) => colors.len(),
        Filaments::Any(count) => count,
    };
    if count < 2 {
        let is_plain = has_several(&files);
        return Ok(Coloring { objects: ignore(files), is_plain, ..Coloring::default() });
    }

    let mut all = Scene::default();
    let mut colors = Vec::new();
    // Objects whose filaments are numbers of colours, and where these begin in `colors`.
    let mut numbered = Vec::new();
    for file in files {
        let (first, start) = (all.objects.len(), colors.len());
        all.objects.extend(file.scene.objects);
        all.surfaces.extend(file.scene.surfaces.into_iter().map(|mut surface| {
            surface.object += first;
            surface
        }));
        if !file.numbered.is_empty() {
            numbered.push((first..all.objects.len(), start));
            colors.extend(file.numbered);
        }
    }
    let most = if matches!(filaments, Filaments::Any(_)) { count } else { MAX_STATE as usize };
    let palette = match all.surfaces.is_empty() {
        true => Default::default(),
        false => all.palette(most, DETAIL, guard::monitor())?,
    };
    let painted = colors.len();
    colors.extend(&palette.colors);
    if colors.iter().map(|color| color.0).collect::<BTreeSet<_>>().len() < 2 {
        // A single colour is no wish for a certain filament, and often just the default of a program.
        numbered.into_iter().for_each(|(objects, _)| clear(&mut all.objects[objects]));
        return Ok(Coloring { objects: all.objects, ..Coloring::default() });
    }

    let (slots, chosen) = match filaments {
        Filaments::Colored(filaments) => (colors.iter().map(|c| nearest(*c, filaments).0).collect(), None),
        Filaments::Any(count) => {
            let (slots, chosen) = choose(&colors, count);
            (slots, Some(chosen))
        }
    };
    palette.apply(&mut all, &slots[painted..]);
    for (objects, start) in numbered {
        for object in &mut all.objects[objects] {
            change_filaments(object, |number| slots.get(start + number).copied().unwrap_or(0));
        }
    }
    let colors = colors.into_iter().zip(slots).collect();
    Ok(Coloring { objects: all.objects, colors, chosen, is_plain: false })
}

fn has_several(files: &[Models]) -> bool {
    let mut colors: BTreeSet<[u8; 4]> = BTreeSet::new();
    for file in files {
        colors.extend(file.numbered.iter().map(|color| color.0));
        for looks in file.scene.surfaces.iter().map(|surface| &surface.looks) {
            if !looks.corner_colors.is_empty() || looks.materials.iter().any(|m| m.image.is_some()) {
                return true;
            }
            colors.extend(looks.materials.iter().map(|material| material.color.0));
        }
    }
    colors.len() > 1
}

/// The filament that looks most like a colour, and how different it still is.
fn nearest(color: Color, filaments: &[Color]) -> (usize, f32) {
    let lab = |Color([r, g, b, _]): Color| Lab::new([r, g, b]);
    let color = lab(color);
    let distances = filaments.iter().map(|filament| color.distance(&lab(*filament))).enumerate();
    distances.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, f32::INFINITY))
}

/// Gives filaments the colours they are needed for, in order, until there are no more.
fn choose(colors: &[Color], count: usize) -> (Vec<usize>, Vec<Color>) {
    let mut chosen: Vec<Color> = Vec::new();
    let slots = colors.iter().map(|color| match nearest(*color, &chosen) {
        (_, distance) if distance > SAME && chosen.len() < count => {
            chosen.push(*color);
            chosen.len() - 1
        }
        (slot, _) => slot,
    });
    let slots = slots.collect();
    (slots, chosen)
}

/// Prints which filament is for which colour.
pub fn tell(coloring: &Coloring) {
    if coloring.is_plain {
        eprintln!(
            "the models have several colors; repeat --filament to print them with more than one filament"
        );
    }
    let slots: BTreeSet<usize> = coloring.colors.iter().map(|(_, slot)| *slot).collect();
    for slot in slots {
        let colors: BTreeSet<String> =
            coloring.colors.iter().filter(|(_, s)| *s == slot).map(|(color, _)| color.to_string()).collect();
        let listed: Vec<&str> = colors.iter().take(LISTED).map(String::as_str).collect();
        let more = match colors.len() - listed.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        eprintln!("filament {} prints {}{more}", slot + 1, listed.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use rslicer_formats::{Format, Options, read_scene};

    use super::*;

    const RED: Color = Color::rgb(255, 0, 0);
    const BLUE: Color = Color::rgb(0, 0, 255);

    /// A tetrahedron with a red and a blue half.
    fn two_colors() -> Models {
        let ply = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\n\
            element face 4\nproperty list uchar int vertex_indices\nproperty uchar red\nproperty uchar green\n\
            property uchar blue\nend_header\n0 0 0\n10 0 0\n0 10 0\n0 0 10\n\
            3 0 2 1 255 0 0\n3 0 1 3 255 0 0\n3 0 3 2 0 0 255\n3 1 2 3 0 0 255\n";
        let scene = read_scene(ply.as_bytes(), Format::Ply, "a.ply", None, Options::default()).unwrap();
        Models { scene, numbered: Vec::new() }
    }

    fn states(object: &Object) -> Vec<u8> {
        object.parts[0].paint.color.states().filter(|state| *state > 0).collect()
    }

    #[test]
    fn colors_get_the_filaments_that_look_like_them() {
        let filaments = [Color::rgb(255, 255, 255), Color::rgb(20, 20, 200), Color::rgb(220, 30, 10)];
        let found = assign(vec![two_colors()], Filaments::Colored(&filaments)).unwrap();
        assert_eq!(states(&found.objects[0]), [2, 3]);
        let slot = |wanted| found.colors.iter().find(|(color, _)| *color == wanted).map(|(_, slot)| *slot);
        assert_eq!((slot(RED), slot(BLUE)), (Some(2), Some(1)));
        assert!(found.chosen.is_none());
    }

    #[test]
    fn filaments_without_colors_take_those_of_the_models() {
        let found = assign(vec![two_colors(), two_colors()], Filaments::Any(4)).unwrap();
        let mut chosen = found.chosen.unwrap();
        chosen.sort_by_key(|color| color.0);
        assert_eq!(chosen, [BLUE, RED]);
        assert_eq!(states(&found.objects[1]), [1, 2]);

        let found = assign(vec![two_colors()], Filaments::Any(1)).unwrap();
        assert!(found.is_plain && found.colors.is_empty() && states(&found.objects[0]).is_empty());
    }

    #[test]
    fn numbers_of_colors_become_filaments() {
        let mut models = two_colors();
        models.scene.surfaces.clear();
        models.numbered = vec![BLUE, RED];
        models.scene.objects[0].set_filament(1);
        let filament = |filaments| {
            let models = Models { scene: models.scene.clone(), numbered: models.numbered.clone() };
            assign(vec![models], filaments).unwrap().objects[0].filament()
        };
        assert_eq!(filament(Filaments::Colored(&[RED, BLUE])), 0);
        assert_eq!(filament(Filaments::Any(2)), 1);
        assert_eq!(filament(Filaments::Any(1)), 0);
    }
}
