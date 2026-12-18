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
    tmat0: vec4<f32>,     // snow_lo, snow_hi, rock_slope_lo, rock_slope_hi
    tmat1: vec4<f32>,     // rock_rel_lo, rock_rel_hi, 0, 0
    extra: vec4<f32>,     // light_count, env_w, env_h, has_env
    extra2: vec4<f32>,    // sun_soft_rad, 0, 0, 0
};

@group(0) @binding(0) var<storage, read> g_h: array<f32>;
@group(0) @binding(1) var<storage, read> g_bmax: array<f32>;
@group(0) @binding(2) var<storage, read> g_objs: array<vec4<f32>>;  // 3 vec4 на объект: [c,kind],[r|half],[sin,cos,mat_idx,0]
@group(0) @binding(3) var<uniform> U: Params;
@group(0) @binding(4) var<storage, read_write> g_out: array<u32>;
@group(0) @binding(5) var<storage, read> g_mats: array<vec4<f32>>;   // 4 vec4 на материал
@group(0) @binding(6) var<storage, read> g_lights: array<vec4<f32>>; // 4 vec4 на свет: [pos,radius],[color,intensity],[dir,kind],[angle,soft,0,0]
@group(0) @binding(7) var<storage, read> g_env: array<f32>;          // equirect RGB f32 сверху вниз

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

// ───────────────────────────── материалы и объекты (WP4) ─────────────────────────────

struct Mat {
    albedo: vec3<f32>,
    noise_scale: f32,
    noise_amt: f32,
    bump: f32,
    bump_scale: f32,
    spec: f32,
    gloss: f32,
    reflect: f32,
    opacity: f32,
    ior: f32,
    emission: vec3<f32>,
};

fn mat_at(idx: i32) -> Mat {
    let a = g_mats[idx * 4];
    let b = g_mats[idx * 4 + 1];
    let c = g_mats[idx * 4 + 2];
    let d = g_mats[idx * 4 + 3];
    return Mat(a.xyz, a.w, b.x, b.y, b.z, b.w, c.x, c.y, c.z, c.w, d.xyz);
}

fn mat_albedo(base: vec3<f32>, ns: f32, na: f32, p: vec3<f32>) -> vec3<f32> {
    if (ns <= 0.0 || na <= 0.0) {
        return base;
    }
    let nz = fbm2(p.x * ns, p.z * ns + p.y * (ns * 0.5), 4u, 77u, 2.0, 0.5);
    let f = 1.0 + na * (2.0 * nz - 1.0);
    return max(base * f, vec3<f32>(0.0));
}

fn bump_h(p: vec3<f32>, s: f32) -> f32 {
    return fbm2(p.x * s, p.z * s + p.y * (s * 0.5), 3u, 131u, 2.1, 0.55);
}

fn bump_n(p: vec3<f32>, n: vec3<f32>, bump: f32, s_in: f32) -> vec3<f32> {
    if (bump <= 1e-4) {
        return n;
    }
    let s = max(s_in, 1e-4);
    let e = 0.5 / s;
    let hx = bump_h(p + vec3<f32>(e, 0.0, 0.0), s) - bump_h(p - vec3<f32>(e, 0.0, 0.0), s);
    let hz = bump_h(p + vec3<f32>(0.0, 0.0, e), s) - bump_h(p - vec3<f32>(0.0, 0.0, e), s);
    let nn = normalize(vec3<f32>(n.x - bump * hx, n.y, n.z - bump * hz));
    if (nn.y < 0.05) {
        return normalize(vec3<f32>(nn.x, 0.05, nn.z));
    }
    return nn;
}

fn object_count() -> i32 {
    return i32(U.sky2.z);
}

struct ObjHit {
    ok: bool,
    t: f32,
    n: vec3<f32>,
};

fn obj_miss() -> ObjHit {
    return ObjHit(false, -1.0, vec3<f32>(0.0, 1.0, 0.0));
}

