struct Globals {
    clip: mat4x4f,
    // Eye position; w is 1 for orthographic.
    eye: vec4f,
    // Unit vector towards the viewer; w is mm per pixel at distance 1 (perspective) or everywhere (orthographic).
    back: vec4f,
    // Section plane: normal and offset. A zero normal disables it.
    section: vec4f,
    // How quickly the footprints for shadows fade with height, per mm; negative leaves a channel as it is.
    fade: vec4f,
    viewport: vec2f,
    // Pixels per point.
    scale: f32,
    // Darkness of shadows.
    shadow: f32,
    top: vec4f,
    bottom: vec4f,
    plate: vec4f,
    grid: vec4f,
    text: vec4f,
    outline: vec4f,
    wrong: vec4f,
}

@group(0) @binding(0) var<uniform> g: Globals;

fn towards_viewer(p: vec3f) -> vec3f {
    return select(normalize(g.eye.xyz - p), g.back.xyz, g.eye.w > 0.5);
}

fn mm_per_pixel(p: vec3f) -> f32 {
    return g.back.w * select(dot(g.eye.xyz - p, g.back.xyz), 1.0, g.eye.w > 0.5);
}

fn cut_away(p: vec3f) -> bool {
    return dot(p, g.section.xyz) > g.section.w && any(g.section.xyz != vec3f(0.0));
}

// Diagonal lines on the screen, 1 where there is one.
fn hatching(position: vec2f) -> f32 {
    let across = abs(fract((position.x + position.y) / (7.0 * g.scale)) - 0.5) * 7.0 * g.scale;
    return clamp(1.1 * g.scale + 0.5 - across, 0.0, 1.0);
}

// Colors arrive and leave gamma-encoded, as egui expects. Light is computed in linear space.
fn linear(c: vec3f) -> vec3f { return pow(c, vec3f(2.2)); }
fn encoded(c: vec3f) -> vec3f { return pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.2)); }

// The gradient behind everything, at a height on the screen from 0 to 1.
fn studio(y: f32) -> vec3f { return mix(g.bottom.rgb, g.top.rgb, y); }

// Studio light: a large soft lamp up on the left of the viewer, a bright ceiling, and enough from everywhere else that no
// side goes black. A side that faces the lamp has exactly the color of the filament.
fn shade(color: vec3f, n: vec3f, view: vec3f) -> vec3f {
    let right = normalize(vec3f(-g.back.y, g.back.x, 0.0001));
    let up = cross(g.back.xyz, right);
    let lamp = normalize(g.back.xyz * 0.78 - right * 0.52 + up * 0.46);
    // Wrapped around, as from a lamp with a size.
    let wrapped = dot(n, lamp) * 0.5 + 0.5;
    let ceiling = 0.5 + 0.5 * n.z;
    let light = 0.12 + 0.72 * wrapped * wrapped + 0.24 * ceiling;
    // A faint sheen at grazing angles lets black filament show its form.
    let grazing = 1.0 - max(dot(n, view), 0.0);
    let sheen = 0.012 * wrapped + 0.035 * grazing * grazing * grazing;
    return encoded(linear(color) * min(light, 1.0) + sheen);
}

// How much of a plate's shadow reaches the footprint of something `z` above it.
fn footprint(z: f32) -> vec4f {
    return select(exp(-max(z, 0.0) * g.fade), vec4f(0.0), g.fade < vec4f(0.0));
}
