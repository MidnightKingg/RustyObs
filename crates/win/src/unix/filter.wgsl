// What filters do to a picture, and what is seen on the way from one scene to the next. The same as filter.hlsl;
// `Draw`, `picture`, `soft` and `quad` are those of compose.wgsl.

struct Settings
{
    a: vec4f,
    b: vec4f,
    colors: array<vec4f, 4>, // Row by row.
    kind: i32,
    how: i32,
    made: vec2f, // How large the picture that comes out is.
}

@group(1) @binding(0) var<uniform> s: Settings;
@group(1) @binding(1) var other: texture_2d<f32>;
@group(1) @binding(2) var table: texture_3d<f32>;
@group(1) @binding(3) var around: sampler;

fn seen(c: vec4f) -> vec4f
{
    return select(c, vec4f(c.rgb, 1), draw.flags.y != 0);
}

fn look(uv: vec2f) -> vec4f
{
    return seen(textureSampleLevel(picture, soft, uv, 0));
}

fn beside(uv: vec2f) -> bool
{
    return any(uv < vec2f(0)) || any(uv > vec2f(1));
}

// The colour without how much shows through, which darkens it.
fn pure(c: vec4f) -> vec3f
{
    if c.a > 0 {
        return saturate(c.rgb / c.a);
    }
    return vec3f(0);
}

