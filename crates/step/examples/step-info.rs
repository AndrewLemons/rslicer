//! Prints what is in STEP files as a line of JSON each: `step-info FILE [DEFLECTION [ANGLE]]`.

use std::time::Instant;

use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::Monitor;
use rslicer_step::{Node, Quality, Step};

fn walk(nodes: &[Node], by: DAffine3, depth: usize, visit: &mut impl FnMut(&Node, DAffine3, usize)) {
    for node in nodes {
        let by = by * node.transform;
        visit(node, by, depth);
        walk(&node.nodes, by, depth + 1, visit);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |index: usize, or: f64| args.get(index).and_then(|a| a.parse().ok()).unwrap_or(or);
    let quality = Quality { deflection: number(1, 0.003), angle: number(2, 0.5) };
    let start = Instant::now();
    let read = |data: &[u8]| {
        let step = Step::open(data, Monitor::NONE)?;
        let read = start.elapsed().as_secs_f64();
        step.mesh(&quality, Monitor::NONE).map(|model| (read, model))
    };
    let data = match std::fs::read(&args[0]) {
        Ok(data) => data,
        Err(error) => return println!("{{\"error\": \"{error}\"}}"),
    };
    let (read, model) = match read(&data) {
        Ok(done) => done,
        Err(error) => return println!("{{\"error\": \"{error}\"}}"),
    };
    let time = start.elapsed().as_secs_f64();
    let (mut triangles, mut open, mut crowded, mut solids, mut bodies) = (0, 0, 0, 0, 0);
    let (mut volume, mut area) = (0.0, 0.0);
    let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
    walk(&model.roots, DAffine3::IDENTITY, 0, &mut |node, by, depth| {
        let part = node.part.map(|part| &model.parts[part as usize]);
        if std::env::var_os("TREE").is_some() {
            let names = part.iter().flat_map(|part| &part.bodies).map(|body| {
                let kind = if body.is_solid { "solid" } else { "sheet" };
                format!("{kind} {} {:?}", body.mesh.triangles().len(), body.colors)
            });
            eprintln!("{}{:?} {:?}", "  ".repeat(depth), node.name, names.collect::<Vec<_>>());
        }
        for body in part.iter().flat_map(|part| &part.bodies) {
            let stats = body.mesh.stats();
            triangles += body.mesh.triangles().len();
            bodies += 1;
            solids += usize::from(body.is_solid);
            if body.is_solid {
                open += stats.open_edges;
                crowded += stats.crowded_edges;
                volume += stats.volume * by.matrix3.determinant().abs();
            }
            area += stats.area * by.matrix3.determinant().abs().powf(2.0 / 3.0);
            let bounds = body.mesh.bounds_transformed(&by);
            (low, high) = (low.min(bounds.min), high.max(bounds.max));
        }
    });
    for problem in &model.problems {
        eprintln!("{problem}");
    }
    println!(
        "{{\"tris\": {triangles}, \"vol\": {volume}, \"area\": {area}, \"open\": {open}, \"crowded\": {crowded}, \
         \"solids\": {solids}, \"bodies\": {bodies}, \"problems\": {}, \"read\": {read:.4}, \"time\": {time:.4}, \
         \"lo\": {:?}, \"hi\": {:?}}}",
        model.problems.len(),
        low.to_array().map(|x| if x.is_finite() { x } else { 0.0 }),
        high.to_array().map(|x| if x.is_finite() { x } else { 0.0 }),
    );
}
