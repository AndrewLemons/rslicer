// Each move is one instance: a ribbon that turns to face the viewer and is shaded like the rounded line it stands for.

struct PathGlobals {
    offset: vec4f,
    // Feature mask, kind mask, 1 for categorical colors, number of palette entries.
    flags: vec4u,
    // Fade.
    look: vec4f,
    palette: array<vec4f, 64>,
    kinds: array<vec4f, 16>,
}

struct Chunk {
    // Origin and mm per unit.
    origin: vec4f,
    // Moves before this instance are drawn grayed.
    focus_from: u32,
}

@group(1) @binding(0) var<uniform> path: PathGlobals;
@group(2) @binding(0) var<uniform> chunk: Chunk;

struct PathOut {
    @builtin(position) position: vec4f,
    @location(0) across: f32,
    @location(1) @interpolate(flat) color: vec3f,
    @location(2) @interpolate(flat) side: vec3f,
    // Normal at the middle of the ribbon.
    @location(3) @interpolate(flat) middle: vec3f,
    // How flat the line looks from here: 1 from above, 0 from the side.
    @location(4) @interpolate(flat) flatness: f32,
    @location(5) world: vec3f,
    // 1 where the line is wide enough on screen to show its roundness; below that it would only alias.
    @location(6) @interpolate(flat) detail: f32,
    @location(7) along: f32,
    // Events only: 1 for a disc, as seen from above, 0 for the rectangle it is from the side.
    @location(8) @interpolate(flat) roundness: f32,
    // Height of the lines between layers that are drawn on walls, and how many of them there would be for each.
    @location(9) @interpolate(flat) layers: vec2f,
}

const KIND_EXTRUDE = 0u;
const KIND_WIPE = 2u;
const KIND_SEAM = 5u;
// Outer, inner and overhang walls, skirt, support and prime tower.
const WALLS = 0x2500Eu;

fn safe(v: vec3f, fallback: vec3f) -> vec3f {
    let l = length(v);
    return select(fallback, v / max(l, 1e-9), l > 1e-5);
}

struct Step {
    @builtin(vertex_index) corner: u32,
    @builtin(instance_index) index: u32,
    @location(0) start: vec4u,
    @location(1) end: vec4u,
    @location(2) attributes: vec4u,
}

// Moves, which are the first kinds. The others are events.
const MOVES = (1u << (KIND_WIPE + 1u)) - 1u;

@vertex fn path_vs(step: Step) -> PathOut {
    return placed(step, path.flags.y);
}

@vertex fn moves_vs(step: Step) -> PathOut {
    return placed(step, path.flags.y & MOVES);
}

@vertex fn events_vs(step: Step) -> PathOut {
    return placed(step, path.flags.y & ~MOVES);
}

