//! Writes small STEP files, so that tests can say what is in them.
#![allow(dead_code)]

use std::fmt::Write;

pub type Id = usize;
pub type P = [f64; 3];

#[derive(Default)]
pub struct Writer {
    text: String,
    count: Id,
    faces: Vec<Id>,
    pub solids: Vec<Id>,
}

pub fn refs(ids: &[Id]) -> String {
    ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(",")
}

impl Writer {
    pub fn add(&mut self, body: impl AsRef<str>) -> Id {
        self.count += 1;
        writeln!(self.text, "#{}={};", self.count, body.as_ref()).unwrap();
        self.count
    }

    pub fn point(&mut self, [x, y, z]: P) -> Id {
        self.add(format!("CARTESIAN_POINT('',({x:?},{y:?},{z:?}))"))
    }

    pub fn direction(&mut self, [x, y, z]: P) -> Id {
        self.add(format!("DIRECTION('',({x:?},{y:?},{z:?}))"))
    }

    pub fn frame(&mut self, origin: P, z: P, x: P) -> Id {
        let (origin, z, x) = (self.point(origin), self.direction(z), self.direction(x));
        self.add(format!("AXIS2_PLACEMENT_3D('',#{origin},#{z},#{x})"))
    }

    pub fn vertex(&mut self, p: P) -> Id {
        let p = self.point(p);
        self.add(format!("VERTEX_POINT('',#{p})"))
    }

    pub fn line(&mut self, [a, b]: [Id; 2], from: P, to: P) -> Id {
        let origin = self.point(from);
        let direction = self.direction([0, 1, 2].map(|i| to[i] - from[i]));
        let vector = self.add(format!("VECTOR('',#{direction},1.)"));
        let line = self.add(format!("LINE('',#{origin},#{vector})"));
        self.edge([a, b], line)
    }

    /// A whole circle, or a part of one going to the left around z.
    pub fn circle(&mut self, ends: [Id; 2], origin: P, z: P, x: P, radius: f64) -> Id {
        let frame = self.frame(origin, z, x);
        let circle = self.add(format!("CIRCLE('',#{frame},{radius:?})"));
        self.edge(ends, circle)
    }

    pub fn edge(&mut self, [a, b]: [Id; 2], curve: Id) -> Id {
        self.add(format!("EDGE_CURVE('',#{a},#{b},#{curve},.T.)"))
    }

    pub fn surface(&mut self, keyword: &str, frame: Id, rest: &str) -> Id {
        self.add(format!("{keyword}('',#{frame}{rest})"))
    }

    pub fn face(&mut self, surface: Id, same: bool, loops: &[&[(Id, bool)]]) -> Id {
        let flag = |flag: bool| if flag { ".T." } else { ".F." };
        let mut bounds = Vec::new();
        for around in loops {
            let edges: Vec<Id> = around
                .iter()
                .map(|(edge, forward)| self.add(format!("ORIENTED_EDGE('',*,*,#{edge},{})", flag(*forward))))
                .collect();
            let around = self.add(format!("EDGE_LOOP('',({}))", refs(&edges)));
            bounds.push(self.add(format!("FACE_BOUND('',#{around},.T.)")));
        }
        let face = self.add(format!("ADVANCED_FACE('',({}),#{surface},{})", refs(&bounds), flag(same)));
        self.faces.push(face);
        face
    }

    /// Of all faces since the last one.
    pub fn solid(&mut self) -> Id {
        let shell = self.add(format!("CLOSED_SHELL('',({}))", refs(&self.faces)));
        self.faces.clear();
        let solid = self.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
        self.solids.push(solid);
        solid
    }

