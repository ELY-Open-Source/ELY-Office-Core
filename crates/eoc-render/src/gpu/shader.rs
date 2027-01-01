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
    var position = mapped(in);
    if (in.data.w & 4u) != 0u {
        let low = bitcast<vec2<f32>>(in.data.xy);
        let high = bitcast<vec2<f32>>(vec2<u32>(in.tint.x, in.tint.w));
        if any(position < low) || any(position >= high) {
            discard;
        }
    }
    if (in.data.w & 8u) != 0u {
        let first = bitcast<vec2<f32>>(in.data.xy);
        let last = bitcast<vec2<f32>>(vec2<u32>(in.tint.x, in.tint.w));
        position = clamp(position, first, last);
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

@fragment
fn cell(in: Varying) -> @location(0) vec4<f32> {
    let position = mapped(in);
    let size = vec2<i32>(in.data.xy);
    if in.data.w != 0u {
        let whole = vec2<i32>(floor(position)) + in.place.zw;
        if any(whole < vec2<i32>(0)) || any(whole >= size) {
            discard;
        }
    }
    let texel = clamp(vec2<i32>(floor(position + TIE)) + in.place.zw, vec2<i32>(0), size - 1);
    return faded(textureLoad(picture, in.place.xy + texel, 0), bitcast<f32>(in.tint.y));
}

// data holds the size of the read plate, the radius, and flags for the axis and the tint.
@fragment
fn blur(in: Varying) -> @location(0) vec4<f32> {
    let at = vec2<i32>(floor(in.at.xy) - vec2<f32>(in.column.w, in.row.w)) + in.place.zw;
    let size = vec2<i32>(in.data.xy);
    let radius = i32(in.data.z);
    let axis = in.data.w & 1u;
    if at[1u - axis] < 0 || at[1u - axis] >= size[1u - axis] {
        discard;
    }
    var sum = 0u;
    let last = min(at[axis] + radius, size[axis] - 1);
    for (var position = max(at[axis] - radius, 0); position <= last; position++) {
        var texel = at;
        texel[axis] = position;
        sum += u32(textureLoad(picture, in.place.xy + texel, 0).a * 255.0 + 0.5);
    }
    let value = (sum + in.data.z) / (2u * in.data.z + 1u);
    if (in.data.w & 2u) == 0u {
        return vec4<f32>(f32(value) / 255.0);
    }
    return covering(bytes(in.tint.x), value);
}

// Outlines and paints that only this frame uses.
@group(1) @binding(0) var<storage, read> passing: array<u32>;

const PASSING: u32 = 0x80000000u;

fn word(at: u32) -> u32 {
    if (at & PASSING) != 0u {
        return passing[at & ~PASSING];
    }
    return texels[at];
}

fn real(at: u32) -> f32 {
    return bitcast<f32>(word(at));
}

fn covering(color: vec4<u32>, coverage: u32) -> vec4<f32> {
    let alpha = scaled(color.a, coverage);
    let front = (color.rgb * alpha + 127u) / 255u;
    return vec4<f32>(vec4<u32>(front, alpha)) / 255.0;
}

// Counts the same sixteen points of a pixel as the CPU painter.
fn covered(in: Varying, pixel: vec2<f32>) -> u32 {
    let start = in.data.x;
    let bands = word(start);
    let top = real(start + 1u);
    let density = real(start + 2u);
    let even_odd = (in.data.y & 1u) != 0u;
    let turned = in.row.x != 0.0;
    var count = 0u;
    for (var line = 0u; line < 4u; line++) {
        let x = pixel.x + vec4<f32>(0.125, 0.375, 0.625, 0.875);
        let y = pixel.y + (f32(line) + 0.5) * 0.25;
        let xs = in.column.x * x + in.column.y * y + in.column.z;
        let ys = in.row.x * x + in.row.y * y + in.row.z;
        var first = start + 4u + bands * 2u;
        var size = word(start + 3u);
        if !turned {
            let band = u32(clamp(floor((ys.x - top) * density), 0.0, f32(bands - 1u)));
            first = start + word(start + 4u + band * 2u);
            size = word(start + 5u + band * 2u);
        }
        var winding = vec4<i32>(0);
        for (var index = 0u; index < size; index++) {
            let at = first + index * 4u;
            let x0 = real(at);
            let y0 = real(at + 1u);
            let y1 = real(at + 2u);
            let crossing = x0 + (ys - y0) * real(at + 3u);
            let hit = (ys > vec4<f32>(min(y0, y1))) & (ys <= vec4<f32>(max(y0, y1))) & (crossing < xs);
            winding += select(vec4<i32>(0), vec4<i32>(select(-1, 1, y1 > y0)), hit);
        }
        if even_odd {
            winding = winding & vec4<i32>(1);
        }
        let inside = select(vec4<u32>(0u), vec4<u32>(1u), winding != vec4<i32>(0));
        count += inside.x + inside.y + inside.z + inside.w;
    }
    return min(count * 16u, 255u);
}

// data.z points to two rows of a matrix, followed by the stops or the cells.
fn painted(in: Varying, pixel: vec2<f32>) -> vec4<u32> {
    let kind = in.data.y >> 1u;
    if kind == 0u {
        return bytes(in.tint.x);
    }
    let at = in.data.z;
    let point = vec3<f32>(vec2<f32>(in.place.zw) + pixel + 0.5, 1.0);
    let place = vec2<f32>(
        dot(vec3<f32>(real(at), real(at + 1u), real(at + 2u)), point),
        dot(vec3<f32>(real(at + 3u), real(at + 4u), real(at + 5u)), point),
    );
    if kind == 3u {
        let cell = vec2<i32>(floor(place)) & vec2<i32>(7);
        let row = (word(at + 6u + u32(cell.y) / 4u) >> (8u * (u32(cell.y) % 4u))) & 255u;
        return bytes(word(at + select(9u, 8u, (row & (128u >> u32(cell.x))) != 0u)));
    }
    let amount = select(place.x, length(place), kind == 2u);
    let count = word(at + 6u);
    var next = 0u;
    while next < count && real(at + 7u + 2u * next) <= amount {
        next++;
    }
    let after = at + 7u + 2u * min(next, count - 1u);
    if next == 0u || next == count {
        return bytes(word(after + 1u));
    }
    let before = after - 2u;
    let part = (amount - real(before)) / (real(after) - real(before));
    let color = mix(vec4<f32>(bytes(word(before + 1u))), vec4<f32>(bytes(word(after + 1u))), part);
    return vec4<u32>(color + 0.5);
}

@fragment
fn figure(in: Varying) -> @location(0) vec4<f32> {
    let pixel = floor(in.at.xy) - vec2<f32>(in.column.w, in.row.w);
    let coverage = covered(in, pixel);
    if coverage == 0u {
        discard;
    }
    return covering(painted(in, pixel), coverage);
}

@fragment
fn clip(in: Varying) -> @location(0) vec4<f32> {
    let pixel = floor(in.at.xy) - vec2<f32>(in.column.w, in.row.w);
    return vec4<f32>(f32(covered(in, pixel)) / 255.0);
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