// Усечённый конус/цилиндр (CPU ≡ Object::hit, Shape::Cylinder): низ в c.y (r0), верх в c.y+h (r1).
fn cylinder_hit(c: vec3<f32>, dims: vec3<f32>, o: vec3<f32>, d: vec3<f32>, tmin: f32, tmax: f32) -> ObjHit {
    let r0 = dims.x;
    let r1 = dims.y;
    let h = dims.z;
    let ox = o.x - c.x;
    let oz = o.z - c.z;
    let oy = o.y - c.y;
    let dx = d.x;
    let dy = d.y;
    let dz = d.z;
    let k = (r1 - r0) / h;
    let rr = r0 + k * oy;
    let a = dx * dx + dz * dz - k * k * dy * dy;
    let b = 2.0 * (ox * dx + oz * dz - k * dy * rr);
    let cc = ox * ox + oz * oz - rr * rr;
    var bhit = false;
    var bt = 1e30;
    var bn = vec3<f32>(0.0, 1.0, 0.0);
    if (abs(a) > 1e-12) {
        let disc = b * b - 4.0 * a * cc;
        if (disc >= 0.0) {
            let sq = sqrt(disc);
            for (var s = 0; s < 2; s++) {
                var t = (-b - sq) / (2.0 * a);
                if (s == 1) {
                    t = (-b + sq) / (2.0 * a);
                }
                if (t > tmin && t < tmax) {
                    let y = oy + t * dy;
                    if (y >= 0.0 && y <= h) {
                        let x = ox + t * dx;
                        let z = oz + t * dz;
                        let ry = r0 + k * y;
                        let n = normalize(vec3<f32>(x, -k * ry, z));
                        if (!bhit || t < bt) {
                            bhit = true;
                            bt = t;
                            bn = n;
                        }
                    }
                }
            }
        }
    }
    if (abs(dy) > 1e-9) {
        for (var s = 0; s < 2; s++) {
            var yy = 0.0;
            var rad = r0;
            var ny = -1.0;
            if (s == 1) {
                yy = h;
                rad = r1;
                ny = 1.0;
            }
            if (rad > 1e-6) {
                let t = (yy - oy) / dy;
                if (t > tmin && t < tmax) {
                    let x = ox + t * dx;
                    let z = oz + t * dz;
                    if (x * x + z * z <= rad * rad && (!bhit || t < bt)) {
                        bhit = true;
                        bt = t;
                        bn = vec3<f32>(0.0, ny, 0.0);
                    }
                }
            }
        }
    }
    if (bhit) {
        return ObjHit(true, bt, bn);
    }
    return obj_miss();
}

