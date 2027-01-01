pub(super) const SOURCE: &str = r#"
struct Input {
    @location(0) area: vec4<i32>,
    @location(1) place: vec4<i32>,
    @location(2) column: vec4<f32>,
    @location(3) row: vec4<f32>,
    @location(4) data: vec4<u32>,
    @location(5) tint: vec4<u32>,
}

struct Varying {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) place: vec4<i32>,
    @location(1) @interpolate(flat) column: vec4<f32>,
    @location(2) @interpolate(flat) row: vec4<f32>,
    @location(3) @interpolate(flat) data: vec4<u32>,
    @location(4) @interpolate(flat) tint: vec4<u32>,
}

@group(0) @binding(0) var<storage, read> texels: array<u32>;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var old_page: texture_2d<f32>;
@group(0) @binding(3) var new_page: texture_2d<f32>;

@vertex
fn quad(@builtin(vertex_index) index: u32, in: Input) -> Varying {
    let corner = vec2<i32>(vec2<u32>(index & 1u, index >> 1u));
    let pixel = vec2<f32>(in.area.xy + corner * in.area.zw);
    let size = vec2<f32>(vec2<u32>(in.tint.z & 0xffffu, in.tint.z >> 16u));
    let clip = pixel / size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return Varying(vec4<f32>(clip, 0.0, 1.0), in.place, in.column, in.row, in.data, in.tint);
}

// Matches the tie rule of the CPU painter.
const TIE: f32 = 0.0009765625;

fn scaled(a: u32, b: u32) -> u32 {
    return (a * b + 127u) / 255u;
}

fn bytes(value: u32) -> vec4<u32> {
    return (vec4<u32>(value) >> vec4<u32>(0u, 8u, 16u, 24u)) & vec4<u32>(255u);
}

// column.w and row.w hold the pixel that column.z and row.z were computed for.
fn mapped(in: Varying) -> vec2<f32> {
    let pixel = floor(in.at.xy) - vec2<f32>(in.column.w, in.row.w);
    return vec2<f32>(dot(in.column.xy, pixel) + in.column.z, dot(in.row.xy, pixel) + in.row.z);
}

@fragment
fn ink(in: Varying) -> @location(0) vec4<f32> {
    let kind = in.data.w & 3u;
    let position = mapped(in);
    let whole = floor(position);
    let size = vec2<i32>(in.data.xy);
    var texel = vec2<i32>(whole) + in.place.zw;
    if (in.data.w & 4u) != 0u && (any(texel < vec2<i32>(0)) || any(texel >= size)) {
        discard;
    }
    if kind == 1u {
        let offset = 2.0 * (vec2<f32>(texel) + position - whole) / vec2<f32>(size) - 1.0;
        if dot(offset, offset) > 1.0 {
            discard;
        }
    }
    texel = clamp(vec2<i32>(floor(position + TIE)) + in.place.zw, vec2<i32>(0), size - 1);
    if (in.data.w & 8u) != 0u {
        texel.x = size.x - 1 - texel.x;
    }
    if (in.data.w & 16u) != 0u {
        texel.y = size.y - 1 - texel.y;
    }
    let index = u32(texel.y) * in.data.x + u32(texel.x);
    var color = bytes(in.tint.x);
    if kind == 2u {
        color = bytes(texels[in.data.z + index]);
        color.a = scaled(color.a, in.tint.y);
    } else if kind == 3u {
        let mask = bytes(texels[in.data.z + index / 4u])[index % 4u];
        color.a = scaled(scaled(color.a, mask), in.tint.y);
    }
    let result = vec4<f32>(color) / 255.0;
    return vec4<f32>(result.rgb * result.a, result.a);
}

@fragment
fn erase() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

fn faded(color: vec4<f32>, opacity: f32) -> vec4<f32> {
    return floor(color * 255.0 * opacity + 0.5) / 255.0;
}

@fragment
fn tile(in: Varying) -> @location(0) vec4<f32> {
    let position = mapped(in);
    var texel = vec2<i32>(floor(position + TIE)) + in.place.zw;
    if in.column.x < 0.0 {
        // A mirrored tile is read from its other side.
        texel.x = i32(ceil(position.x - TIE)) - 1 + in.place.z;
    }
    let low = vec2<i32>(in.data.xy);
    let inside = clamp(texel, low, low + vec2<i32>(in.data.zw) - 1);
    return faded(textureLoad(picture, in.place.xy + inside, 0), bitcast<f32>(in.tint.y));
}

