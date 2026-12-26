// Makes pictures smaller and softer. Not joined with common.wgsl.

struct Blur {
    // One texel along the direction of this pass.
    step: vec4f,
    // For the first pass: what the picture is like where nothing is in it.
    rest: vec4f,
    // Standard deviation of each channel in texels.
    sigma: vec4f,
}

@group(0) @binding(0) var<uniform> blur: Blur;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

struct Out {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn blur_vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2f(f32(i & 1u), f32(i >> 1u)) * 2.0;
    return Out(vec4f(p * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), p);
}

// The mean of 8 by 8 pixels: 16 samples, each right between four of them.
@fragment fn shrink_fs(in: Out) -> @location(0) vec4f {
    let texel = 1.0 / vec2f(textureDimensions(source));
    var sum = vec4f(0.0);
    for (var y = -3.0; y <= 3.0; y += 2.0) {
        for (var x = -3.0; x <= 3.0; x += 2.0) {
            sum += textureSampleLevel(source, smooth_sampler, in.uv + vec2f(x, y) * texel, 0.0);
        }
    }
    // Panels take only a hint of what is behind them, so that they all look like one material.
    let color = sum.rgb / 16.0;
    let gray = vec3f(dot(color, vec3f(0.3, 0.59, 0.11)));
    return vec4f(mix(blur.rest.rgb, mix(gray, color, 0.3), 0.5), 1.0);
}

@fragment fn blur_fs(in: Out) -> @location(0) vec4f {
    let falloff = -0.5 / (blur.sigma * blur.sigma);
    let widest = max(max(blur.sigma.x, blur.sigma.y), max(blur.sigma.z, blur.sigma.w));
    let least = max(max(falloff.x, falloff.y), max(falloff.z, falloff.w));
    var sum = textureSampleLevel(source, smooth_sampler, in.uv, 0.0);
    var total = vec4f(1.0);
    // Two texels with one sample, placed between them by their weights.
    for (var i = 1.0; i <= ceil(widest * 2.5); i += 2.0) {
        let near = exp(least * i * i);
        let far = exp(least * (i + 1.0) * (i + 1.0));
        let at = i + far / (near + far);
        let weight = exp(falloff * i * i) + exp(falloff * (i + 1.0) * (i + 1.0));
        sum += weight * textureSampleLevel(source, smooth_sampler, in.uv + blur.step.xy * at, 0.0);
        sum += weight * textureSampleLevel(source, smooth_sampler, in.uv - blur.step.xy * at, 0.0);
        total += 2.0 * weight;
    }
    return sum / total;
}