fn object_hit(i: i32, o: vec3<f32>, d: vec3<f32>, tmin: f32, tmax: f32) -> ObjHit {
    let p0 = g_objs[i * 3];
    let p1 = g_objs[i * 3 + 1];
    let p2 = g_objs[i * 3 + 2];
    let c = p0.xyz;
    if (p0.w > 1.5) {
        // цилиндр/усечённый конус (WP7): p1.xyz = (r0, r1, h)
        return cylinder_hit(c, p1.xyz, o, d, tmin, tmax);
    }
    if (p0.w < 0.5) {
        // сфера: p1.x = r
        let r = p1.x;
        let oc = o - c;
        let b = dot(oc, d);
        let cc = dot(oc, oc) - r * r;
        let disc = b * b - cc;
        if (disc < 0.0) {
            return obj_miss();
        }
        let sq = sqrt(disc);
        let t1 = -b - sq;
        if (t1 > tmin && t1 < tmax) {
            return ObjHit(true, t1, normalize(o + d * t1 - c));
        }
        let t2 = -b + sq;
        if (t2 > tmin && t2 < tmax) {
            return ObjHit(true, t2, normalize(o + d * t2 - c));
        }
        return obj_miss();
    }
    // бокс: p1.xyz = полуразмеры, p2.x = sin(yaw), p2.y = cos(yaw)
    let sy = p2.x;
    let cy = p2.y;
    let rel = o - c;
    let lo = vec3<f32>(cy * rel.x - sy * rel.z, rel.y, sy * rel.x + cy * rel.z);
    let ld = vec3<f32>(cy * d.x - sy * d.z, d.y, sy * d.x + cy * d.z);
    var la = array<f32, 3>(lo.x, lo.y, lo.z);
    var da = array<f32, 3>(ld.x, ld.y, ld.z);
    var ha = array<f32, 3>(p1.x, p1.y, p1.z);
    var t_enter = -1e30;
    var t_exit = 1e30;
    var enter_axis = 0;
    var exit_axis = 0;
    for (var k = 0; k < 3; k++) {
        if (abs(da[k]) < 1e-9) {
            if (abs(la[k]) > ha[k]) {
                return obj_miss();
            }
        } else {
            let inv = 1.0 / da[k];
            var t1 = (-ha[k] - la[k]) * inv;
            var t2 = (ha[k] - la[k]) * inv;
            if (t1 > t2) {
                let tmp = t1;
                t1 = t2;
                t2 = tmp;
            }
            if (t1 > t_enter) {
                t_enter = t1;
                enter_axis = k;
            }
            if (t2 < t_exit) {
                t_exit = t2;
                exit_axis = k;
            }
        }
    }
    if (t_enter > t_exit) {
        return obj_miss();
    }
    var t_hit = -1.0;
    var axis = 0;
    var sgnv = 1.0;
    if (t_enter > tmin && t_enter < tmax) {
        axis = enter_axis;
        t_hit = t_enter;
        if (da[axis] >= 0.0) {
            sgnv = -1.0;
        }
    } else if (t_exit > tmin && t_exit < tmax && t_enter <= tmin) {
        axis = exit_axis;
        t_hit = t_exit;
        if (da[axis] < 0.0) {
            sgnv = -1.0;
        }
    } else {
        return obj_miss();
    }
    var ln = vec3<f32>(0.0, 0.0, 0.0);
    if (axis == 0) {
        ln.x = sgnv;
    } else if (axis == 1) {
        ln.y = sgnv;
    } else {
        ln.z = sgnv;
    }
    let nw = vec3<f32>(cy * ln.x + sy * ln.z, ln.y, -sy * ln.x + cy * ln.z);
    return ObjHit(true, t_hit, nw);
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

// ── HDRI/IBL (узел 26): equirect-карта окружения (CPU ≡ env.rs::sample) ──
fn env_texel(x: i32, y: i32, w: i32) -> vec3<f32> {
    let i = (y * w + x) * 3;
    return vec3<f32>(g_env[i], g_env[i + 1], g_env[i + 2]);
}

fn env_sample(d_in: vec3<f32>) -> vec3<f32> {
    let d = normalize(d_in);
    let w = i32(U.extra.y);
    let h = i32(U.extra.z);
    let u = clamp(atan2(d.z, d.x) / (2.0 * 3.14159265) + 0.5, 0.0, 1.0);
    let v = clamp(acos(clamp(d.y, -1.0, 1.0)) / 3.14159265, 0.0, 1.0);
    let fx = u * f32(w) - 0.5;
    let fy = v * f32(h) - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let ix0 = i32(x0);
    let iy0 = i32(y0);
    let xa = ((ix0 % w) + w) % w;
    let xb = ((ix0 + 1) % w + w) % w;
    let ya = clamp(iy0, 0, h - 1);
    let yb = clamp(iy0 + 1, 0, h - 1);
    let c00 = env_texel(xa, ya, w);
    let c10 = env_texel(xb, ya, w);
    let c01 = env_texel(xa, yb, w);
    let c11 = env_texel(xb, yb, w);
    let top = mix(c00, c10, tx);
    let bot = mix(c01, c11, tx);
    return max(mix(top, bot, ty), vec3<f32>(0.0));
}

/// Цвет окружения: env-карта или аналитическое небо (CPU ≡ render::bg).
fn bg(d: vec3<f32>) -> vec3<f32> {
    if (U.extra.w > 0.5) {
        return env_sample(d);
    }
    return sky_radiance(d);
}

/// Ambient: IBL-приближение env(n′)·ambient или полусфера (CPU ≡ render::ambient).
fn ambient(n: vec3<f32>) -> vec3<f32> {
    if (U.extra.w > 0.5) {
        return env_sample(normalize(vec3<f32>(n.x, max(n.y, 0.05), n.z))) * U.sun_color.w;
    }
    return hemisphere(n);
}

// Видимость солнца с учётом прозрачности: непрозрачное/рельеф → 0, стекло пропускает (1-opacity).
// max_t ограничивает дистанцию (для ламп — расстояние до источника). CPU ≡ sun_visibility.
fn sun_vis(o: vec3<f32>, d: vec3<f32>, max_t_in: f32) -> f32 {
    var vis = 1.0;
    var origin = o;
    var max_t = max_t_in;
    for (var k = 0; k < 4; k++) {
        if (max_t <= 0.05) {
            return vis;
        }
        let tt = terrain_intersect(origin, d, 0.05, max_t);
        var best = max_t;
        if (tt >= 0.0) {
            best = tt;
        }
        var idx = -1;
        for (var i = 0; i < object_count(); i++) {
            let oh = object_hit(i, origin, d, 0.05, best);
            if (oh.ok) {
                best = oh.t;
                idx = i;
            }
        }
        if (idx < 0) {
            if (tt >= 0.0) {
                return 0.0;
            }
            return vis;
        }
        let mi = i32(g_objs[idx * 3 + 2].z);
        let op = clamp(mat_at(mi).opacity, 0.0, 1.0);
        if (op >= 0.999) {
            return 0.0;
        }
        vis = vis * (1.0 - op);
        if (vis < 0.01) {
            return vis;
        }
        origin = origin + d * (best + 0.05);
        max_t = max_t - (best + 0.05);
    }
    return vis;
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


// ───────────────────────────── шейдинг поверхностей ─────────────────────────────

struct Surf {
    base: vec3<f32>,
    spec: vec3<f32>,
    refl: f32,
    rdir: vec3<f32>,
    n: vec3<f32>,
    opacity: f32,
    ior: f32,
};

struct Lit {
    base: vec3<f32>,
    spec: vec3<f32>,
};

struct LightD {
    pos: vec3<f32>,
    radius: f32,
    color: vec3<f32>,
    intensity: f32,
    dir: vec3<f32>,
    kind: f32,
    angle_deg: f32,
    soft_deg: f32,
}

fn light_at(i: i32) -> LightD {
    let b = i * 4;
    let a = g_lights[b];
    let c = g_lights[b + 1];
    let d = g_lights[b + 2];
    let e = g_lights[b + 3];
    return LightD(a.xyz, a.w, c.xyz, c.w, d.xyz, d.w, e.x, e.y);
}

// Освещение поверхности (CPU ≡ render::lit_surface): солнце (1 или 3 луча по диску при soft>0)
// и точечные/прожекторные источники. Все теневые лучи идут через ОДИН синтаксический вызов
// sun_vis в одном цикле — иначе naga размножает инлайн и компиляция шейдера растёт до минут.
fn lit_surface(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, albedo: vec3<f32>, spec: f32, gloss: f32, emission: vec3<f32>) -> Lit {
    let sun = U.sun.xyz;
    let ndl = max(dot(n, sun), 0.0);
    let soft = U.extra2.x;
    var n_sun = 0;
    if (ndl > 0.0) {
        if (soft > 1e-5) {
            n_sun = 3;
        } else {
            n_sun = 1;
        }
    }
    var up = vec3<f32>(1.0, 0.0, 0.0);
    if (abs(sun.y) < 0.95) {
        up = vec3<f32>(0.0, 1.0, 0.0);
    }
    let sun_u = normalize(cross(sun, up));
    let tsoft = tan(soft);
    let pw = clamp(gloss, 1.0, 512.0);
    let nl_ = i32(U.extra.x);
    let o = p + n * 0.05;
    var sun_acc = 0.0;
    var ldir = vec3<f32>(0.0);
    var lspec = vec3<f32>(0.0);
    let niter = n_sun + nl_;
    for (var it = 0; it < niter; it++) {
        var sd = sun;
        var smax = 1e5;
        var lit_on = true;
        if (it >= n_sun) {
            let l = light_at(it - n_sun);
            let vv = l.pos - p;
            let d2 = dot(vv, vv);
            let dist = sqrt(d2);
            let ld = vv / max(dist, 1e-6);
            let nl = max(dot(n, ld), 0.0);
            if (dist <= 1e-3 || nl <= 0.0) {
                lit_on = false;
            } else {
                var att = l.intensity / (1.0 + d2 / max(l.radius * l.radius, 1e-6));
                if (l.kind > 0.5) {
                    let cos_o = cos(radians(clamp(l.angle_deg, 0.0, 89.0)));
                    let cos_i = cos(radians(clamp(l.angle_deg - max(l.soft_deg, 0.0), 0.0, 89.0)));
                    att = att * sstep(cos_o, max(cos_i, cos_o + 1e-4), dot(-ld, l.dir));
                }
                if (att <= 1e-6) {
                    lit_on = false;
                }
            }
            sd = ld;
            smax = dist - 0.05;
        } else if (it > 0) {
            let sg = select(1.0, -1.0, it == 2);
            sd = normalize(sun + sun_u * (tsoft * sg));
        }
        var vis = 0.0;
        if (lit_on) {
            vis = sun_vis(o, sd, smax);
        }
        if (it < n_sun) {
            sun_acc = sun_acc + vis;
        } else if (vis > 0.0) {
            let l = light_at(it - n_sun);
            let vv = l.pos - p;
            let d2 = dot(vv, vv);
            let dist = sqrt(d2);
            let ld = vv / dist;
            let nl = max(dot(n, ld), 0.0);
            var att = l.intensity / (1.0 + d2 / max(l.radius * l.radius, 1e-6));
            if (l.kind > 0.5) {
                let cos_o = cos(radians(clamp(l.angle_deg, 0.0, 89.0)));
                let cos_i = cos(radians(clamp(l.angle_deg - max(l.soft_deg, 0.0), 0.0, 89.0)));
                att = att * sstep(cos_o, max(cos_i, cos_o + 1e-4), dot(-ld, l.dir));
            }
            ldir = ldir + l.color * (att * nl * vis);
            if (spec > 0.0) {
                let hl = normalize(ld + (-rd));
                lspec = lspec + l.color * (pow(max(dot(n, hl), 0.0), pw) * spec * 0.25 * att * vis);
            }
        }
    }
    var vis_sun = 0.0;
    if (n_sun > 0) {
        vis_sun = sun_acc * (1.0 / f32(n_sun));
    }
    let direct = U.sun_color.rgb * (U.sun.w * ndl * vis_sun);
    let amb = ambient(n);
    let hv = normalize(sun + (-rd));
    var sp = 0.0;
    if (spec > 0.0 && vis_sun > 0.0) {
        sp = pow(max(dot(n, hv), 0.0), pw) * spec * U.sun.w * 0.25;
    }
    return Lit(albedo * (direct + ldir + amb) + emission, U.sun_color.rgb * sp + lspec);
}

fn shade_terrain(p: vec3<f32>, rd: vec3<f32>) -> Surf {
    let n0 = normal_at(p.x, p.z);
    let slope = 1.0 - n0.y;
    let sea = water_y();
    let rel = clamp((p.y - sea) / 125.0, 0.0, 1.0);
    let mg = mat_at(0);
    let ms = mat_at(1);
    let mr = mat_at(2);
    let mn = mat_at(3);
    let sand_w = 1.0 - sstep(0.0, 0.10, rel);
    let rock_w = max(sstep(U.tmat0.z, U.tmat0.w, slope), sstep(U.tmat1.x, U.tmat1.y, rel));
    let snow_w = sstep(U.tmat0.x, U.tmat0.y, rel) * (1.0 - sstep(0.30, 0.55, slope));
    let k_r = 1.0 - rock_w;
    let k_n = 1.0 - snow_w;
    let w_g = (1.0 - sand_w) * k_r * k_n;
    let w_s = sand_w * k_r * k_n;
    let w_r = rock_w * k_n;
    let w_n = snow_w;
    var albedo = vec3<f32>(0.0);
    if (w_g > 0.004) {
        albedo = albedo + mat_albedo(mg.albedo, mg.noise_scale, mg.noise_amt, p) * w_g;
    }
    if (w_s > 0.004) {
        albedo = albedo + mat_albedo(ms.albedo, ms.noise_scale, ms.noise_amt, p) * w_s;
    }
    if (w_r > 0.004) {
        albedo = albedo + mat_albedo(mr.albedo, mr.noise_scale, mr.noise_amt, p) * w_r;
    }
    if (w_n > 0.004) {
        albedo = albedo + mat_albedo(mn.albedo, mn.noise_scale, mn.noise_amt, p) * w_n;
    }
    let grain = bump_h(p, 0.09);
    albedo = albedo * (0.86 + 0.28 * grain);
    let bump = mix(mix(mix(mg.bump, ms.bump, sand_w), mr.bump, rock_w), mn.bump, snow_w);
    let bscale = mix(mix(mix(mg.bump_scale, ms.bump_scale, sand_w), mr.bump_scale, rock_w), mn.bump_scale, snow_w);
    let spec = mix(mix(mix(mg.spec, ms.spec, sand_w), mr.spec, rock_w), mn.spec, snow_w);
    let gloss = mix(mix(mix(mg.gloss, ms.gloss, sand_w), mr.gloss, rock_w), mn.gloss, snow_w);
    let refl = mix(mix(mix(mg.reflect, ms.reflect, sand_w), mr.reflect, rock_w), mn.reflect, snow_w);
    let emis = mix(mix(mix(mg.emission, ms.emission, sand_w), mr.emission, rock_w), mn.emission, snow_w);
    let n = bump_n(p, n0, bump, bscale);
    let l = lit_surface(p, n, rd, albedo, spec, gloss, emis);
    return Surf(l.base, l.spec, refl, reflect(rd, n), n, 1.0, 1.5);
}

fn shade_object(i: i32, p: vec3<f32>, n_geom: vec3<f32>, rd: vec3<f32>) -> Surf {
    let m = mat_at(i32(g_objs[i * 3 + 2].z));
    let n = bump_n(p, n_geom, m.bump, m.bump_scale);
    let albedo = mat_albedo(m.albedo, m.noise_scale, m.noise_amt, p);
    let l = lit_surface(p, n, rd, albedo, m.spec, m.gloss, m.emission);
    return Surf(l.base, l.spec, m.reflect, reflect(rd, n), n, m.opacity, m.ior);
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
    kind: i32, // 0 небо, 1 рельеф, 2 сфера, 3 вода, 4 бокс
    sidx: i32,
    n: vec3<f32>,
};

fn find_hit(o: vec3<f32>, d: vec3<f32>) -> Hit {
    var best = INF;
    var kind = 0;
    var sidx = -1;
    var hn = vec3<f32>(0.0, 1.0, 0.0);
    let tt = terrain_intersect(o, d, EPS_T, 1e5);
    if (tt >= 0.0) {
        best = tt;
        kind = 1;
    }
    for (var i = 0; i < object_count(); i++) {
        let oh = object_hit(i, o, d, EPS_T, best);
        if (oh.ok) {
            best = oh.t;
            sidx = i;
            hn = oh.n;
            if (g_objs[i * 3].w < 0.5) {
                kind = 2;
            } else if (g_objs[i * 3].w < 1.5) {
                kind = 4;
            } else {
                kind = 5;
            }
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
    return Hit(best, kind, sidx, hn);
}

struct FogT {
    tf: f32,
    fc: vec3<f32>,
};

fn fog_terms(d: vec3<f32>, t: f32) -> FogT {
    let density = U.sky2.x;
    if (density <= 0.0) {
        return FogT(0.0, vec3<f32>(0.0));
    }
    let tf = min(1.0 - exp(-density * t), 0.92);
    let hd = normalize(vec3<f32>(d.x, 0.035, d.z));
    return FogT(tf, bg(hd));
}

// Первичный луч + отражения (вода по Френелю; материалы с reflect) — итеративно, без рекурсии.
// Композиция слоёв: итог = a + b·(дальнейший путь); каждый слой даёт (1-r)·direct·(1-tf)+fc·tf.
fn trace_all(o0: vec3<f32>, d0: vec3<f32>) -> vec3<f32> {
    var o = o0;
    var d = d0;
    var a = vec3<f32>(0.0);
    var b = 1.0;
    var depth = 0u;
    for (var step = 0; step < 5; step++) {
        let h = find_hit(o, d);
        if (h.kind == 0) {
            return a + b * bg(d);
        }
        let p = o + d * h.t;
        let ft = fog_terms(d, h.t);
        if (h.kind == 3) {
            // вода: Френель + отражение
            let n = water_normal(p);
            let cosi = max(dot(-d, n), 0.0);
            let fres = 0.02 + 0.98 * pow(1.0 - cosi, 5.0);
            let rdir = reflect(d, n);
            let deep = vec3<f32>(0.004, 0.020, 0.032);
            let sd = max(dot(rdir, U.sun.xyz), 0.0);
            let glint = U.sun_color.rgb * ((pow(sd, 700.0) * 14.0 + pow(sd, 60.0) * 0.20) * U.sun.w);
            let base = deep * (1.0 - fres) + glint;
            let layer_a = base * (1.0 - ft.tf) + ft.fc * ft.tf;
            let layer_b = fres * (1.0 - ft.tf);
            a = a + b * layer_a;
            b = b * layer_b;
            if (rdir.y <= 0.0) {
                return a + b * vec3<f32>(0.02, 0.05, 0.07);
            }
            if (depth >= 2u) {
                return a + b * bg(rdir);
            }
            o = p + vec3<f32>(0.0, 0.05, 0.0);
            d = rdir;
            depth = depth + 1u;
            continue;
        }
        // рельеф (1) или объект (2 сфера / 4 бокс)
        var sf: Surf;
        if (h.kind == 1) {
            sf = shade_terrain(p, d);
        } else {
            sf = shade_object(h.sidx, p, h.n, d);
        }
        // стекло: base·opacity + блик + Френель·небо + преломлённый фон·(1−op)(1−F)
        if (sf.opacity < 0.999 && depth < 3u) {
            let op = clamp(sf.opacity, 0.0, 1.0);
            let iorv = clamp(sf.ior, 1.0, 3.0);
            let entering = dot(d, sf.n) < 0.0;
            let nli = select(-sf.n, sf.n, entering);
            let eta = select(iorv, 1.0 / iorv, entering);
            var d2 = refract(d, nli, eta);
            if (length(d2) < 0.5) {
                d2 = reflect(d, nli);
            }
            let off = select(sf.n * 0.05, -sf.n * 0.05, entering);
            let cos_i = clamp(abs(dot(d, sf.n)), 0.0, 1.0);
            let f0 = ((iorv - 1.0) / (iorv + 1.0)) * ((iorv - 1.0) / (iorv + 1.0));
            let fres = f0 + (1.0 - f0) * pow(1.0 - cos_i, 5.0);
            let sky_r = bg(reflect(d, sf.n));
            let surf = sf.base * op + sf.spec + sky_r * (fres * (1.0 - op));
            let layer_a = surf * (1.0 - ft.tf) + ft.fc * ft.tf;
            a = a + b * layer_a;
            b = b * (1.0 - op) * (1.0 - fres) * (1.0 - ft.tf);
            o = p + off;
            d = normalize(d2);
            depth = depth + 1u;
            continue;
        }
        let direct = sf.base + sf.spec;
        var r_eff = 0.0;
        if (depth < 2u && sf.refl > 1e-3) {
            r_eff = clamp(sf.refl, 0.0, 1.0);
        }
        let layer_a = direct * (1.0 - r_eff) * (1.0 - ft.tf) + ft.fc * ft.tf;
        a = a + b * layer_a;
        b = b * r_eff * (1.0 - ft.tf);
        if (r_eff <= 1e-4) {
            return a;
        }
        o = p + sf.n * 0.05;
        d = sf.rdir;
        depth = depth + 1u;
    }
    return a + b * bg(d);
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
