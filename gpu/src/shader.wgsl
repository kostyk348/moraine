// Moraine GPU backend — WGSL-порт src/render.rs (CPU-эталон).
// Та же математика: fBm + ridged рельеф, точное пересечение билинейной ячейки
// (квадратное уравнение), 2-уровневый DDA (блоки → ячейки), аналитическое небо
// с fBm-облаками, вода (Fresnel + отражение, до 3 уровней), жёсткие тени,
// exp-туман, ACES + гамма 2.2. Джиттер сэмплов — тот же hash_u32, что на CPU.
//
// Компактность важна: компилятор драйвера (FXC/DXC) не любит раздутые шейдеры
// (три рекурсивные копии трассировки давали ~100 с компиляции). Поэтому отражения
// воды композируются итеративно: цвет = A + B·L, где слой воды даёт
// A = (1-f)(deep·(1-fres) + glint) + f·fc, B = (1-f)·fres.

struct Params {
    dims: vec4<f32>,      // size, cell, inv_cell, n
    dims2: vec4<f32>,     // block, bn, max_h, water_y (1e30 = нет воды)
    sun: vec4<f32>,       // sun_dir.xyz, sun_intensity
    sun_color: vec4<f32>, // rgb, ambient
    zenith: vec4<f32>,    // rgb, cloud_cover
    horizon: vec4<f32>,   // rgb, cloud_alt
    ground: vec4<f32>,    // rgb, cloud_drift
    sky2: vec4<f32>,      // fog_density, exposure, sphere_count, debug_kinds
    cam_pos: vec4<f32>,
    cam_fwd: vec4<f32>,   // fwd, aspect
    cam_right: vec4<f32>, // right, half_h (tan(fov/2))
    cam_up: vec4<f32>,
    frame: vec4<f32>,     // w, h, spp, seed
    seeds: vec4<u32>,     // cloud_seed, 0, 0, 0
};

@group(0) @binding(0) var<storage, read> g_h: array<f32>;
@group(0) @binding(1) var<storage, read> g_bmax: array<f32>;
@group(0) @binding(2) var<storage, read> g_spheres: array<vec4<f32>>;
@group(0) @binding(3) var<uniform> U: Params;
@group(0) @binding(4) var<storage, read_write> g_out: array<u32>;

const INF: f32 = 1e30;
const EPS_T: f32 = 1e-2;

// ───────────────────────────── хэши и шум (как в noise.rs) ─────────────────────────────

fn hash_u32(x0: u32) -> u32 {
    var x = x0;
    x = x ^ (x >> 16u);
    x = x * 0x7feb352du;
    x = x ^ (x >> 15u);
    x = x * 0x846ca68bu;
    x = x ^ (x >> 16u);
    return x;
}

fn hash2i(ix: i32, iz: i32, seed: u32) -> u32 {
    let a = bitcast<u32>(ix) * 0x9E3779B1u;
    let b = bitcast<u32>(iz) * 0x85EBCA77u;
    let rot = (b << 13u) | (b >> 19u);
    return hash_u32(a ^ rot ^ (seed * 0xC2B2AE3Du));
}

fn hash2f(ix: i32, iz: i32, seed: u32) -> f32 {
    return f32(hash2i(ix, iz, seed) >> 8u) * (1.0 / 16777216.0);
}

fn fade(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}

fn sstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn value_noise2(x: f32, z: f32, seed: u32) -> f32 {
    let xf = floor(x);
    let zf = floor(z);
    let fx = x - xf;
    let fz = z - zf;
    let ix = i32(xf);
    let iz = i32(zf);
    let a = hash2f(ix, iz, seed);
    let b = hash2f(ix + 1, iz, seed);
    let c = hash2f(ix, iz + 1, seed);
    let d = hash2f(ix + 1, iz + 1, seed);
    let u = fade(fx);
    let v = fade(fz);
    let ab = a + (b - a) * u;
    let cd = c + (d - c) * u;
    return ab + (cd - ab) * v;
}

