// What filters do to a picture, and what is seen on the way from one scene to the next.

cbuffer Draw : register(b0)
{
    float4 corners[4];
    float4 color;
    float2 size;  // Of the picture that comes in, in pixels.
    float2 flags; // y: nothing shows through it.
};

cbuffer Set : register(b1)
{
    float4 a;
    float4 b;
    row_major float4x4 colors;
    int kind;
    int how;
    float2 made; // How large the picture that comes out is.
};

Texture2D picture : register(t0);
Texture2D other : register(t1);
Texture3D table : register(t2);
SamplerState smooth : register(s0);
SamplerState around : register(s1);

struct Corner
{
    float4 at : SV_Position;
    float2 uv : UV;
};

float4 seen(float4 c)
{
    return flags.y != 0 ? float4(c.rgb, 1) : c;
}

float4 look(float2 uv)
{
    return seen(picture.SampleLevel(smooth, uv, 0));
}

// The same, and nothing beside it.
float4 inside(Texture2D from, float2 uv)
{
    return any(uv < 0) || any(uv > 1) ? 0 : from.SampleLevel(smooth, uv, 0);
}

// The colour without how much shows through, which darkens it.
float3 pure(float4 c)
{
    return c.a > 0 ? saturate(c.rgb / c.a) : 0;
}

