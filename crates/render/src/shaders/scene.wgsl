// Backdrop ---------------------------------------------------------------------------------------

struct BackdropOut {
    @builtin(position) position: vec4f,
    @location(0) y: f32,
}

@vertex fn backdrop_vs(@builtin(vertex_index) i: u32) -> BackdropOut {
    let p = vec2f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0);
    return BackdropOut(vec4f(p, 0.0, 1.0), p.y * 0.5 + 0.5);
}

@fragment fn backdrop_fs(in: BackdropOut) -> @location(0) vec4f {
    return vec4f(mix(g.bottom.rgb, g.top.rgb, in.y), 1.0);
}

// Beds -------------------------------------------------------------------------------------------

struct BedIn {
    // Origin and size.
    @location(0) rect: vec4f,
    // Round, active, how much further the plate goes in front.
    @location(1) flags: vec4f,
    @location(2) excluded: vec4f,
    // Corners of what is printed on it.
    @location(3) print: vec4f,
}

struct BedOut {
    @builtin(position) position: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) size: vec2f,
    @location(2) @interpolate(flat) flags: vec4f,
    @location(3) @interpolate(flat) excluded: vec4f,
    @location(4) @interpolate(flat) print: vec4f,
}

@group(1) @binding(0) var bed_print: texture_2d<f32>;
@group(1) @binding(1) var bed_print_sampler: sampler;

const BED_MARGIN = 6.0;

@vertex fn bed_vs(@builtin(vertex_index) i: u32, bed: BedIn) -> BedOut {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u));
    let local = mix(vec2f(-BED_MARGIN, -BED_MARGIN - bed.flags.z), bed.rect.zw + BED_MARGIN, corner);
    let world = vec3f(bed.rect.xy + local, -0.02);
    return BedOut(g.clip * vec4f(world, 1.0), local, bed.rect.zw, bed.flags, bed.excluded, bed.print);
}

fn grid_line(p: vec2f, step: f32, width: f32) -> f32 {
    let q = p / step;
    let d = abs(fract(q - 0.5) - 0.5) * step;
    let aa = fwidth(p);
    let line = 1.0 - smoothstep(vec2f(0.0), aa, d - width);
    // Fade out before the lines merge into a moiré.
    let fade = 1.0 - smoothstep(vec2f(0.15), vec2f(0.45), aa / step);
    return max(line.x * fade.x, line.y * fade.y);
}

@fragment fn bed_fs(in: BedOut) -> @location(0) vec4f {
    let half = in.size * 0.5;
    let p = in.local - half;
    let radius = select(8.0, half.x + BED_MARGIN, in.flags.x > 0.5);
    let front = vec2f(0.0, in.flags.z * 0.5);
    let q = abs(p + front) - (half + front + BED_MARGIN) + radius;
    let edge = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    let inside_print = select(max(abs(p.x) - half.x, abs(p.y) - half.y), length(p) - half.x, in.flags.x > 0.5);
    let aa = max(fwidth(edge), 1e-4);
    let on_print = (in.local - in.print.xy) / (in.print.zw - in.print.xy);
    let ink = textureSample(bed_print, bed_print_sampler, vec2f(on_print.x, 1.0 - on_print.y)).r;
    let coverage = 1.0 - smoothstep(-aa, 0.0, edge);
    if coverage <= 0.0 { discard; }

    let below = g.eye.w < 0.5 && g.eye.z < 0.0 || g.back.z < 0.0;
    var color = g.bed.rgb;
    let active_bed = in.flags.y;
    let minor = grid_line(in.local, 10.0, 0.0) * 0.35;
    let major = grid_line(in.local, 50.0, 0.05) * 0.9;
    let lines = max(minor, major) * mix(0.35, 1.0, active_bed) * step(inside_print, 0.0);
    color = mix(color, g.grid.rgb, lines);

    let e = in.excluded;
    if e.z > e.x && all(in.local > e.xy) && all(in.local < e.zw) {
        let hatch = abs(fract((in.local.x + in.local.y) / 6.0) - 0.5) * 6.0;
        color = mix(color, g.grid.rgb, 0.25 + 0.6 * (1.0 - smoothstep(0.0, fwidth(hatch) + 0.5, hatch)));
    }
    let is_on_print = all(on_print >= vec2f(0.0)) && all(on_print <= vec2f(1.0));
    color = mix(color, g.grid.rgb, select(0.0, ink, is_on_print) * mix(0.3, 0.8, active_bed));
    // The printable limit, and a frame in the accent colour around the active plate.
    let limit = 1.0 - smoothstep(0.0, max(fwidth(inside_print), 0.15), abs(inside_print) - 0.1);
    color = mix(color, g.grid.rgb, limit * 0.9);
    let frame = 1.0 - smoothstep(aa, aa * 2.0, abs(edge + aa * 1.5));
    color = mix(color, mix(g.grid.rgb, g.accent.rgb, active_bed), frame);
    return vec4f(color, coverage * select(1.0, 0.35, below));
}