fn fbm2(x: f32, z: f32, octaves: u32, seed: u32, lacunarity: f32, gain: f32) -> f32 {
    var amp = 1.0;
    var freq = 1.0;
    var sum = 0.0;
    var norm = 0.0;
    var s = seed;
    for (var i = 0u; i < octaves; i++) {
        sum = sum + amp * value_noise2(x * freq, z * freq, s);
        norm = norm + amp;
        amp = amp * gain;
        freq = freq * lacunarity;
        s = s * 1664525u + 1013904223u;
    }
    if (norm > 0.0) {
        return sum / norm;
    }
    return 0.0;
}

fn sgn(x: f32) -> i32 {
    if (x > 0.0) {
        return 1;
    }
    if (x < 0.0) {
        return -1;
    }
    return 0;
}

// ───────────────────────────── рельеф: высота, нормаль, пересечение ─────────────────────────────

fn h_at(ix: i32, iz: i32) -> f32 {
    let nn = i32(U.dims.w);
    return g_h[iz * (nn + 1) + ix];
}

fn height_clamped(x: f32, z: f32) -> f32 {
    let n = U.dims.w;
    let cell = U.dims.y;
    let gx = clamp(x / cell, 0.0, n - 1e-4);
    let gz = clamp(z / cell, 0.0, n - 1e-4);
    let ix = i32(gx);
    let iz = i32(gz);
    let u = gx - f32(ix);
    let v = gz - f32(iz);
    let h00 = h_at(ix, iz);
    let h10 = h_at(ix + 1, iz);
    let h01 = h_at(ix, iz + 1);
    let h11 = h_at(ix + 1, iz + 1);
    return h00 + (h10 - h00) * u + (h01 - h00) * v + (h11 - h10 - h01 + h00) * u * v;
}

fn normal_at(x: f32, z: f32) -> vec3<f32> {
    let e = U.dims.y * 0.5;
    let hx = height_clamped(x + e, z) - height_clamped(x - e, z);
    let hz = height_clamped(x, z + e) - height_clamped(x, z - e);
    return normalize(vec3<f32>(-hx, 2.0 * e, -hz));
}

