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

fn mixed(a: vec4<u32>, b: vec4<u32>, weight: u32) -> vec4<u32> {
    return (a * (4096u - weight) + b * weight + 2048u) / 4096u;
}

fn stacked(front: vec4<u32>, back: vec4<u32>) -> vec4<u32> {
    return min(front + (back * (255u - front.a) + 127u) / 255u, vec4<u32>(255u));
}

// The functions from here to the end repeat passage.rs in the same whole numbers.
fn grain(index: u32) -> u32 {
    var state = index + 0x9e3779b9u;
    state = (state ^ (state >> 16u)) * 0x7feb352du;
    state = (state ^ (state >> 15u)) * 0x846ca68bu;
    return (state ^ (state >> 16u)) >> 16u;
}

fn smoothed(value: u32) -> u32 {
    let low = min(value, 4096u - value);
    let square = low * low;
    let rise = ((5u * square) >> 4u) * 2048u / ((16777216u + square) >> 4u);
    return select(rise, 4096u - rise, value > 2048u);
}

fn root(value: u32) -> u32 {
    var result = 0u;
    for (var bit = 32768u; bit > 0u; bit = bit >> 1u) {
        let next = result | bit;
        if next * next <= value {
            result = next;
        }
    }
    return result;
}

fn apart(a: u32, b: u32) -> u32 {
    return max(a, b) - min(a, b);
}

fn turn(x: u32, y: u32) -> u32 {
    let across = apart(x, 32768u);
    let down = apart(y, 32768u);
    let ratio = min(across, down) * 32768u / max(max(across, down), 1u);
    let part = (ratio * (8192u + ((2847u * (32768u - ratio)) >> 15u))) >> 15u;
    let from_axis = select(16384u - part, part, across <= down);
    var angle = 65536u - from_axis;
    if x >= 32768u {
        angle = select(32768u - from_axis, from_axis, y <= 32768u);
    } else if y > 32768u {
        angle = 32768u + from_axis;
    }
    return angle & 0xffffu;
}

fn flipped(value: u32, flip: u32) -> u32 {
    return select(value, 65535u - value, flip != 0u);
}

fn ordered(in: Varying, at: vec2<u32>, size: vec2<u32>) -> u32 {
    let flip = (in.data.w >> 8u) & 0xffu;
    let place = (2u * at + 1u) * 32768u / size;
    let x = place.x;
    let y = place.y;
    let u = flipped(x, flip & 1u);
    let v = flipped(y, flip & 2u);
    let a = min(apart(2u * x, 65536u), 65535u);
    let b = min(apart(2u * y, 65536u), 65535u);
    var value = 0u;
    switch in.data.w & 0xffu {
        case 0u: { value = u; }
        case 1u: { value = v; }
        case 2u: { value = a; }
        case 3u: { value = b; }
        case 4u: { value = (u + v) / 2u; }
        case 5u: {
            let across = (a * (in.tint.w & 0xffffu)) >> 16u;
            let down = (b * (in.tint.w >> 16u)) >> 16u;
            value = 2u * root(across * across + down * down);
        }
        case 6u: { value = (a + b) / 2u; }
        case 7u: { value = min(a, b); }
        case 8u: { value = max(a, b); }
        case 9u: { value = (turn(x, y) * (in.data.w >> 16u)) & 0xffffu; }
        case 10u: {
            let angle = turn(x, y);
            value = 2u * min(angle, 65536u - angle);
        }
        case 11u: { value = grain(x * 480u / 65536u); }
        case 12u: { value = grain(y * 270u / 65536u); }
        default: { value = grain((y * 42u / 65536u) * 54u + x * 54u / 65536u); }
    }
    return flipped(min(value, 65535u), flip & 4u);
}

fn within(at: vec2<i32>, size: vec2<u32>) -> bool {
    return all(at >= vec2<i32>(0)) && all(at < vec2<i32>(size));
}

// The cases follow the order of Motion in passage.rs.
fn passed(in: Varying, x: u32, y: u32, size: vec2<u32>) -> vec4<u32> {
    let black = vec4<u32>(0u, 0u, 0u, 255u);
    let before = old_at(x, y);
    let after = new_at(x, y);
    let at = vec2<i32>(vec2<u32>(x, y));
    let from_old = at + in.place.yz;
    let from_new = at + vec2<i32>(in.place.w, bitcast<i32>(in.tint.x));
    switch in.data.x {
        case 0u: { return before; }
        case 2u: { return black; }
        case 3u: { return mixed(before, after, in.data.y); }
        case 4u: { return mixed(black, before, in.data.y); }
        case 5u: { return mixed(black, after, in.data.y); }
        case 6u: {
            if within(from_new, size) {
                return new_at(u32(from_new.x), u32(from_new.y));
            }
            if within(from_old, size) {
                return old_at(u32(from_old.x), u32(from_old.y));
            }
            return black;
        }
        case 7u: {
            if within(from_new, size) {
                return stacked(new_at(u32(from_new.x), u32(from_new.y)), before);
            }
            return before;
        }
        case 8u: {
            if within(from_old, size) {
                return stacked(old_at(u32(from_old.x), u32(from_old.y)), after);
            }
            return after;
        }
        case 9u: {
            let order = ordered(in, vec2<u32>(x, y), size);
            let sweep = in.data.y;
            let edge = in.data.z;
            let reached = min(sweep - min(sweep, order), edge);
            return mixed(before, after, smoothed(reached * 4096u / edge));
        }
        default: { return after; }
    }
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

#[cfg(test)]
mod tests {
    use wgpu::naga::front::wgsl;
    use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};

    /// Machines without a graphics card skip every other test that compiles the shader.
    #[test]
    fn the_shader_is_valid_without_a_graphics_card() {
        let source = super::SOURCE;
        let module =
            wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
        if let Err(error) = validator.validate(&module) {
            panic!("{}", error.emit_to_string(source));
        }
    }
}