fn placed(step: Step, kinds: u32) -> PathOut {
    let corner = step.corner;
    let index = step.index;
    let start = step.start;
    let end = step.end;
    let attributes = step.attributes;
    var out: PathOut;
    let feature = end.w & 31u;
    let kind = (end.w >> 5u) & 15u;
    let extrude = kind == KIND_EXTRUDE;
    let shown = ((kinds >> kind) & 1u) == 1u && (!extrude || ((path.flags.x >> feature) & 1u) == 1u);
    if !shown {
        out.position = vec4f(0.0, 0.0, -1.0, 1.0);
        return out;
    }
    var width = f32(attributes.x) * 0.01;
    var height = f32(attributes.y) * 0.01;
    // The position is the tip of the nozzle: the line and what happens at its ends lie half a layer below.
    let drop = vec3f(0.0, 0.0, select(0.0, height * 0.5, extrude || kind > KIND_WIPE));
    let base = chunk.origin.xyz + path.offset.xyz - drop;
    let a = base + vec3f(start.xyz) * chunk.origin.w;
    let b = base + vec3f(end.xyz) * chunk.origin.w;
    let middle = (a + b) * 0.5;
    let view = towards_viewer(middle);
    let pixel = mm_per_pixel(middle);
    let camera_right = safe(vec3f(-g.back.y, g.back.x, 0.0), vec3f(1.0, 0.0, 0.0));
    let along = f32(corner & 1u) * 2.0 - 1.0;
    let across = f32(corner >> 1u) * 2.0 - 1.0;

    var position: vec3f;
    if kind > KIND_WIPE {
        // Events are as wide and high as the line they sit on, so that seams in a row draw a thin line. From far away
        // they keep a size that can be found.
        let up = cross(g.back.xyz, camera_right);
        let upright = vec2f(length(up.xy) * width, up.z * height);
        let deep = vec2f(length(view.xy) * width, view.z * height);
        let least = select(2.6, 1.0, kind == KIND_SEAM) * pixel * g.scale;
        let half_width = max(width * 0.5, least);
        let half_height = max(length(upright) * 0.5, least);
        // Just in front of the line, whose ends reach out at corners, but not of the next one.
        let lift = length(deep) * 0.8 + pixel;
        position = b + camera_right * along * half_width + up * across * half_height + view * lift;
        out.side = up;
        out.flatness = 1.0;
        out.detail = smoothstep(1.2, 5.0, 2.0 * half_height / pixel);
        out.middle = normalize(mix(vec3f(0.0, 0.0, 1.0), view, 0.6));
        out.along = along;
        out.roundness = abs(view.z);
    } else {
        if !extrude {
            width = 0.08;
            height = 0.08;
        }
        let direction = safe(b - a, vec3f(1.0, 0.0, 0.0));
        let right = safe(cross(vec3f(0.0, 0.0, 1.0), direction), vec3f(1.0, 0.0, 0.0));
        let up = cross(direction, right);
        let side = safe(cross(view, direction), camera_right);
        let forward = cross(side, view);
        let least = select(0.55, 0.4, extrude) * pixel;
        // Extents of the elliptical cross-section along the two screen axes of the ribbon.
        let half_side = max(length(vec2f(dot(side, right) * width, dot(side, up) * height)) * 0.5, least);
        let half_end = length(vec2f(dot(forward, right) * width, dot(forward, up) * height)) * 0.5;
        // Lines reach a little past their ends so that corners close.
        let reach = half_end + select(0.0, 0.35, extrude) * width * abs(dot(forward, direction));
        position = select(a, b, along > 0.0) + forward * along * reach + side * across * half_side;
        out.side = side;
        out.flatness = abs(dot(side, right));
        out.detail = smoothstep(1.2, 5.0, 2.0 * half_side / pixel);
        // From far away a stack of lines should shade like the surface it forms: walls face sideways, fills face up.
        let is_wall = ((WALLS >> feature) & 1u) == 1u;
        let facing = right * clamp(dot(right, view) * 8.0, -1.0, 1.0);
        let surface = normalize(mix(facing, vec3f(0.0, 0.0, sign(view.z)), select(abs(view.z), 0.0, is_wall)));
        // Leaning towards the viewer hides the flip where a wall turns edge-on.
        out.middle = normalize(mix(normalize(surface + view * 0.6), view, out.detail));
        if is_wall && extrude {
            // From further away only every second, fourth… layer can be told apart.
            let apart = 3.0 * g.scale * pixel / max(length(view.xy), 0.05);
            out.layers = vec2f(height, max(log2(apart / height), 0.0));
        }
    }

    let value = attributes.z | (attributes.w << 8u);
    var color: vec3f;
    if !extrude {
        color = path.kinds[kind].rgb;
    } else if path.flags.z == 1u {
        color = path.palette[value % path.flags.w].rgb;
    } else {
        let t = f32(value) / 65535.0 * f32(path.flags.w - 1u);
        let i = min(u32(t), path.flags.w - 2u);
        color = mix(path.palette[i].rgb, path.palette[i + 1u].rgb, t - f32(i));
    }
    if index < chunk.focus_from {
        color = mix(vec3f(dot(color, vec3f(0.3, 0.59, 0.11))), g.plate.rgb, 0.55);
    }
    out.color = color;
    out.across = across;
    out.world = position;
    out.position = g.clip * vec4f(position, 1.0);
    return out;
}

// How dark a line between layers is here, on walls whose layers are too thin to show their roundness.
fn between_layers(in: PathOut) -> f32 {
    let slope = max(fwidth(in.world.z), 1e-5);
    if in.layers.x <= 0.0 || in.detail >= 1.0 { return 0.0; }
    let level = floor(in.layers.y);
    let step = in.layers.x * exp2(level);
    let at = vec2f(in.world.z / step, in.world.z / (2.0 * step));
    let away = abs(fract(at + 0.5) - 0.5) * vec2f(step, 2.0 * step) / slope;
    let line = clamp(vec2f(0.5 * g.scale + 0.5) - away, vec2f(0.0), vec2f(1.0));
    // One set of lines fades out while the next one stays.
    let dark = mix(line.x, line.y, in.layers.y - level);
    return 0.17 * dark * (1.0 - in.detail) / (1.0 + 0.25 * in.layers.y);
}

// Of moves that nothing is cut away from. Without a way to leave out pixels, hidden lines are never shaded, which takes
// 40% off the time for a frame.
@fragment fn moves_fs(in: PathOut) -> @location(0) vec4f {
    return shaded(in);
}

@fragment fn path_fs(in: PathOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    if in.roundness > 0.0 {
        let corner = max(abs(vec2f(in.along, in.across)) - (1.0 - in.roundness), vec2f(0.0));
        if length(corner) > in.roundness { discard; }
    }
    return shaded(in);
}

fn shaded(in: PathOut) -> vec4f {
    let t = mix(in.across, in.across * in.across * in.across, in.flatness) * in.detail;
    let n = normalize(in.side * t + in.middle * sqrt(max(1.0 - t * t, 0.0)));
    // Darkened edges separate neighboring lines at any zoom.
    let edge = 1.0 - mix(0.05, 0.28 * smoothstep(0.55, 1.0, abs(in.across)), in.detail);
    let color = shade(in.color, n, towards_viewer(in.world)) * edge * (1.0 - between_layers(in));
    return vec4f(mix(color, mix(g.bottom.rgb, g.top.rgb, 0.5), path.look.x), 1.0);
}

// What casts a shadow, from above.
@fragment fn path_footprint_fs(in: PathOut) -> @location(0) vec4f {
    if cut_away(in.world) { discard; }
    return footprint(in.world.z);
}