    pub fn block(&mut self, low: P, size: P) -> Id {
        let at = |i: usize| [0, 1, 2].map(|k| low[k] + if i >> k & 1 == 1 { size[k] } else { 0.0 });
        let vertices: Vec<Id> = (0..8).map(|i| self.vertex(at(i))).collect();
        let mut edges = std::collections::HashMap::new();
        for (loops, normal, x) in [
            ([0, 2, 3, 1], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]),
            ([4, 5, 7, 6], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0, 1, 5, 4], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
            ([2, 6, 7, 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            ([0, 4, 6, 2], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([1, 3, 7, 5], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ] {
            let around: Vec<(Id, bool)> = (0..4)
                .map(|i| {
                    let (a, b) = (loops[i], loops[(i + 1) % 4]);
                    let key = (a.min(b), a.max(b));
                    let edge = *edges.entry(key).or_insert_with(|| {
                        self.line([vertices[key.0], vertices[key.1]], at(key.0), at(key.1))
                    });
                    (edge, a < b)
                })
                .collect();
            let frame = self.frame(at(loops[0]), normal, x);
            let plane = self.surface("PLANE", frame, "");
            self.face(plane, true, &[&around]);
        }
        self.solid()
    }

    /// Lengths in mm and angles in radians, unless other units are given.
    pub fn context(&mut self, length: Option<&str>) -> Id {
        let mm = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let length = match length {
            Some("INCH") => {
                let size = self.add(format!("LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#{mm})"));
                self.add(format!("(CONVERSION_BASED_UNIT('INCH',#{size})LENGTH_UNIT()NAMED_UNIT(#{size}))"))
            }
            Some(prefix) => self.add(format!("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT({prefix},.METRE.))")),
            None => mm,
        };
        let angle = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        self.add(format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle}))\
             REPRESENTATION_CONTEXT('',''))"
        ))
    }

    /// Gives a product with a representation of its items. Returns both.
    pub fn product(&mut self, name: &str, items: &[Id], context: Id) -> [Id; 2] {
        let product = self.add(format!("PRODUCT('id','{name}','',())"));
        let formation = self.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let definition = self.add(format!("PRODUCT_DEFINITION('','',#{formation},$)"));
        let shape = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
        let items = refs(items);
        let of = self.add(format!("ADVANCED_BREP_SHAPE_REPRESENTATION('',({items}),#{context})"));
        self.add(format!("SHAPE_DEFINITION_REPRESENTATION(#{shape},#{of})"));
        [definition, of]
    }

    /// Puts a product into another, moving `from` to `to`.
    pub fn place(&mut self, child: [Id; 2], parent: [Id; 2], from: Id, to: Id, is_reversed: bool) {
        let usage =
            self.add(format!("NEXT_ASSEMBLY_USAGE_OCCURRENCE('1','use','',#{},#{},$)", parent[0], child[0]));
        let shape = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{usage})"));
        let (first, second, from, to) =
            if is_reversed { (parent[1], child[1], to, from) } else { (child[1], parent[1], from, to) };
        let by = self.add(format!("ITEM_DEFINED_TRANSFORMATION('','',#{from},#{to})"));
        let relation = self.add(format!(
            "(REPRESENTATION_RELATIONSHIP('','',#{first},#{second})\
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{by})SHAPE_REPRESENTATION_RELATIONSHIP())"
        ));
        self.add(format!("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{relation},#{shape})"));
    }

    pub fn color(&mut self, item: Id, [r, g, b]: P) {
        let color = self.add(format!("COLOUR_RGB('',{r:?},{g:?},{b:?})"));
        let color = self.add(format!("FILL_AREA_STYLE_COLOUR('',#{color})"));
        let fill = self.add(format!("FILL_AREA_STYLE('',(#{color}))"));
        let fill = self.add(format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let side = self.add(format!("SURFACE_SIDE_STYLE('',(#{fill}))"));
        let usage = self.add(format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = self.add(format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        self.add(format!("STYLED_ITEM('',(#{style}),#{item})"));
    }

    /// A file with all solids in one product.
    pub fn whole(mut self) -> String {
        let context = self.context(None);
        let solids = std::mem::take(&mut self.solids);
        self.product("part", &solids, context);
        self.file()
    }

    pub fn file(self) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
            self.text
        )
    }
}

pub const X: P = [1.0, 0.0, 0.0];
pub const Y: P = [0.0, 1.0, 0.0];
pub const Z: P = [0.0, 0.0, 1.0];
pub const O: P = [0.0; 3];
