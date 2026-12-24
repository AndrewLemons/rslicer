@group(1) @binding(0) var mask: texture_2d<f32>;

@vertex fn outline_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment fn outline_fs(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = vec2i(position.xy);
    if textureLoad(mask, at, 0).r > 0.5 { discard; }
    let limit = vec2i(textureDimensions(mask)) - 1;
    let radius = 1.6 * g.scale;
    let reach = i32(ceil(radius));
    var coverage = 0.0;
    for (var y = -reach; y <= reach; y++) {
        for (var x = -reach; x <= reach; x++) {
            let p = clamp(at + vec2i(x, y), vec2i(0), limit);
            let near = clamp(radius + 0.5 - length(vec2f(f32(x), f32(y))), 0.0, 1.0);
            coverage = max(coverage, near * textureLoad(mask, p, 0).r);
        }
    }
    if coverage <= 0.0 { discard; }
    return vec4f(g.accent.rgb, coverage);
}