// Точное пересечение луча с билинейной ячейкой (ix, iz) на [ta, tb].
// Возвращает t или -1.0 (промах).
fn hit_cell(o: vec3<f32>, d: vec3<f32>, ix: i32, iz: i32, ta: f32, tb: f32) -> f32 {
    if (ta >= tb) {
        return -1.0;
    }
    let cell = U.dims.y;
    let inv = U.dims.z;
    let x0 = f32(ix) * cell;
    let z0 = f32(iz) * cell;
    let h00 = h_at(ix, iz);
    let h10 = h_at(ix + 1, iz);
    let h01 = h_at(ix, iz + 1);
    let h11 = h_at(ix + 1, iz + 1);
    let a = h10 - h00;
    let b = h01 - h00;
    let cc = h11 - h10 - h01 + h00;
    let u0 = (o.x - x0) * inv;
    let uxt = d.x * inv;
    let v0 = (o.z - z0) * inv;
    let vzt = d.z * inv;
    let qa = cc * uxt * vzt;
    let qb = a * uxt + b * vzt + cc * (u0 * vzt + v0 * uxt) - d.y;
    let qc = h00 + a * u0 + b * v0 + cc * u0 * v0 - o.y;
    let eps = 1e-9;
    if (abs(qa) < eps) {
        if (abs(qb) < eps) {
            return -1.0;
        }
        let t = -qc / qb;
        if (t >= ta && t <= tb) {
            return t;
        }
        return -1.0;
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if (disc < 0.0) {
        return -1.0;
    }
    let sq = sqrt(disc);
    let r1 = (-qb - sq) / (2.0 * qa);
    let r2 = (-qb + sq) / (2.0 * qa);
    let lo = min(r1, r2);
    let hi = max(r1, r2);
    if (lo >= ta && lo <= tb) {
        return lo;
    }
    if (hi >= ta && hi <= tb) {
        return hi;
    }
    return -1.0;
}

fn intersect_block(o: vec3<f32>, d: vec3<f32>, ta: f32, tb: f32, bx: i32, bz: i32, bmax: f32) -> f32 {
    let n = i32(U.dims.w);
    let cell = U.dims.y;
    let blk = i32(U.dims2.x);
    let x_lo = bx * blk;
    let x_hi = min(x_lo + blk, n);
    let z_lo = bz * blk;
    let z_hi = min(z_lo + blk, n);
    let px = o.x + d.x * ta;
    let pz = o.z + d.z * ta;
    var ix = clamp(i32(floor(px / cell)), x_lo, x_hi - 1);
    var iz = clamp(i32(floor(pz / cell)), z_lo, z_hi - 1);
    let sx = sgn(d.x);
    let sz = sgn(d.z);
    var tmax_x = INF;
    var tdx = INF;
    if (sx != 0) {
        let bwx = select(f32(ix) * cell, f32(ix + 1) * cell, sx > 0);
        tmax_x = (bwx - px) / d.x + ta;
        tdx = cell / abs(d.x);
    }
    var tmax_z = INF;
    var tdz = INF;
    if (sz != 0) {
        let bwz = select(f32(iz) * cell, f32(iz + 1) * cell, sz > 0);
        tmax_z = (bwz - pz) / d.z + ta;
        tdz = cell / abs(d.z);
    }
    let max_iters = (x_hi - x_lo + z_hi - z_lo + 4) * 2;
    var tcur = ta;
    var iters = 0;
    while (tcur < tb && iters < max_iters) {
        iters = iters + 1;
        let tnext = min(min(tmax_x, tmax_z), tb);
        let y0 = o.y + d.y * tcur;
        let y1 = o.y + d.y * tnext;
        if (min(y0, y1) <= bmax && max(y0, y1) >= 0.0) {
            let t = hit_cell(o, d, ix, iz, tcur, tnext);
            if (t >= 0.0) {
                return t;
            }
        }
        if (tnext >= tb) {
            break;
        }
        if (tmax_x <= tmax_z) {
            tcur = tmax_x;
            tmax_x = tmax_x + tdx;
            ix = ix + sx;
            if (ix < x_lo || ix >= x_hi) {
                break;
            }
        } else {
            tcur = tmax_z;
            tmax_z = tmax_z + tdz;
            iz = iz + sz;
            if (iz < z_lo || iz >= z_hi) {
                break;
            }
        }
    }
    return -1.0;
}

fn terrain_intersect(o: vec3<f32>, d: vec3<f32>, tmin: f32, tmax_in: f32) -> f32 {
    let bsize = U.dims.x;
    let max_h = U.dims2.z;
    var t0 = tmin;
    var t1 = tmax_in;
    // AABB [0,size] x [0, max_h+1e-3] x [0,size]
    for (var a = 0; a < 3; a++) {
        let oa = o[a];
        let da = d[a];
        let ha = select(bsize, max_h + 1e-3, a == 1);
        if (abs(da) < 1e-12) {
            if (oa < 0.0 || oa > ha) {
                return -1.0;
            }
        } else {
            var ta = (0.0 - oa) / da;
            var tb = (ha - oa) / da;
            if (ta > tb) {
                let tmp = ta;
                ta = tb;
                tb = tmp;
            }
            t0 = max(t0, ta);
            t1 = min(t1, tb);
            if (t0 > t1) {
                return -1.0;
            }
        }
    }
    if (t1 <= t0) {
        return -1.0;
    }
    // DDA по блокам
    let cell = U.dims.y;
    let blk = i32(U.dims2.x);
    let bn = i32(U.dims2.y);
    let bstep = f32(blk) * cell;
    let px = o.x + d.x * t0;
    let pz = o.z + d.z * t0;
    var ix = clamp(i32(floor(px / bstep)), 0, bn - 1);
    var iz = clamp(i32(floor(pz / bstep)), 0, bn - 1);
    let sx = sgn(d.x);
    let sz = sgn(d.z);
    var tmax_x = INF;
    var tdx = INF;
    if (sx != 0) {
        let bwx = select(f32(ix) * bstep, f32(ix + 1) * bstep, sx > 0);
        tmax_x = (bwx - px) / d.x + t0;
        tdx = bstep / abs(d.x);
    }
    var tmax_z = INF;
    var tdz = INF;
    if (sz != 0) {
        let bwz = select(f32(iz) * bstep, f32(iz + 1) * bstep, sz > 0);
        tmax_z = (bwz - pz) / d.z + t0;
        tdz = bstep / abs(d.z);
    }
    var tcur = t0;
    var iters = 0;
    while (tcur < t1 && iters < 16384) {
        iters = iters + 1;
        let tnext = min(min(tmax_x, tmax_z), t1);
        let bmax = g_bmax[iz * bn + ix] + 1e-3;
        let y0 = o.y + d.y * tcur;
        let y1 = o.y + d.y * tnext;
        if (min(y0, y1) <= bmax && max(y0, y1) >= 0.0) {
            let t = intersect_block(o, d, tcur, tnext, ix, iz, bmax);
            if (t >= 0.0) {
                return t;
            }
        }
        if (tnext >= t1) {
            break;
        }
        if (tmax_x <= tmax_z) {
            tcur = tmax_x;
            tmax_x = tmax_x + tdx;
            ix = ix + sx;
            if (ix < 0 || ix >= bn) {
                break;
            }
        } else {
            tcur = tmax_z;
            tmax_z = tmax_z + tdz;
            iz = iz + sz;
            if (iz < 0 || iz >= bn) {
                break;
            }
        }
    }
    return -1.0;
}

// ───────────────────────────── сферы ─────────────────────────────

fn sphere_count() -> i32 {
    return i32(U.sky2.z);
}

fn sphere_intersect(i: i32, o: vec3<f32>, d: vec3<f32>, tmin: f32, tmax: f32) -> f32 {
    let c = g_spheres[i * 2];
    let oc = o - c.xyz;
    let b = dot(oc, d);
    let cc = dot(oc, oc) - c.w * c.w;
    let disc = b * b - cc;
    if (disc < 0.0) {
        return -1.0;
    }
    let sq = sqrt(disc);
    let t1 = -b - sq;
    if (t1 > tmin && t1 < tmax) {
        return t1;
    }
    let t2 = -b + sq;
    if (t2 > tmin && t2 < tmax) {
        return t2;
    }
    return -1.0;
}

// ───────────────────────────── небо и свет ─────────────────────────────

fn sky_radiance(d: vec3<f32>) -> vec3<f32> {
    let y = d.y;
    var c: vec3<f32>;
    if (y >= 0.0) {
        let t = pow(max(y, 0.0), 0.55);
        c = mix(U.horizon.rgb, U.zenith.rgb, t);
    } else {
        c = mix(U.ground.rgb, U.horizon.rgb, pow(clamp(1.0 + y, 0.0, 1.0), 1.5));
    }
    if (y > 0.0) {
        let warm = pow(1.0 - min(y, 1.0), 5.0) * (0.30 + 0.70 * max(dot(d, U.sun.xyz), 0.0));
        c = c + U.sun_color.rgb * (warm * 0.32);
    }
    let sd = max(dot(d, U.sun.xyz), 0.0);
    if (sd > 0.0) {
        let disc = sstep(0.99985, 0.99993, sd) * 22.0;
        let glow = pow(sd, 180.0) * 0.60 + pow(sd, 90.0) * 0.45 + pow(sd, 18.0) * 0.08;
        c = c + U.sun_color.rgb * ((disc + glow * U.sun.w));
    }
    let cover = U.zenith.w;
    if (cover > 0.0 && y > 0.012) {
        let k = U.horizon.w / y;
        let kk = min(k, 60000.0) * 0.0005;
        let qx = d.x * kk + U.ground.w;
        let qz = d.z * kk;
        let n = fbm2(qx, qz, 5u, U.seeds.x, 2.05, 0.52);
        let edge = 1.0 - cover;
        let cov = sstep(edge, edge + 0.28, n);
        let fadev = sstep(0.012, 0.14, y);
        let lit = 0.25 + 0.95 * sd;
        let shade = 0.42 + 0.95 * clamp(n - edge, 0.0, 1.0);
        let cloud_col = (U.horizon.rgb * 0.35 + U.sun_color.rgb * 0.65 * lit) * shade;
        c = mix(c, cloud_col, cov * fadev * 0.82);
    }
    return c;
}

fn hemisphere(n: vec3<f32>) -> vec3<f32> {
    let up = max(n.y, 0.0);
    let band = U.ground.rgb * 0.35 + U.horizon.rgb * 0.55;
    let top = mix(band, U.zenith.rgb, sqrt(up))
        + U.sun_color.rgb * (U.sun.w * 0.045 * max(0.5 + 0.5 * dot(n, U.sun.xyz), 0.0));
    return top * U.sun_color.w;
}

fn occluded(o: vec3<f32>, d: vec3<f32>) -> bool {
    if (terrain_intersect(o, d, 0.05, 1e5) >= 0.0) {
        return true;
    }
    for (var i = 0; i < sphere_count(); i++) {
        if (sphere_intersect(i, o, d, 0.05, 1e5) >= 0.0) {
            return true;
        }
    }
    return false;
}

fn water_y() -> f32 {
    if (U.dims2.w > 1e20) {
        return 0.0;
    }
    return U.dims2.w;
}

fn has_water() -> bool {
    return U.dims2.w < 1e20;
}

fn fog(col: vec3<f32>, d: vec3<f32>, t: f32) -> vec3<f32> {
    let density = U.sky2.x;
    if (density <= 0.0) {
        return col;
    }
    let f = min(1.0 - exp(-density * t), 0.92);
    let hd = normalize(vec3<f32>(d.x, 0.035, d.z));
    let fc = sky_radiance(hd);
    return mix(col, fc, f);
}

// ───────────────────────────── шейдинг поверхностей ─────────────────────────────

fn shade_terrain(p: vec3<f32>, rd: vec3<f32>, t: f32) -> vec3<f32> {
    let n = normal_at(p.x, p.z);
    let slope = 1.0 - n.y;
    let sea = water_y();
    let rel = clamp((p.y - sea) / 125.0, 0.0, 1.0);
    let rock = vec3<f32>(0.17, 0.145, 0.12);
    let grass = vec3<f32>(0.09, 0.20, 0.05);
    let sand = vec3<f32>(0.45, 0.37, 0.25);
    let snow = vec3<f32>(0.86, 0.88, 0.93);

    var albedo = mix(grass, sand, 1.0 - sstep(0.0, 0.10, rel));
    let m = fbm2(p.x * 0.013, p.z * 0.013, 4u, 77u, 2.0, 0.5);
    albedo = albedo * (0.72 + 0.56 * m);
    let rock_w = max(sstep(0.22, 0.50, slope), sstep(0.45, 0.80, rel));
    albedo = mix(albedo, rock, rock_w);
    let snow_w = sstep(0.68, 0.86, rel) * (1.0 - sstep(0.30, 0.55, slope));
    albedo = mix(albedo, snow, snow_w);
    let grain = fbm2(p.x * 0.09, p.z * 0.09, 3u, 131u, 2.1, 0.55);
    albedo = albedo * (0.86 + 0.28 * grain);

    let sun = U.sun.xyz;
    let ndl = max(dot(n, sun), 0.0);
    var direct = vec3<f32>(0.0);
    if (ndl > 0.0 && !occluded(p + n * 0.05, sun)) {
        direct = U.sun_color.rgb * (U.sun.w * ndl);
    }
    let amb = hemisphere(n);
    let col = albedo * (direct + amb);
    return fog(col, rd, t);
}

fn shade_sphere(i: i32, p: vec3<f32>, rd: vec3<f32>, t: f32) -> vec3<f32> {
    let c = g_spheres[i * 2];
    let alb = g_spheres[i * 2 + 1].xyz;
    let n = normalize(p - c.xyz);
    let sun = U.sun.xyz;
    let ndl = max(dot(n, sun), 0.0);
    var direct = vec3<f32>(0.0);
    if (ndl > 0.0 && !occluded(p + n * 0.05, sun)) {
        direct = U.sun_color.rgb * (U.sun.w * ndl);
    }
    let m = fbm2(p.x * 0.11, p.y * 0.11 + p.z * 0.07, 4u, 55u, 2.0, 0.55);
    let albedo = alb * (0.70 + 0.60 * m);
    let amb = hemisphere(n);
    let hv = normalize(sun + (-rd));
    let spec = pow(max(dot(n, hv), 0.0), 48.0) * 0.35;
    let col = albedo * (direct + amb) + U.sun_color.rgb * (spec * U.sun.w * 0.25);
    return fog(col, rd, t);
}

fn ripple_h(x: f32, z: f32) -> f32 {
    return fbm2(x * 0.045, z * 0.045, 3u, 911u, 2.0, 0.5);
}

fn water_normal(p: vec3<f32>) -> vec3<f32> {
    let e = 1.25;
    let hx = ripple_h(p.x + e, p.z) - ripple_h(p.x - e, p.z);
    let hz = ripple_h(p.x, p.z + e) - ripple_h(p.x, p.z - e);
    let k = 26.0;
    return normalize(vec3<f32>(-hx * k / (2.0 * e), 1.0, -hz * k / (2.0 * e)));
}

// ───────────────────────────── поиск попадания и трассировка ─────────────────────────────

struct Hit {
    t: f32,
    kind: i32, // 0 небо, 1 рельеф, 2 сфера, 3 вода
    sidx: i32,
};

fn find_hit(o: vec3<f32>, d: vec3<f32>) -> Hit {
    var best = INF;
    var kind = 0;
    var sidx = -1;
    let tt = terrain_intersect(o, d, EPS_T, 1e5);
    if (tt >= 0.0) {
        best = tt;
        kind = 1;
    }
    for (var i = 0; i < sphere_count(); i++) {
        let ts = sphere_intersect(i, o, d, EPS_T, best);
        if (ts >= 0.0) {
            best = ts;
            kind = 2;
            sidx = i;
        }
    }
    if (has_water()) {
        let wy = U.dims2.w;
        if (abs(d.y) > 1e-6) {
            let tw = (wy - o.y) / d.y;
            if (tw > EPS_T && tw < best) {
                best = tw;
                kind = 3;
            }
        }
    }
    return Hit(best, kind, sidx);
}

fn shade_nonwater(h: Hit, o: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    let p = o + d * h.t;
    if (h.kind == 1) {
        return shade_terrain(p, d, h.t);
    }
    if (h.kind == 2) {
        return shade_sphere(h.sidx, p, d, h.t);
    }
    return sky_radiance(d);
}

// Первичный луч + до 2 отражений воды (итеративно, без рекурсии).
fn trace_all(o0: vec3<f32>, d0: vec3<f32>) -> vec3<f32> {
    var o = o0;
    var d = d0;
    var acc_a = vec3<f32>(0.0);
    var acc_b = vec3<f32>(1.0);
    var depth = 0u;
    for (var step = 0; step < 3; step++) {
        let h = find_hit(o, d);
        if (h.kind != 3) {
            return acc_a + acc_b * shade_nonwater(h, o, d);
        }
        let p = o + d * h.t;
        let n = water_normal(p);
        let cosi = max(dot(-d, n), 0.0);
        let fres = 0.02 + 0.98 * pow(1.0 - cosi, 5.0);
        let rdir = reflect(d, n);
        let deep = vec3<f32>(0.004, 0.020, 0.032);
        let sd = max(dot(rdir, U.sun.xyz), 0.0);
        let glint = U.sun_color.rgb * ((pow(sd, 700.0) * 14.0 + pow(sd, 60.0) * 0.20) * U.sun.w);
        let base = deep * (1.0 - fres) + glint;
        let density = U.sky2.x;
        var tf = 0.0;
        var fc = vec3<f32>(0.0);
        if (density > 0.0) {
            tf = min(1.0 - exp(-density * h.t), 0.92);
            fc = sky_radiance(normalize(vec3<f32>(d.x, 0.035, d.z)));
        }
        let layer_a = base * (1.0 - tf) + fc * tf;
        let layer_b = fres * (1.0 - tf);
        acc_a = acc_a + acc_b * layer_a;
        acc_b = acc_b * layer_b;
        if (rdir.y <= 0.0) {
            return acc_a + acc_b * vec3<f32>(0.02, 0.05, 0.07);
        }
        if (depth >= 2u) {
            return acc_a + acc_b * sky_radiance(rdir);
        }
        o = p + vec3<f32>(0.0, 0.05, 0.0);
        d = rdir;
        depth = depth + 1u;
    }
    return acc_a;
}

// ───────────────────────────── тонмаппинг и точка входа ─────────────────────────────

fn aces(xin: f32) -> f32 {
    let x = max(xin, 0.0);
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

fn tonemap_u8(v: f32) -> u32 {
    let g = pow(aces(v), 1.0 / 2.2);
    return u32(clamp(g * 255.0 + 0.5, 0.0, 255.0));
}

fn camera_ray(u: f32, v: f32) -> vec3<f32> {
    let half_h = U.cam_right.w;
    let aspect = U.cam_fwd.w;
    let sx = (2.0 * u - 1.0) * half_h * aspect;
    let sy = (1.0 - 2.0 * v) * half_h;
    return normalize(U.cam_fwd.xyz + U.cam_right.xyz * sx + U.cam_up.xyz * sy);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = u32(U.frame.x);
    let h = u32(U.frame.y);
    let idx = gid.x;
    if (idx >= w * h) {
        return;
    }
    let x = idx % w;
    let y = idx / w;

    // debug_kinds: R = kind*80 без джиттера и шейдинга (диагностика геометрии)
    if (U.sky2.w > 0.5) {
        let u0 = (f32(x) + 0.5) / f32(w);
        let v0 = (f32(y) + 0.5) / f32(h);
        let dd = camera_ray(u0, v0);
        let hh = find_hit(U.cam_pos.xyz, dd);
        let k = u32(hh.kind);
        g_out[idx] = ((k * 80u) << 16u);
        return;
    }

    let spp = u32(U.frame.z);
    let seed = u32(U.frame.w);
    var col = vec3<f32>(0.0);
    for (var si = 0u; si < spp; si++) {
        let h1 = hash_u32((x * 0x9E3779B1u) ^ (y * 0x85EBCA77u) ^ (seed * 0xC2B2AE3Du) ^ (si * 0x27D4EB2Fu));
        let h2 = hash_u32(h1 ^ 0xA511E9B3u);
        let jx = f32(h1 >> 8u) * (1.0 / 16777216.0);
        let jy = f32(h2 >> 8u) * (1.0 / 16777216.0);
        let u = (f32(x) + jx) / f32(w);
        let v = (f32(y) + jy) / f32(h);
        let d = camera_ray(u, v);
        col = col + trace_all(U.cam_pos.xyz, d);
    }
    col = col * (1.0 / f32(spp)) * U.sky2.y;
    let r = tonemap_u8(col.x);
    let g = tonemap_u8(col.y);
    let b = tonemap_u8(col.z);
    g_out[idx] = (r << 16u) | (g << 8u) | b;
}