// Meshes -----------------------------------------------------------------------------------------

struct MeshIn {
    @location(0) position: vec3f,
    @location(1) m0: vec4f,
    @location(2) m1: vec4f,
    @location(3) m2: vec4f,
    // Colour and opacity.
    @location(4) color: vec4f,
    // Normal.z below which a face counts as overhang, 1 for a skin, bottom and top of the marked heights.
    @location(5) extra: vec4f,
}

struct MeshOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) overhang: f32,
    @location(3) @interpolate(flat) band: vec2f,
}

fn mesh_world(in: MeshIn) -> vec3f {
    let p = vec4f(in.position, 1.0);
    return vec3f(dot(in.m0, p), dot(in.m1, p), dot(in.m2, p));
}

@vertex fn mesh_vs(in: MeshIn) -> MeshOut {
    let world = mesh_world(in);
    // A skin is in the same place as the surface below it. Half a pixel closer is enough to win.
    let shown = world + towards_viewer(world) * mm_per_pixel(world) * 0.5 * in.extra.y;
    return MeshOut(g.clip * vec4f(shown, 1.0), world, in.color, in.extra.x, in.extra.zw);
}

@fragment fn mesh_fs(in: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    // Derivatives first: they are undefined after a discard.
    let across = cross(dpdx(in.world), dpdy(in.world));
    if cut_away(in.world) { discard; }
    let view = towards_viewer(in.world);
    var n = normalize(across);
    // The derivative normal has no reliable sign, but a visible face always looks at the viewer.
    n = select(-n, n, dot(n, view) > 0.0);
    if !front {
        // Seen from inside: through a hole, or a section. Flat hatching reads as cut material.
        let stripe = fract((in.position.x + in.position.y) / (9.0 * g.scale));
        let ink = mix(in.color.rgb, vec3f(0.0), 0.45);
        return vec4f(mix(ink, in.color.rgb, 0.35 * step(0.5, stripe)), in.color.a);
    }
    var color = in.color.rgb;
    if n.z < in.overhang && in.world.z > 0.05 {
        color = mix(color, vec3f(0.80, 0.16, 0.42), 0.75);
    }
    if in.world.z >= in.band.x && in.world.z < in.band.y {
        color = mix(color, g.accent.rgb, 0.6);
    }
    // Ground contact: a little darkness where the part meets the plate.
    let contact = mix(0.82, 1.0, smoothstep(0.0, 4.0, in.world.z));
    return vec4f(shade(color, n, view) * contact, in.color.a);
}

// Shadows: meshes flattened onto the plate. The stencil keeps overlaps from darkening twice.

@vertex fn shadow_vs(in: MeshIn) -> @builtin(position) vec4f {
    let world = mesh_world(in);
    let height = max(world.z, 0.0);
    return g.clip * vec4f(world.xy + vec2f(0.32, -0.22) * height, -0.01, 1.0);
}

@fragment fn shadow_fs() -> @location(0) vec4f {
    return vec4f(0.0, 0.0, 0.0, 0.16);
}

@fragment fn mask_fs(in: MeshOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return vec4f(1.0);
}
