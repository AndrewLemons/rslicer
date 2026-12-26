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
    // Half a step of noise keeps a dark gradient from showing bands. A plain background stays plain.
    let noise = fract(52.9829189 * fract(dot(in.position.xy, vec2f(0.06711056, 0.00583715)))) - 0.5;
    let is_gradient = select(0.0, 1.0, any(g.top.rgb != g.bottom.rgb));
    return vec4f(studio(in.y) + noise * is_gradient / 255.0, 1.0);
}

// Beds -------------------------------------------------------------------------------------------

struct BedIn {
    // Origin and size.
    @location(0) rect: vec4f,
    // Round, dimmed, how much further the plate goes in front.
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
    // Place on the whole plate, 0 to 1.
    @location(5) on_plate: vec2f,
}

@group(1) @binding(0) var bed_print: texture_2d<f32>;
@group(1) @binding(1) var bed_print_sampler: sampler;
// Contact with the plate, and the soft shadow of the lamp.
@group(1) @binding(2) var bed_shadow: texture_2d<f32>;
// Heights of what stands on the plate, softened.
@group(1) @binding(3) var bed_tops: texture_2d<f32>;
// Corner and size of the plate.
@group(1) @binding(4) var<uniform> bed_area: vec4f;

// As in shadow.rs.
const BED_MARGIN = 8.0;
const BED_CORNER = 9.0;
const BED_THICKNESS = 3.2;
// How far around the plate its own shadow is drawn.
const FLOOR = 70.0;
const DIMMED = 0.5;

@vertex fn bed_vs(@builtin(vertex_index) i: u32, bed: BedIn) -> BedOut {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u));
    let local = mix(vec2f(-BED_MARGIN, -BED_MARGIN - bed.flags.z), bed.rect.zw + BED_MARGIN, corner);
    let world = vec3f(bed.rect.xy + local, -0.02);
    return BedOut(g.clip * vec4f(world, 1.0), local, bed.rect.zw, bed.flags, bed.excluded, bed.print, corner);
}

// Distance to the edge of the plate, negative inside.
fn plate_edge(local: vec2f, size: vec2f, flags: vec4f) -> f32 {
    let half = size * 0.5;
    let radius = select(BED_CORNER, half.x + BED_MARGIN, flags.x > 0.5);
    let front = vec2f(0.0, flags.z * 0.5);
    let q = abs(local - half + front) - (half + front + BED_MARGIN) + radius;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Lines every `step` mm, `width` points wide at any distance. They fade out well before they are too dense to be told
// apart, separately for each direction, so that a flat view neither shimmers nor makes patterns.
fn grid(p: vec2f, step: f32, width: f32) -> f32 {
    let mm = max(vec2f(length(vec2f(dpdx(p.x), dpdy(p.x))), length(vec2f(dpdx(p.y), dpdy(p.y)))), vec2f(1e-6));
    let away = abs(fract(p / step - 0.5) - 0.5) * step / mm;
    let line = clamp(vec2f(width * g.scale * 0.5 + 0.5) - away, vec2f(0.0), vec2f(1.0)) * min(width * g.scale, 1.0);
    let spacing = step / (mm * g.scale);
    let strength = line * smoothstep(vec2f(4.0), vec2f(16.0), spacing);
    return max(strength.x, strength.y);
}

@fragment fn bed_fs(in: BedOut) -> @location(0) vec4f {
    let edge = plate_edge(in.local, in.size, in.flags);
    let half = in.size * 0.5;
    let p = in.local - half;
    let from_limit = select(max(abs(p.x) - half.x, abs(p.y) - half.y), length(p) - half.x, in.flags.x > 0.5);
    let pixel = max(fwidth(edge), 1e-4);
    let limit_pixel = max(fwidth(from_limit), 1e-4);
    let fine = grid(in.local, 10.0, 0.75);
    let strong = grid(in.local, 50.0, 1.0);
    let on_print = (in.local - in.print.xy) / (in.print.zw - in.print.xy);
    let ink = textureSample(bed_print, bed_print_sampler, vec2f(on_print.x, 1.0 - on_print.y)).r;
    let shadow = textureSample(bed_shadow, bed_print_sampler, vec2f(in.on_plate.x, 1.0 - in.on_plate.y)).rg;
    let coverage = 1.0 - smoothstep(-pixel, 0.0, edge);
    if coverage <= 0.0 { discard; }

    var color = g.plate.rgb;
    let inside = 1.0 - smoothstep(-limit_pixel, 0.0, from_limit);
    color = mix(color, g.grid.rgb, max(fine * 0.42, strong * 0.85) * inside);
    let e = in.excluded;
    if e.z > e.x && all(in.local > e.xy) && all(in.local < e.zw) {
        let hatch = abs(fract((in.local.x + in.local.y) / 6.0) - 0.5) * 6.0;
        color = mix(color, g.grid.rgb, 0.12 + 0.5 * (1.0 - smoothstep(0.0, fwidth(hatch) + 0.5, hatch)));
    }
    // Where can be printed.
    let limit = clamp(0.5 * g.scale + 0.5 - abs(from_limit) / limit_pixel, 0.0, 1.0);
    color = mix(color, g.grid.rgb, limit * 0.85);
    let is_on_print = all(on_print >= vec2f(0.0)) && all(on_print <= vec2f(1.0));
    color = mix(color, g.text.rgb, select(0.0, ink, is_on_print) * 0.9);
    // The rim catches a little light.
    let rim = clamp(1.0 * g.scale + 0.5 - abs(edge + 0.5 * g.scale * pixel) / pixel, 0.0, 1.0);
    color = mix(color, g.grid.rgb, rim * select(0.45, 1.0, is_dark_plate()));
    // Both shadows are of the same light, so they do not add up to black.
    color *= (1.0 - g.shadow * shadow.g) * (1.0 - 0.75 * g.shadow * shadow.r);

    let below = g.eye.w < 0.5 && g.eye.z < 0.0 || g.back.z < 0.0;
    return vec4f(color, coverage * select(1.0, 0.35, below) * mix(1.0, DIMMED, in.flags.y));
}

fn is_dark_plate() -> bool {
    return g.plate.g < 0.4;
}

struct WallOut {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) world: vec3f,
    @location(2) @interpolate(flat) flags: vec4f,
}

