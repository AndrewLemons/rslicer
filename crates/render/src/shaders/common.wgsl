struct Globals {
    clip: mat4x4f,
    // Eye position; w is 1 for orthographic.
    eye: vec4f,
    // Unit vector towards the viewer; w is mm per pixel at distance 1 (perspective) or everywhere (orthographic).
    back: vec4f,
    // Section plane: normal and offset. A zero normal disables it.
    section: vec4f,
    viewport: vec2f,
    scale: f32,
    pad: f32,
    top: vec4f,
    bottom: vec4f,
    bed: vec4f,
    grid: vec4f,
    accent: vec4f,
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

// Colours arrive and leave gamma-encoded, as egui expects. Light is computed in linear space.
fn linear(c: vec3f) -> vec3f { return pow(c, vec3f(2.2)); }
fn encoded(c: vec3f) -> vec3f { return pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.2)); }

// A soft key light from the upper left of the viewer, sky light from above, and a fill so no face goes black.
fn shade(color: vec3f, n: vec3f, view: vec3f) -> vec3f {
    let right = normalize(vec3f(-g.back.y, g.back.x, 0.0001));
    let up = cross(g.back.xyz, right);
    let key = normalize(g.back.xyz * 0.75 - right * 0.45 + up * 0.55);
    let diffuse = max(dot(n, key), 0.0);
    let sky = 0.5 + 0.5 * n.z;
    let facing = max(dot(n, view), 0.0);
    let light = 0.62 * diffuse + 0.30 * sky + 0.14 * facing + 0.06;
    let half_way = normalize(key + view);
    let gloss = 0.05 * pow(max(dot(n, half_way), 0.0), 24.0);
    return encoded(linear(color) * light + gloss);
}