float bright(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float2 tint(float3 c)
{
    return float2(dot(c, float3(-0.100644, -0.338572, 0.439216)), dot(c, float3(0.439216, -0.398942, -0.040274)));
}

float4 change(Corner c) : SV_Target
{
    float2 pixel = 1 / size;
    float4 here = look(c.uv);
    float3 clear = pure(here);
    [branch] switch (kind)
    {
    case 0: // Crop: a.xy is the first pixel that is left.
    {
        float2 at = (c.uv * made + a.xy) * pixel;
        return any(at < 0) || any(at > 1) ? 0 : look(at);
    }
    case 1: // Colours: a.x bends them, the table does the rest.
        clear = saturate(mul(colors, float4(pow(clear, a.x), 1)).rgb);
        return float4(clear, 1) * here.a * a.y;
    case 2: // Chroma key: a.xy its tint, then how similar, how smooth and how far it colours what is near.
    {
        // Cameras save fewer colours than pixels: those around count too, or edges would be ragged.
        float off = 0;
        static const float2 beside[5] = { { 0, 0 }, { -1, -1 }, { 1, -1 }, { -1, 1 }, { 1, 1 } };
        for (int n = 0; n < 5; n++)
            off += distance(a.xy, tint(pure(look(c.uv + beside[n] * pixel)))) / 5;
        float beyond = off - a.z;
        float left = pow(saturate(beyond / a.w), 1.5);
        float own = pow(saturate(beyond / b.x), 1.5);
        return float4(lerp(bright(clear).xxx, clear, own), 1) * here.a * left;
    }
    case 3: // Colour key.
        return here * saturate(max(distance(b.rgb, clear) - a.x, 0) / a.y);
    case 4: // Luma key: a the darkest and the brightest that stay, and how softly.
    {
        float light = bright(clear);
        return here * smoothstep(a.x - a.z - 1e-5, a.x, light) * (1 - smoothstep(a.y, a.y + a.w + 1e-5, light));
    }
    case 5: // Sharpen: more of what sets a pixel apart from those around it.
    {
        float4 rest = look(c.uv + float2(-pixel.x, 0)) + look(c.uv + float2(pixel.x, 0)) + look(c.uv + float2(0, -pixel.y)) + look(c.uv + float2(0, pixel.y));
        float4 sharp = here + (here * 4 - rest) * a.x;
        return float4(clamp(sharp.rgb, 0, here.a), here.a);
    }
    case 6: // Scroll.
    {
        float2 at = c.uv + a.xy;
        return how == 0 && (any(at < 0) || any(at > 1)) ? 0 : seen(picture.SampleLevel(around, at, 0));
    }
    case 7: // Mask: a.xy how much larger than the picture the mask is.
    {
        float4 with = inside(other, (c.uv - 0.5) * a.xy + 0.5);
        float4 tinted = float4(pure(with) * b.rgb, 1) * with.a * b.a;
        if (how == 0)
            return here * with.a * b.a;
        if (how == 1)
            return here * bright(with.rgb * b.rgb) * b.a;
        if (how == 2)
            return float4(here.rgb * lerp(1, tinted.rgb / max(tinted.a, 1e-5), tinted.a), here.a);
        return float4(clamp(here.rgb + tinted.rgb * (how == 3 ? here.a : -here.a), 0, here.a), here.a);
    }
    case 8: // Colour table: a.x how much, a.y colours along an edge.
        return float4(lerp(clear, table.SampleLevel(smooth, clear * (a.y - 1) / a.y + 0.5 / a.y, 0).rgb, a.x), 1) * here.a;
    case 9: // Scale without letting pixels flow into each other.
        return seen(picture.Load(int3(c.uv * size, 0)));
    }
    return here;
}

float dust(float2 at)
{
    return frac(sin(dot(at, float2(12.9898, 78.233))) * 43758.5453);
}

// When a part of the picture changes, from 0 to 1.
float turn(float2 uv, float wide)
{
    float2 off = uv - 0.5, even = float2(off.x * wide, off.y);
    float ring = length(even) / length(float2(wide, 1) * 0.5);
    float angle = frac(atan2(even.x, -even.y) / 6.2831853 + 1);
    float2 square = float2(uv.x * 8 * wide, uv.y * 8);
    [branch] switch (how)
    {
    case 1: return uv.y;
    case 2: return (uv.x + uv.y) / 2;
    case 3: return ring;
    case 4: return angle;
    case 5: return abs(off.x) * 2;
    case 6: return frac(uv.y * 10);
    case 7: return (frac(square.x) + ((int)square.x + (int)square.y) % 2) / 2;
    case 8: return (abs(even.x) + abs(even.y)) / ((wide + 1) * 0.5);
    case 9: return saturate(ring * 0.7 + 0.3 * abs(frac(angle * 12) * 2 - 1));
    case 10: return dust(floor(uv * float2(wide, 1) * 180));
    }
    return uv.x;
}

// From `picture` to `other`; a.x says how far it is.
float4 cross_over(Corner c) : SV_Target
{
    float along = a.x;
    float4 old = float4(picture.SampleLevel(smooth, c.uv, 0).rgb, 1), next = float4(other.SampleLevel(smooth, c.uv, 0).rgb, 1);
    // Quick in the middle, slow at both ends.
    float eased = along < 0.5 ? 4 * along * along * along : 1 - pow(2 - 2 * along, 3) / 2;
    [branch] switch (kind)
    {
    case 1: // Slide: b.xy is where to.
    {
        float2 from = c.uv - b.xy * eased, to = from + b.xy;
        return any(from < 0) || any(from > 1) ? float4(other.SampleLevel(smooth, to, 0).rgb, 1) : float4(picture.SampleLevel(smooth, from, 0).rgb, 1);
    }
    case 2: // Swipe: `how` is 1 if the new one moves.
    {
        float2 at = c.uv - b.xy * (how ? eased - 1 : eased);
        if (any(at < 0) || any(at > 1))
            return how ? old : next;
        return float4((how ? other.SampleLevel(smooth, at, 0) : picture.SampleLevel(smooth, at, 0)).rgb, 1);
    }
    case 3: // Through a colour: a.y is when there is nothing else.
        return along < a.y ? lerp(old, float4(b.rgb, 1), along / a.y) : lerp(float4(b.rgb, 1), next, (along - a.y) / max(1 - a.y, 1e-5));
    case 4: // Luma wipe: a.y how soft, a.z the other way ring.
    {
        float when = turn(c.uv, size.x / size.y);
        when = a.z != 0 ? 1 - when : when;
        float soft = max(a.y, 0.002);
        return lerp(old, next, saturate((along * (1 + soft) - when) / soft));
    }
    }
    return lerp(old, next, along);
}