// The side of the plate, a band around its outline: 16 steps for each corner.
@vertex fn wall_vs(@builtin(vertex_index) i: u32, bed: BedIn) -> WallOut {
    let step = (i / 2u) % 64u;
    let quarter = step / 16u;
    let angle = (f32(quarter) + f32(step % 16u) / 15.0) * 1.5707963;
    let out = vec2f(cos(angle), sin(angle));
    let half = bed.rect.zw * 0.5;
    let front = vec2f(0.0, bed.flags.z * 0.5);
    let radius = select(BED_CORNER, half.x + BED_MARGIN, bed.flags.x > 0.5);
    let side = vec2f(select(1.0, -1.0, quarter == 1u || quarter == 2u), select(1.0, -1.0, quarter >= 2u));
    let place = bed.rect.xy + half - front + side * (half + front + BED_MARGIN - radius) + out * radius;
    let world = vec3f(place, select(-0.03, -BED_THICKNESS, (i & 1u) == 1u));
    return WallOut(g.clip * vec4f(world, 1.0), vec3f(out, 0.0), world, bed.flags);
}

@fragment fn wall_fs(in: WallOut) -> @location(0) vec4f {
    let n = normalize(in.normal);
    if dot(n, towards_viewer(in.world)) <= 0.0 { discard; }
    let right = normalize(vec3f(-g.back.y, g.back.x, 0.0001));
    let light = 0.76 - 0.10 * dot(n, right);
    // Dark plates are told from a dark ground by a lighter side.
    let color = select(g.plate.rgb * light, mix(g.plate.rgb, g.grid.rgb, 0.55 * light), is_dark_plate());
    return vec4f(color, mix(1.0, DIMMED, in.flags.y));
}

// The shadow of the plate itself, on whatever it lies.
@vertex fn floor_vs(@builtin(vertex_index) i: u32, bed: BedIn) -> BedOut {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u));
    let local = mix(vec2f(-FLOOR, -FLOOR - bed.flags.z), bed.rect.zw + FLOOR, corner);
    let world = vec3f(bed.rect.xy + local, -BED_THICKNESS);
    return BedOut(g.clip * vec4f(world, 1.0), local, bed.rect.zw, bed.flags, bed.excluded, bed.print, corner);
}

@fragment fn floor_fs(in: BedOut) -> @location(0) vec4f {
    let near = plate_edge(in.local - vec2f(0.8, -0.8), in.size, in.flags);
    let far = plate_edge(in.local - vec2f(7.0, -7.0), in.size, in.flags);
    let tight = 1.0 - smoothstep(-1.0, 7.0, near);
    let wide = 1.0 - smoothstep(-24.0, 46.0, far);
    // Not under the plate, where a dimmed one would let it through.
    let outside = smoothstep(-3.0, 0.0, plate_edge(in.local, in.size, in.flags));
    let dark = g.shadow * (0.35 * tight + 0.42 * wide * wide) * outside;
    return vec4f(0.0, 0.0, 0.0, dark * mix(1.0, DIMMED, in.flags.y));
}

// Meshes -----------------------------------------------------------------------------------------

