struct Transform {
    view_projection: mat4x4<f32>,
    eye: vec4<f32>,
}

var<push_constant> transform: Transform;

struct WorldOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world: vec3<f32>,
    @location(2) @interpolate(flat) surface: u32,
    @location(3) to_eye: vec3<f32>,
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
    return WorldOutput(clip, color, position, surface, transform.eye.xyz - position);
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
    if input.surface == 12u {
        return input.color;
    }
    if input.surface == 10u {
        let elevation = clamp(input.world.y / input.color.a, 0.0, 1.0);
        return vec4<f32>(mix(vec3<f32>(0.66, 0.66, 0.59), vec3<f32>(0.17, 0.36, 0.51), elevation), 1.0);
    }
    let across = dpdx(input.world);
    let vertical = dpdy(input.world);
    let view = normalize(input.to_eye);
    let raw = normalize(cross(across, vertical));
    let n = select(-raw, raw, dot(view, raw) > 0.0);
    let normal = abs(n);
    let width = max(0.001, max(length(across), length(vertical)));
    let uv = select(select(input.world.xy, input.world.zy, normal.x > normal.z),
        input.world.xz, normal.y >= max(normal.x, normal.z));
    let grain = (noise_at(floor(uv * 69.0)) - 0.5) * (1.0 - smoothstep(0.004, 0.018, width));
    let grime = soft_noise(uv * 2.4) - 0.5;
    let haze = vec3<f32>(0.66, 0.66, 0.59);
    var shade = 1.0 + grain * 0.10;
    var base = input.color.rgb;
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
            base = mix(brick_color, mortar_color, mortar);
            shade = 1.0;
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
    let metal = input.surface == 3u || input.surface == 6u || input.surface == 11u;
    let wet = select(0.0, smoothstep(0.42,0.68,soft_noise(uv * vec2<f32>(0.41,0.79))),
        input.surface == 8u && n.y > 0.9);
    // Exposed coatings wear faster near the ground. Filter fine flecks at distance.
    if metal && abs(n.y) < 0.2 {
        let wear = (1.0 - smoothstep(0.0,0.9,input.world.y)) * smoothstep(0.12,0.44,grime + grain*0.22);
        base = mix(base,vec3<f32>(0.38,0.20,0.095),wear * 0.53);
    }
    let rough = clamp(select(0.85,0.37,metal) + grime * 0.12 - wet * 0.58, 0.18, 0.99);
    let sun = normalize(vec3<f32>(-0.53,0.80,0.42));
    let bent = normalize(n + vec3<f32>(grime, grain, -grime) * 0.075 * rough);
    let diffuse = max(dot(bent,sun),0.0) * input.color.a;
    let sky = vec3<f32>(0.51,0.59,0.72) * (0.92 + 0.21 * n.y);
    let ambient = sky + vec3<f32>(0.17,0.128,0.068) * (1.0 - n.y);
    let reflected = reflect(-view,bent);
    let env = mix(vec3<f32>(0.20,0.16,0.12), vec3<f32>(0.49,0.64,0.76),
        smoothstep(-0.15,0.5,reflected.y));
    let gloss = 1.0 - rough;
    let fresnel = pow(1.0 - clamp(dot(view,bent),0.0,1.0),4.0);
    let highlight = pow(max(dot(reflected,sun),0.0),mix(7.0,105.0,gloss)) * diffuse;
    let contact = 1.0 - 0.32 * (1.0 - smoothstep(0.0, 0.58, input.world.y)) * (1.0 - abs(n.y));
    let lit = base * shade * contact * (ambient + vec3<f32>(0.57,0.49,0.38) * diffuse) * (1.0 - wet*0.24)
        + gloss * (env * (0.09 + fresnel*0.43) + vec3<f32>(0.75,0.65,0.51) * highlight);
    let fog = smoothstep(22.0, 110.0, 1.0 / input.position.w) * 0.57;
    return vec4<f32>(mix(lit, haze, fog), 1.0);
}

@vertex
fn vs_hud(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> HudOutput {
    return HudOutput(transform.view_projection * vec4<f32>(position, 1.0), color);
}

@fragment
fn fs_hud(input: HudOutput) -> @location(0) vec4<f32> {
    return input.color;
}