fn bright(c: vec3f) -> f32
{
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

fn tint(c: vec3f) -> vec2f
{
    return vec2f(dot(c, vec3f(-0.100644, -0.338572, 0.439216)), dot(c, vec3f(0.439216, -0.398942, -0.040274)));
}

@fragment
fn change(c: Corner) -> @location(0) vec4f
{
    let pixel = 1 / draw.size;
    let here = look(c.uv);
    let clear = pure(here);
    switch s.kind {
    case 0: { // Crop: a.xy is the first pixel that is left.
        let at = (c.uv * s.made + s.a.xy) * pixel;
        if beside(at) {
            return vec4f(0);
        }
        return look(at);
    }
    case 1: { // Colours: a.x bends them, the table does the rest.
        let bent = vec4f(pow(clear, vec3f(s.a.x)), 1);
        let changed = saturate(vec3f(dot(s.colors[0], bent), dot(s.colors[1], bent), dot(s.colors[2], bent)));
        return vec4f(changed, 1) * here.a * s.a.y;
    }
    case 2: { // Chroma key: a.xy its tint, then how similar, how smooth and how far it colours what is near.
        // Cameras save fewer colours than pixels: those around count too, or edges would be ragged.
        var off = 0.0;
        var places = array<vec2f, 5>(vec2f(0, 0), vec2f(-1, -1), vec2f(1, -1), vec2f(-1, 1), vec2f(1, 1));
        for (var n = 0; n < 5; n++) {
            off += distance(s.a.xy, tint(pure(look(c.uv + places[n] * pixel)))) / 5;
        }
        let beyond = off - s.a.z;
        let left = pow(saturate(beyond / s.a.w), 1.5);
        let own = pow(saturate(beyond / s.b.x), 1.5);
        return vec4f(mix(vec3f(bright(clear)), clear, own), 1) * here.a * left;
    }
    case 3: { // Colour key.
        return here * saturate(max(distance(s.b.rgb, clear) - s.a.x, 0) / s.a.y);
    }
    case 4: { // Luma key: a the darkest and the brightest that stay, and how softly.
        let light = bright(clear);
        return here * smoothstep(s.a.x - s.a.z - 1e-5, s.a.x, light) * (1 - smoothstep(s.a.y, s.a.y + s.a.w + 1e-5, light));
    }
    case 5: { // Sharpen: more of what sets a pixel apart from those around it.
        let rest = look(c.uv + vec2f(-pixel.x, 0)) + look(c.uv + vec2f(pixel.x, 0)) + look(c.uv + vec2f(0, -pixel.y)) + look(c.uv + vec2f(0, pixel.y));
        let sharp = here + (here * 4 - rest) * s.a.x;
        return vec4f(clamp(sharp.rgb, vec3f(0), vec3f(here.a)), here.a);
    }
    case 6: { // Scroll.
        let at = c.uv + s.a.xy;
        if s.how == 0 && beside(at) {
            return vec4f(0);
        }
        return seen(textureSampleLevel(picture, around, at, 0));
    }
    case 7: { // Mask: a.xy how much larger than the picture the mask is.
        let place = (c.uv - 0.5) * s.a.xy + 0.5;
        // Beside it there is nothing.
        let cover = select(textureSampleLevel(other, soft, place, 0), vec4f(0), beside(place));
        let tinted = vec4f(pure(cover) * s.b.rgb, 1) * cover.a * s.b.a;
        if s.how == 0 {
            return here * cover.a * s.b.a;
        }
        if s.how == 1 {
            return here * bright(cover.rgb * s.b.rgb) * s.b.a;
        }
        if s.how == 2 {
            return vec4f(here.rgb * mix(vec3f(1), tinted.rgb / max(tinted.a, 1e-5), tinted.a), here.a);
        }
        return vec4f(clamp(here.rgb + tinted.rgb * select(-here.a, here.a, s.how == 3), vec3f(0), vec3f(here.a)), here.a);
    }
    case 8: { // Colour table: a.x how much, a.y colours along an edge.
        return vec4f(mix(clear, textureSampleLevel(table, soft, clear * (s.a.y - 1) / s.a.y + 0.5 / s.a.y, 0).rgb, s.a.x), 1) * here.a;
    }
    case 9: { // Scale without letting pixels flow into each other.
        return seen(textureLoad(picture, vec2i(c.uv * draw.size), 0));
    }
    default: {
        return here;
    }
    }
}

fn dust(at: vec2f) -> f32
{
    return fract(sin(dot(at, vec2f(12.9898, 78.233))) * 43758.5453);
}

// When a part of the picture changes, from 0 to 1.
fn turn(uv: vec2f, wide: f32) -> f32
{
    let off = uv - 0.5;
    let even = vec2f(off.x * wide, off.y);
    let ring = length(even) / length(vec2f(wide, 1) * 0.5);
    let angle = fract(atan2(even.x, -even.y) / 6.2831853 + 1);
    let square = vec2f(uv.x * 8 * wide, uv.y * 8);
    switch s.how {
    case 1: { return uv.y; }
    case 2: { return (uv.x + uv.y) / 2; }
    case 3: { return ring; }
    case 4: { return angle; }
    case 5: { return abs(off.x) * 2; }
    case 6: { return fract(uv.y * 10); }
    case 7: { return (fract(square.x) + f32((i32(square.x) + i32(square.y)) % 2)) / 2; }
    case 8: { return (abs(even.x) + abs(even.y)) / ((wide + 1) * 0.5); }
    case 9: { return saturate(ring * 0.7 + 0.3 * abs(fract(angle * 12) * 2 - 1)); }
    case 10: { return dust(floor(uv * vec2f(wide, 1) * 180)); }
    default: { return uv.x; }
    }
}

fn before(uv: vec2f) -> vec4f
{
    return vec4f(textureSampleLevel(picture, soft, uv, 0).rgb, 1);
}

fn after(uv: vec2f) -> vec4f
{
    return vec4f(textureSampleLevel(other, soft, uv, 0).rgb, 1);
}

// From `picture` to `other`; a.x says how far it is.
@fragment
fn cross_over(c: Corner) -> @location(0) vec4f
{
    let along = s.a.x;
    let old = before(c.uv);
    let next = after(c.uv);
    // Quick in the middle, slow at both ends.
    let eased = select(1 - pow(2 - 2 * along, 3) / 2, 4 * along * along * along, along < 0.5);
    switch s.kind {
    case 1: { // Slide: b.xy is where to.
        let at = c.uv - s.b.xy * eased;
        if beside(at) {
            return after(at + s.b.xy);
        }
        return before(at);
    }
    case 2: { // Swipe: `how` is 1 if the new one moves.
        let comes = s.how != 0;
        let at = c.uv - s.b.xy * select(eased, eased - 1, comes);
        if beside(at) {
            return select(next, old, comes);
        }
        return select(before(at), after(at), comes);
    }
    case 3: { // Through a colour: a.y is when there is nothing else.
        let between = vec4f(s.b.rgb, 1);
        if along < s.a.y {
            return mix(old, between, along / s.a.y);
        }
        return mix(between, next, (along - s.a.y) / max(1 - s.a.y, 1e-5));
    }
    case 4: { // Luma wipe: a.y how soft, a.z the other way ring.
        let first = turn(c.uv, draw.size.x / draw.size.y);
        let when = select(first, 1 - first, s.a.z != 0);
        let wide = max(s.a.y, 0.002);
        return mix(old, next, saturate((along * (1 + wide) - when) / wide));
    }
    default: {
        return mix(old, next, along);
    }
    }
}
