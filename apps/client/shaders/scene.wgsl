struct Transform {
    view_projection: mat4x4<f32>,
}

var<push_constant> transform: Transform;

struct WorldOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world: vec3<f32>,
    @location(2) @interpolate(flat) surface: u32,
}

struct HudOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_world(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>,
    @location(2) surface: u32) -> WorldOutput {
    var clip = transform.view_projection * vec4<f32>(position, 1.0);
    if surface == 9u || surface == 10u {
        clip.z = clip.w * 0.999999;
    }
    return WorldOutput(clip, color, position, surface);
}

fn noise_at(position: vec2<f32>) -> f32 {
    let mixed = fract(position * vec2<f32>(0.1031, 0.1379));
    return fract(dot(mixed, vec2<f32>(17.0, 23.0)) + mixed.x * mixed.y * 11.7);
}

fn soft_noise(position: vec2<f32>) -> f32 {
    let cell = floor(position);
    let sub = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), fract(position));
    return mix(mix(noise_at(cell), noise_at(cell + vec2<f32>(1.0, 0.0)), sub.x),
        mix(noise_at(cell + vec2<f32>(0.0, 1.0)), noise_at(cell + vec2<f32>(1.0)), sub.x), sub.y);
}

fn seam(value: f32, width: f32, aa: f32) -> f32 {
    let edge = abs(fract(value + 0.5) - 0.5);
    return (1.0 - smoothstep(width, width + aa, edge)) * (1.0 - smoothstep(0.17, 0.46, aa));
}

@fragment
fn fs_world(input: WorldOutput) -> @location(0) vec4<f32> {
    if input.surface == 0u {
        return input.color;
    }
    if input.surface == 10u {
        let elevation = clamp(input.world.y / input.color.a, 0.0, 1.0);
        return vec4<f32>(mix(vec3<f32>(0.66, 0.66, 0.59), vec3<f32>(0.17, 0.36, 0.51), elevation), 1.0);
    }
    let across = dpdx(input.world);
    let vertical = dpdy(input.world);
    let normal = abs(cross(across, vertical));
    let width = max(0.001, max(length(across), length(vertical)));
    let uv = select(select(input.world.xy, input.world.zy, normal.x > normal.z),
        input.world.xz, normal.y >= max(normal.x, normal.z));
    let grain = (noise_at(floor(uv * 69.0)) - 0.5) * (1.0 - smoothstep(0.004, 0.018, width));
    let grime = soft_noise(uv * 2.4) - 0.5;
    let haze = vec3<f32>(0.66, 0.66, 0.59);
    var shade = 1.0 + grain * 0.14;
    switch input.surface {
        case 1u: {
            shade += grime * 0.32 - max(seam(uv.x * 0.46, 0.009, width * 0.46),
                seam(uv.y * 0.62, 0.014, width * 0.62)) * 0.32;
        }
        case 2u: {
            let brick = vec2<f32>(uv.x * 2.45 + 0.5 * floor(uv.y * 5.7), uv.y * 5.7);
            let mortar = max(seam(brick.x, 0.036, width * 2.45), seam(brick.y, 0.052, width * 5.7));
            let variation = (noise_at(floor(brick)) - 0.5) * 0.34 * (1.0 - smoothstep(0.02, 0.14, width));
            let brick_color = input.color.rgb * (shade + variation + grime * 0.19);
            let mortar_color = vec3<f32>(0.38, 0.30, 0.23) * (0.85 + grime * 0.25);
            return vec4<f32>(mix(mix(brick_color, mortar_color, mortar), haze,
                smoothstep(17.0, 105.0, 1.0 / input.position.w) * 0.68), 1.0);
        }
        case 3u: {
            let ribs = (cos(uv.x * 42.0) - 0.12 * cos(uv.x * 84.0)) * (1.0 - smoothstep(0.018, 0.085, width));
            shade += ribs * 0.19 + grime * 0.22 - seam(uv.y * 0.85, 0.025, width) * 0.35;
        }
        case 4u: {
            let fibers = soft_noise(vec2<f32>(uv.x * 1.1, uv.y * 29.0));
            shade += (fibers - 0.5) * 0.35 * (1.0 - smoothstep(0.015, 0.06, width))
                - seam(uv.y * 5.5, 0.021, width * 5.5) * 0.46;
        }
        case 5u: {
            shade += grime * 0.12 - max(seam(uv.x * 3.0, 0.034, width * 3.0),
                seam(uv.y * 3.0, 0.034, width * 3.0)) * 0.42;
        }
        case 6u: {
            let slats = seam(uv.y * 6.5, 0.075, width * 6.5);
            shade += grime * 0.15 - slats * 0.29;
        }
        case 7u: {
            return vec4<f32>(input.color.rgb * (0.97 + noise_at(floor(uv * 15.0)) * 0.08), 1.0);
        }
        case 8u: {
            shade += grain * 0.21 + grime * 0.33 - seam(uv.x * 0.28 + uv.y * 0.16, 0.006, width * 0.4) * 0.27;
        }
        case 9u: {
            let elevation = clamp(input.world.y / input.color.a, 0.0, 1.0);
            let clouds_uv = input.world.xz / input.color.a + vec2<f32>(0.36, 0.41) * elevation;
            let clouds = soft_noise(clouds_uv * vec2<f32>(4.0, 7.5) + vec2<f32>(0.2, elevation * 3.2)) * 0.72
                + soft_noise(clouds_uv * 15.0 + vec2<f32>(0.0, elevation * 4.0)) * 0.28;
            let blue = mix(haze, vec3<f32>(0.17, 0.36, 0.51), smoothstep(0.0, 0.93, elevation));
            return vec4<f32>(mix(blue, vec3<f32>(0.84, 0.78, 0.66),
                smoothstep(0.49, 0.82, clouds) * smoothstep(0.09, 0.38, elevation) * 0.44), 1.0);
        }
        default: {}
    }
    let fog = smoothstep(17.0, 105.0, 1.0 / input.position.w) * 0.68;
    return vec4<f32>(mix(input.color.rgb * shade, haze, fog), input.color.a);
}

@vertex
fn vs_hud(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> HudOutput {
    return HudOutput(transform.view_projection * vec4<f32>(position, 1.0), color);
}

@fragment
fn fs_hud(input: HudOutput) -> @location(0) vec4<f32> {
    return input.color;
}