fn tap(at: vec2<i32>, straight: bool) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(picture)) - 1;
    let color = textureLoad(picture, clamp(at, vec2<i32>(0), last), 0);
    if straight {
        return vec4<f32>(floor(color.rgb * color.a * 255.0 + 0.5) / 255.0, color.a);
    }
    return color;
}

@fragment
fn image(in: Varying) -> @location(0) vec4<f32> {
    let position = mapped(in);
    if (in.data.w & 4u) != 0u {
        let low = bitcast<vec2<f32>>(in.data.xy);
        let high = bitcast<vec2<f32>>(vec2<u32>(in.tint.x, in.tint.w));
        if any(position < low) || any(position >= high) {
            discard;
        }
    }
    let straight = (in.data.w & 1u) != 0u;
    if (in.data.w & 2u) == 0u {
        let at = vec2<i32>(floor(position + TIE)) + in.place.zw;
        return faded(tap(at, straight), bitcast<f32>(in.tint.y));
    }
    let low = floor(position - 0.5);
    let part = position - 0.5 - low;
    let at = vec2<i32>(low) + in.place.zw;
    let upper = mix(tap(at, straight), tap(at + vec2<i32>(1, 0), straight), part.x);
    let lower = mix(tap(at + vec2<i32>(0, 1), straight), tap(at + vec2<i32>(1, 1), straight), part.x);
    let color = floor(mix(upper, lower, part.y) * 255.0 + 0.5) / 255.0;
    return faded(color, bitcast<f32>(in.tint.y));
}

fn levels(color: vec4<f32>) -> vec4<u32> {
    return vec4<u32>(color * 255.0 + 0.5);
}

fn old_at(x: u32, y: u32) -> vec4<u32> {
    return levels(textureLoad(old_page, vec2<u32>(x, y), 0));
}

fn new_at(x: u32, y: u32) -> vec4<u32> {
    return levels(textureLoad(new_page, vec2<u32>(x, y), 0));
}

fn mixed(a: vec4<u32>, b: vec4<u32>, at: u32, total: u32) -> vec4<u32> {
    return (a * (total - at) + b * at + total / 2u) / total;
}

fn stacked(front: vec4<u32>, back: vec4<u32>) -> vec4<u32> {
    return min(front + (back * (255u - front.a) + 127u) / 255u, vec4<u32>(255u));
}

fn threshold(index: u32) -> u32 {
    var state = index + 0x9e3779b9u;
    state = (state ^ (state >> 16u)) * 0x7feb352du;
    state = (state ^ (state >> 15u)) * 0x846ca68bu;
    return state ^ (state >> 16u);
}

// The cases follow the order of Motion in passage.rs.
fn passed(in: Varying, x: u32, y: u32, size: vec2<u32>) -> vec4<u32> {
    let across = in.data.y;
    let down = in.data.z;
    let at = in.tint.x;
    let total = in.tint.y;
    let black = vec4<u32>(0u, 0u, 0u, 255u);
    let old = old_at(x, y);
    var result = new_at(x, y);
    switch in.data.x {
        case 0u: {
            result = old;
        }
        case 2u: {
            result = mixed(old, result, at, total);
        }
        case 3u: {
            if 2u * at <= total {
                result = mixed(old, black, 2u * at, total);
            } else {
                result = mixed(black, result, 2u * at - total, total);
            }
        }
        case 4u: {
            if x + across >= size.x {
                result = new_at(x + across - size.x, y);
            } else {
                result = old_at(x + across, y);
            }
        }
        case 5u: {
            if y + down >= size.y {
                result = new_at(x, y + down - size.y);
            } else {
                result = old_at(x, y + down);
            }
        }
        case 6u: {
            result = old;
            if x + across >= size.x {
                result = stacked(new_at(x + across - size.x, y), old);
            }
        }
        case 7u: {
            if x + across < size.x {
                result = stacked(old_at(x + across, y), result);
            }
        }
        case 8u: {
            if x >= across {
                result = old;
            }
        }
        case 9u: {
            let doubled = 2u * x + 1u;
            if max(doubled, size.x) - min(doubled, size.x) > in.tint.w {
                result = old;
            }
        }
        case 10u: {
            if threshold(y * size.x + x) >= in.data.w {
                result = old;
            }
        }
        default: {}
    }
    return result;
}

@fragment
fn passage(in: Varying) -> @location(0) vec4<f32> {
    let at = vec2<u32>(in.at.xy);
    var color = passed(in, at.x, at.y, textureDimensions(new_page));
    if in.place.x != 0 {
        color.a = 255u;
    }
    return vec4<f32>(color) / 255.0;
}
"#;