struct MeshIn {
    @location(0) position: vec3f,
    @location(1) m0: vec4f,
    @location(2) m1: vec4f,
    @location(3) m2: vec4f,
    // Color and opacity.
    @location(4) color: vec4f,
    // Normal.z below which a face counts as overhang, 1 for a skin, bottom and top of the marked heights.
    @location(5) extra: vec4f,
    // 1 on a plate that is not being worked on; what the outline is drawn for.
    @location(6) more: vec4f,
    // Corners of the box where something is wrong with it. The last number is 1 for what is in it, 2 for what is not.
    @location(7) hatch_min: vec4f,
    @location(8) hatch_max: vec4f,
}

struct MeshOut {
    // The outline compares depths of the same mesh between pipelines.
    @invariant @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) overhang: f32,
    @location(3) @interpolate(flat) band: vec2f,
    @location(4) @interpolate(flat) more: vec2f,
    @location(5) @interpolate(flat) hatch_min: vec4f,
    @location(6) @interpolate(flat) hatch_max: vec3f,
}

fn mesh_world(in: MeshIn) -> vec3f {
    let p = vec4f(in.position, 1.0);
    return vec3f(dot(in.m0, p), dot(in.m1, p), dot(in.m2, p));
}

@vertex fn mesh_vs(in: MeshIn) -> MeshOut {
    let world = mesh_world(in);
    // A skin is in the same place as the surface below it. Half a pixel closer is enough to win.
    let shown = world + towards_viewer(world) * mm_per_pixel(world) * 0.5 * in.extra.y;
    return MeshOut(
        g.clip * vec4f(shown, 1.0), world, in.color, in.extra.x, in.extra.zw, in.more.xy, in.hatch_min, in.hatch_max.xyz
    );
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
        // Glass has one surface.
        if in.color.a < 1.0 { discard; }
        // Seen from inside: through a hole, or a section. Flat hatching reads as cut material.
        let stripe = fract((in.position.x + in.position.y) / (9.0 * g.scale));
        let ink = mix(in.color.rgb, vec3f(0.0), 0.45);
        return vec4f(mix(ink, in.color.rgb, 0.35 * step(0.5, stripe)), in.color.a);
    }
    var color = in.color.rgb;
    let is_steep = n.z < in.overhang && in.world.z > 0.05;
    // Light lines on the color of what is wrong: one of the two shows on filament of any color, red as well.
    let steep = mix(g.wrong.rgb, vec3f(1.0), 0.6 * hatching(in.position.xy));
    if is_steep { color = steep; }
    if in.world.z >= in.band.x && in.world.z < in.band.y {
        color = mix(color, g.outline.rgb, 0.6);
    }
    let is_in_hatch = all(in.world >= in.hatch_min.xyz) && all(in.world <= in.hatch_max);
    if in.hatch_min.w > 0.0 && is_in_hatch == (in.hatch_min.w == 1.0) {
        // Lighter between the lines, so that they show on red as well.
        color = mix(mix(color, g.plate.rgb, 0.3), g.wrong.rgb, hatching(in.position.xy));
    }
    // Less light reaches what is close to the plate.
    let contact = mix(0.78, 1.0, smoothstep(0.0, 9.0, in.world.z));
    // Nor what is close to something higher: seen from above, that is all that tells one height from another.
    let spot = (in.world.xy - bed_area.xy) / bed_area.zw;
    let above = textureSampleLevel(bed_tops, bed_print_sampler, vec2f(spot.x, 1.0 - spot.y), 0.0).r - in.world.z;
    let up = max(n.z, 0.0);
    let lee = 0.34 * (1.0 - exp(-max(above - 0.15, 0.0) / 5.0)) * up * up;
    var lit = shade(color, n, view) * mix(contact, 1.0, up) * (1.0 - lee);
    // These look down, where hardly any light is.
    if is_steep { lit = mix(lit, steep, 0.65); }
    lit = mix(lit, studio(1.0 - in.position.y / g.viewport.y), 0.4 * in.more.x);
    return vec4f(lit, in.color.a);
}

// What casts a shadow, from above.
@fragment fn footprint_fs(in: MeshOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return footprint(in.world.z);
}

// How high everything is, from above.
@fragment fn tops_fs(in: MeshOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return vec4f(in.world.z);
}

// What the outline goes around: selected objects in red, wrong ones in green. Parts behind other objects
// are marked first and more weakly.
const HIDDEN = 0.4;

fn marked(in: MeshOut) -> vec4f {
    return vec4f(select(0.0, 1.0, in.more.y == 1.0), select(0.0, 1.0, in.more.y == 2.0), 0.0, 1.0);
}

@fragment fn mask_fs(in: MeshOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return marked(in);
}

@fragment fn mask_hidden_fs(in: MeshOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return marked(in) * HIDDEN;
}
