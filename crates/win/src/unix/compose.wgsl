// Puts pictures on a canvas, and a canvas in the colours that encoders take. The same as compose.hlsl.

struct Draw
{
    corners: array<vec4f, 4>, // xy: on the target, from -1 to 1. zw: in the picture, from 0 to 1.
    color: vec4f,             // Its colour if there is no picture; otherwise only how much of it is seen.
    size: vec2f,              // Of the picture, in pixels.
    flags: vec2f,             // x: there is a picture. y: nothing shows through it.
}

@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var soft: sampler;

struct Corner
{
    @builtin(position) at: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn quad(@builtin(vertex_index) n: u32) -> Corner
{
    return Corner(vec4f(draw.corners[n].xy, 0, 1), draw.corners[n].zw);
}

@fragment
fn layer(c: Corner) -> @location(0) vec4f
{
    // Drawn smaller, each pixel covers several of the picture: all of them are looked at, or fine lines
    // and letters would flicker.
    let across = dpdx(c.uv);
    let down = dpdy(c.uv);
    if draw.flags.x == 0 {
        return vec4f(draw.color.rgb * draw.color.a, draw.color.a);
    }
    let covered = max(abs(across), abs(down)) * draw.size;
    let taps = clamp(vec2i(ceil(covered / 2)), vec2i(1), vec2i(8));
    var sum = vec4f(0);
    for (var y = 0; y < taps.y; y++) {
        for (var x = 0; x < taps.x; x++) {
            sum += textureSampleLevel(picture, soft, c.uv + across * ((f32(x) + 0.5) / f32(taps.x) - 0.5) + down * ((f32(y) + 0.5) / f32(taps.y) - 0.5), 0);
        }
    }
    sum /= f32(taps.x * taps.y);
    if draw.flags.y != 0 {
        sum.a = 1;
    }
    return sum * draw.color.a;
}

// The colours of a decoded picture, for two by two pixels, and a second one whose brightness is how opaque it is.
@group(1) @binding(0) var hue: texture_2d<f32>;
@group(1) @binding(1) var clear: texture_2d<f32>;

// A decoded picture in BT.709.
@fragment
fn join(c: Corner) -> @location(0) vec4f
{
    let y = (textureSampleLevel(picture, soft, c.uv, 0).r * 255 - 16) / 219;
    // Decoders give one colour for two by two pixels, as seen from the middle of the left ones.
    let uv = (textureSampleLevel(hue, soft, c.uv + vec2f(0.5 / draw.size.x, 0), 0).rg * 255 - 128) / 224;
    let rgb = y + vec3f(1.5748 * uv.y, -0.187324 * uv.x - 0.468124 * uv.y, 1.8556 * uv.x);
    let a = max(draw.flags.y, textureSampleLevel(clear, soft, c.uv, 0).r);
    return vec4f(saturate(rgb) * a, a);
}

// BT.709, brightness from 16 to 235.
@fragment
fn brightness(c: Corner) -> @location(0) f32
{
    let rgb = textureSampleLevel(picture, soft, c.uv, 0).rgb;
    return 16.0 / 255 + dot(rgb, vec3f(0.182586, 0.614231, 0.062007));
}

@fragment
fn colours(c: Corner) -> @location(0) vec2f
{
    // One for two by two pixels, as seen from the middle of the left ones: where players expect them.
    let pixel = 1 / draw.size;
    let left = c.uv - vec2f(pixel.x * 0.5, 0);
    let rgb = textureSampleLevel(picture, soft, left, 0).rgb * 0.5
        + textureSampleLevel(picture, soft, left - vec2f(pixel.x, 0), 0).rgb * 0.25
        + textureSampleLevel(picture, soft, left + vec2f(pixel.x, 0), 0).rgb * 0.25;
    return 128.0 / 255 + vec2f(dot(rgb, vec3f(-0.100644, -0.338572, 0.439216)), dot(rgb, vec3f(0.439216, -0.398942, -0.040274)));
}
