// Lying blood. A quad is one side of a block; the colours of its cells are in `stains`, a word each.
// The whole numbers in `uv` say which sheet of the buffer it is and how fine its cells are.

fn stain_word(i: u32) -> u32 {
    let four = stains[i >> 2u];
    return bitcast<u32>(four[i & 3u]);
}

fn stain_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    let sheet = floor(input.uv * 0.5);
    let n = 8u << u32(sheet.y);
    let at = clamp(input.uv - sheet * 2.0, vec2<f32>(0.0), vec2<f32>(0.99999));
    let cell = vec2<u32>(at * f32(n));
    let word = stain_word((u32(sheet.x) * n + cell.y) * n + cell.x);
    let thick = (word >> 21u) & 63u;
    if (thick == 0u) {
        discard;
    }
    let rgb = vec3<f32>(vec3<u32>((word >> 14u) & 127u, (word >> 7u) & 127u, word & 127u)) / 127.0;
    return vec4<f32>(stain_linear(rgb), f32(thick) / 63.0 * input.color.a);
}
