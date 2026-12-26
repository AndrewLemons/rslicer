// A line around what is marked, equally wide at any zoom.

@group(1) @binding(0) var mask: texture_2d<f32>;

@vertex fn outline_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// Points: selected, under the pointer.
const WIDTHS = vec2f(1.5, 1.0);
// As in scene.wgsl.
const HIDDEN = 0.4;

@fragment fn outline_fs(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = vec2i(position.xy);
    let limit = vec2i(textureDimensions(mask)) - 1;
    let width = WIDTHS * g.scale;
    let reach = i32(ceil(width.x));
    var line = vec2f(0.0);
    for (var y = -reach; y <= reach; y++) {
        for (var x = -reach; x <= reach; x++) {
            let mark = textureLoad(mask, clamp(at + vec2i(x, y), vec2i(0), limit), 0).rg;
            let level = select(vec2f(HIDDEN), vec2f(1.0), mark > vec2f(HIDDEN + 0.01));
            // The edge runs through a pixel that is covered in part, so this is exact to a fraction of one.
            let near = clamp(width + mark / level - length(vec2f(f32(x), f32(y))), vec2f(0.0), vec2f(1.0));
            line = max(line, select(vec2f(0.0), near * level, mark > vec2f(0.0)));
        }
    }
    let inside = textureLoad(mask, at, 0).rg;
    line *= 1.0 - inside / select(vec2f(HIDDEN), vec2f(1.0), inside > vec2f(HIDDEN + 0.01));
    if max(line.x, line.y) <= 0.0 { discard; }
    let coverage = line.x + line.y * (1.0 - line.x);
    return vec4f(mix(g.hover.rgb, g.outline.rgb, line.x / coverage), coverage);
}
