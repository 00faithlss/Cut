// Frames one decoded NV12 picture: crop, letterbox (black or blurred) and fade to black.
Texture2D<float> luma : register(t0);
Texture2D<float2> chroma : register(t1);
Texture2D<float4> soft : register(t2);   // a tiny copy of the picture, for the blur
SamplerState linear_clamp : register(s0);

cbuffer View : register(b0) {
    float4 source;   // visible crop inside the decoded texture: x, y, w, h (0..1)
    float4 place;    // where it goes in the output: x, y, w, h (0..1)
    float4 window;   // part of the output that fills the screen: x, y, w, h (0..1)
    float4 limit;    // last usable texel centre (x, y); output size in pixels (z, w)
    float blur;      // 1: blurred copy of the picture behind the bars
    float black;     // 0..1 fade to black
    float ground;    // grey level of the black
    float taps;      // samples per axis when the picture is reduced
    float4 tone;     // light, contrast and colour, from -1 to 1
};

struct Vertex {
    float4 position : SV_Position;
};

Vertex vertex(uint id : SV_VertexID) {
    Vertex v;
    float2 uv = float2((id << 1) & 2, id & 2);
    v.position = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

// BT.709 limited range to full range RGB.
float3 rgb(float2 uv) {
    uv = min(uv, limit.xy);
    float y = (luma.SampleLevel(linear_clamp, uv, 0) * 255 - 16) / 219;
    float2 c = (chroma.SampleLevel(linear_clamp, uv, 0) * 255 - 128) / 224;
    return saturate(float3(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x));
}

// Light bends the mid tones, so black and white stay where they were.
float3 toned(float3 color) {
    color = pow(max(color, 0), exp2(-tone.x));
    color = (color - 0.5) * (1 + 0.6 * tone.y) + 0.5;
    float grey = dot(color, float3(0.2126, 0.7152, 0.0722));
    return saturate(lerp(grey.xxx, color, 1 + tone.z));
}

float4 pixel(Vertex v) : SV_Target {
    float2 at = window.xy + v.position.xy / limit.zw * window.zw;
    float2 inside = (at - place.xy) / place.zw;
    float3 color = ground.xxx;
    if (all(inside >= 0) && all(inside <= 1)) {
        float2 step = source.zw * window.zw / (place.zw * limit.zw);
        float3 sum = 0;
        for (float i = 0; i < taps; i++)
            for (float j = 0; j < taps; j++)
                sum += rgb(source.xy + inside * source.zw + step * ((float2(i, j) + 0.5) / taps - 0.5));
        color = toned(sum / (taps * taps));
    } else if (blur > 0) {
        // The same picture, enlarged until it covers the frame, out of focus and dimmed.
        float scale = max(1 / place.z, 1 / place.w);
        float2 uv = (at - 0.5) / (place.zw * scale) + 0.5;
        uint width, height;
        soft.GetDimensions(width, height);
        float3 sum = 0;
        float total = 0;
        for (int x = -5; x <= 5; x++)
            for (int y = -5; y <= 5; y++) {
                float weight = exp(-(x * x + y * y) / 9.0);
                float2 p = uv + float2(x, y) * 0.75 / float2(width, height);
                sum += soft.SampleLevel(linear_clamp, p, 0).rgb * weight;
                total += weight;
            }
        color = lerp(ground.xxx, toned(sum / total), 0.55);
    }
    return float4(lerp(color, ground.xxx, black), 1);
}

// A text already drawn, placed over the picture.
struct Corner {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

Corner label_vertex(uint id : SV_VertexID) {
    Corner c;
    c.uv = float2(id & 1, id >> 1);
    float2 at = place.xy + c.uv * place.zw;
    c.position = float4(at * float2(2, -2) + float2(-1, 1), 0, 1);
    return c;
}

float4 label_pixel(Corner c) : SV_Target {
    return soft.SampleLevel(linear_clamp, c.uv, 0) * (1 - black);
}
