// Puts pictures on a canvas, and a canvas in the colours that encoders take.

cbuffer Draw : register(b0)
{
    float4 corners[4]; // xy: on the target, from -1 to 1. zw: in the picture, from 0 to 1.
    float4 color;      // Its colour if there is no picture; otherwise only how much of it is seen.
    float2 size;       // Of the picture, in pixels.
    float2 flags;      // x: there is a picture. y: nothing shows through it.
};

Texture2D picture : register(t0);
SamplerState smooth : register(s0);

struct Corner
{
    float4 at : SV_Position;
    float2 uv : UV;
};

Corner quad(uint n : SV_VertexID)
{
    Corner c;
    c.at = float4(corners[n].xy, 0, 1);
    c.uv = corners[n].zw;
    return c;
}

float4 layer(Corner c) : SV_Target
{
    if (flags.x == 0)
        return float4(color.rgb * color.a, color.a);
    // Drawn smaller, each pixel covers several of the picture: all of them are looked at, or fine lines
    // and letters would flicker.
    float2 across = ddx(c.uv), down = ddy(c.uv);
    float2 covered = max(abs(across), abs(down)) * size;
    int2 taps = clamp((int2)ceil(covered / 2), 1, 8);
    float4 sum = 0;
    for (int y = 0; y < taps.y; y++)
        for (int x = 0; x < taps.x; x++)
            sum += picture.SampleLevel(smooth, c.uv + across * ((x + 0.5) / taps.x - 0.5) + down * ((y + 0.5) / taps.y - 0.5), 0);
    sum /= taps.x * taps.y;
    if (flags.y != 0)
        sum.a = 1;
    return sum * color.a;
}

Texture2D tint : register(t1);
Texture2D solid : register(t2);

// A decoded picture in BT.709, and a second one whose brightness, from 0 to 255, is how opaque it is.
float4 join(Corner c) : SV_Target
{
    float y = (picture.SampleLevel(smooth, c.uv, 0).r * 255 - 16) / 219;
    // Decoders give one colour for two by two pixels, as seen from the middle of the left ones.
    float2 uv = (tint.SampleLevel(smooth, c.uv + float2(0.5 / size.x, 0), 0).rg * 255 - 128) / 224;
    float3 rgb = y + float3(1.5748 * uv.y, -0.187324 * uv.x - 0.468124 * uv.y, 1.8556 * uv.x);
    float a = flags.y != 0 ? 1 : solid.SampleLevel(smooth, c.uv, 0).r;
    return float4(saturate(rgb) * a, a);
}

// BT.709, brightness from 16 to 235.
float brightness(Corner c) : SV_Target
{
    float3 rgb = picture.SampleLevel(smooth, c.uv, 0).rgb;
    return 16.0 / 255 + dot(rgb, float3(0.182586, 0.614231, 0.062007));
}

float2 colours(Corner c) : SV_Target
{
    // One for two by two pixels, as seen from the middle of the left ones: where players expect them.
    float2 pixel = 1 / size;
    float2 left = c.uv - float2(pixel.x * 0.5, 0);
    float3 rgb = picture.SampleLevel(smooth, left, 0).rgb * 0.5
        + picture.SampleLevel(smooth, left - float2(pixel.x, 0), 0).rgb * 0.25
        + picture.SampleLevel(smooth, left + float2(pixel.x, 0), 0).rgb * 0.25;
    return 128.0 / 255 + float2(dot(rgb, float3(-0.100644, -0.338572, 0.439216)), dot(rgb, float3(0.439216, -0.398942, -0.040274)));
}
