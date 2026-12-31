use std::f32::consts::{PI, TAU};

use crate::engine::{GeodeRecipe, SeedRng, NUM_SPIRE_BANDS};

pub const CHASSIS_W: usize = 860;
pub const CHASSIS_H: usize = 540;

pub const STAGE_X: usize = 28;
pub const STAGE_Y: usize = 60;
pub const STAGE_W: usize = 804;
pub const STAGE_H: usize = 376;

#[derive(Clone, Copy, Debug)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

impl Vec3 {
    #[inline]
    const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    #[inline]
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    #[inline]
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    #[inline]
    fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    #[inline]
    fn len_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    fn len(self) -> f32 {
        self.len_sq().sqrt()
    }

    #[inline]
    fn norm(self) -> Self {
        let l = self.len();
        if l > 1e-7 {
            self.mul(1.0 / l)
        } else {
            Self::new(0.0, 1.0, 0.0)
        }
    }

    #[inline]
    fn reflect(self, n: Self) -> Self {
        self.sub(n.mul(2.0 * self.dot(n)))
    }

    #[inline]
    fn refract(self, n: Self, eta: f32) -> Self {
        let cosi = (-self.dot(n)).clamp(-1.0, 1.0);
        let k = 1.0 - eta * eta * (1.0 - cosi * cosi);
        if k < 0.0 {
            self.reflect(n)
        } else {
            self.mul(eta).add(n.mul(eta * cosi - k.sqrt())).norm()
        }
    }
}

#[inline]
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp01((x - edge0) / (edge1 - edge0));
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

#[inline]
fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add((z as u32).wrapping_mul(2_147_483_647))
        .wrapping_add(seed.wrapping_mul(1_274_126_177));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn hash2(x: i32, y: i32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn value_noise3(p: Vec3, seed: u32) -> f32 {
    let ix = p.x.floor() as i32;
    let iy = p.y.floor() as i32;
    let iz = p.z.floor() as i32;
    let fx = p.x - ix as f32;
    let fy = p.y - iy as f32;
    let fz = p.z - iz as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let uz = fz * fz * (3.0 - 2.0 * fz);

    let c000 = hash3(ix, iy, iz, seed);
    let c100 = hash3(ix + 1, iy, iz, seed);
    let c010 = hash3(ix, iy + 1, iz, seed);
    let c110 = hash3(ix + 1, iy + 1, iz, seed);
    let c001 = hash3(ix, iy, iz + 1, seed);
    let c101 = hash3(ix + 1, iy, iz + 1, seed);
    let c011 = hash3(ix, iy + 1, iz + 1, seed);
    let c111 = hash3(ix + 1, iy + 1, iz + 1, seed);

    let x00 = lerp(c000, c100, ux);
    let x10 = lerp(c010, c110, ux);
    let x01 = lerp(c001, c101, ux);
    let x11 = lerp(c011, c111, ux);
    let y0 = lerp(x00, x10, uy);
    let y1 = lerp(x01, x11, uy);
    lerp(y0, y1, uz)
}

/// Multi-scale warped ridged basalt displacement for crisp craggy volcanic stone geometry.
fn rock_fracture_height(p: Vec3, seed: u32) -> (f32, f32) {
    let wx = value_noise3(p.mul(1.20), seed.wrapping_add(11)) - 0.5;
    let wy = value_noise3(p.mul(1.20), seed.wrapping_add(53)) - 0.5;
    let wz = value_noise3(p.mul(1.20), seed.wrapping_add(97)) - 0.5;
    let wp = Vec3::new(p.x + wx * 0.62, p.y + wy * 0.52, p.z + wz * 0.62);

    // Sharp chiseled volcanic rock ridges & fractured cleavage ledges
    let n1 = value_noise3(wp.mul(1.75), seed);
    let r1 = 1.0 - (n1 * 2.0 - 1.0).abs();

    let n2 = value_noise3(wp.mul(3.95), seed.wrapping_add(137));
    let r2 = 1.0 - (n2 * 2.0 - 1.0).abs();

    let n3 = value_noise3(p.mul(9.2), seed.wrapping_add(419));
    let r3 = 1.0 - (n3 * 2.0 - 1.0).abs();

    // Sharpen ridges via cubic power so basalt stone reads craggy & angular instead of clay-like
    let height = r1 * r1 * 0.52 + r2 * r2 * 0.30 + r3 * 0.14 + (n3 - 0.5) * 0.10;
    let crevice = clamp01(0.24 + 0.46 * (r1 * r1) + 0.30 * r2);
    (height, crevice)
}

/// High-frequency dry volcanic basalt micro-bump height (evaluated ONLY at surface hit points!).
#[inline]
fn rock_micro_bump(p: Vec3, seed: u32) -> f32 {
    let a = value_noise3(p.mul(15.5), seed.wrapping_add(701));
    let ra = 1.0 - (a * 2.0 - 1.0).abs();
    let b = value_noise3(p.mul(34.0), seed.wrapping_add(919));
    let c = value_noise3(p.mul(68.0), seed.wrapping_add(1213));
    ra * ra * 0.58 + (b - 0.5) * 0.32 + (c - 0.5) * 0.18
}

/// Analytical central-difference micro-normal perturbation so basalt looks genuinely dry,
/// pitted, mineral-gritty, and photorealistic instead of smooth plasticine!
fn perturb_basalt_normal(p: Vec3, n: Vec3, seed: u32, strength: f32) -> Vec3 {
    let e = 0.0045;
    let h0 = rock_micro_bump(p, seed);
    let hx = rock_micro_bump(p.add(Vec3::new(e, 0.0, 0.0)), seed) - h0;
    let hy = rock_micro_bump(p.add(Vec3::new(0.0, e, 0.0)), seed) - h0;
    let hz = rock_micro_bump(p.add(Vec3::new(0.0, 0.0, e)), seed) - h0;
    let grad = Vec3::new(hx / e, hy / e, hz / e);
    // Project gradient onto surface tangent plane
    let tangent_grad = grad.sub(n.mul(grad.dot(n)));
    n.sub(tangent_grad.mul(strength)).norm()
}

/// Internal crystalline fracture-veil & phantom-plane density inside real quartz/amethyst!
/// Creates crisp diagonal glassy fissures, milky mineral clouds near roots, and sparkling inclusions.
#[inline]
fn crystal_internal_veil(p: Vec3, seed: u32) -> (f32, f32) {
    // Diagonal cleavage shear coordinates
    let q = Vec3::new(
        p.x * 5.8 + p.y * 2.4,
        p.y * 4.6 - p.z * 3.1,
        p.z * 5.8 + p.x * 2.1,
    );
    let w = value_noise3(q.mul(0.85), seed.wrapping_add(313)) - 0.5;
    let q2 = q.add(Vec3::new(w * 1.4, -w * 1.1, w * 1.2));

    // Sharp glassy fracture sheets (very thin high-contrast bright veins!)
    let n_sheet = value_noise3(q2.mul(1.75), seed.wrapping_add(521));
    let ridge = 1.0 - (n_sheet * 2.0 - 1.0).abs();
    let sharp_fracture = ridge.powf(11.0);

    // Subtle secondary milky mineral phantom haze
    let n_haze = value_noise3(q2.mul(2.8), seed.wrapping_add(811));
    let haze_ridge = (1.0 - (n_haze * 2.0 - 1.0).abs()).powf(4.0);

    (sharp_fracture, haze_ridge)
}

fn rock_fbm(p: Vec3, seed: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 0.5f32;
    let mut freq = 1.0f32;
    for oct in 0..3u32 {
        sum += value_noise3(p.mul(freq), seed.wrapping_add(oct * 131 + 31)) * amp;
        freq *= 2.15;
        amp *= 0.5;
    }
    sum
}

#[derive(Clone, Copy, Debug)]
struct Plane {
    n: Vec3,
    d: f32,
}

/// True 3D convex hexagonal crystal prism with 6-sided pyramidal termination (13 planes).
#[derive(Clone, Debug)]
struct HexCrystal {
    planes: [Plane; 13],
    bound_center: Vec3,
    bound_radius: f32,
    base: Vec3,
    axis: Vec3,
    length: f32,
    band_idx: usize,
    hue_shift: f32,
    clarity: f32,
    is_hero: bool,
    is_drusy_white: bool,
    veil_seed: u32,
}

impl HexCrystal {
    #[allow(clippy::too_many_arguments)]
    fn build(
        base: Vec3,
        dir: Vec3,
        length: f32,
        radius: f32,
        tip_ratio: f32,
        twist: f32,
        asymmetry: [f32; 6],
        band_idx: usize,
        hue_shift: f32,
        clarity: f32,
        is_hero: bool,
        is_drusy_white: bool,
        veil_seed: u32,
    ) -> Self {
        let up = dir.norm();
        let ref_v = if up.y.abs() < 0.92 {
            Vec3::new(0.0, 1.0, 0.0)
        } else {
            Vec3::new(1.0, 0.0, 0.0)
        };
        let right = up.cross(ref_v).norm();
        let fwd = right.cross(up).norm();

        let tip_h = (length * tip_ratio).max(0.042);

        let mut planes = [Plane {
            n: Vec3::new(0.0, 1.0, 0.0),
            d: 0.0,
        }; 13];

        for i in 0..6 {
            let ang = twist + (i as f32) * (TAU / 6.0);
            let radial = right.mul(ang.cos()).add(fwd.mul(ang.sin()));
            let n = radial.add(up.mul(0.045)).norm();
            let r_i = radius * asymmetry[i];
            let pt = base.add(radial.mul(r_i));
            planes[i] = Plane { n, d: n.dot(pt) };
        }

        let apex = base.add(up.mul(length));
        for i in 0..6 {
            let ang = twist + (i as f32) * (TAU / 6.0);
            let radial = right.mul(ang.cos()).add(fwd.mul(ang.sin()));
            let r_i = radius * asymmetry[i];
            let n = radial.mul(tip_h).add(up.mul(r_i)).norm();
            let offset = if i % 2 == 0 { 0.0 } else { -0.014 * radius };
            let pt = apex.add(up.mul(offset));
            planes[6 + i] = Plane { n, d: n.dot(pt) };
        }

        let n_base = up.mul(-1.0);
        planes[12] = Plane {
            n: n_base,
            d: n_base.dot(base),
        };

        let bound_center = base.add(up.mul(length * 0.50));
        let bound_radius = (length * 0.54).hypot(radius * 1.38);

        Self {
            planes,
            bound_center,
            bound_radius,
            base,
            axis: up,
            length,
            band_idx,
            hue_shift,
            clarity,
            is_hero,
            is_drusy_white,
            veil_seed,
        }
    }

    #[inline]
    fn intersect(&self, ro: Vec3, rd: Vec3) -> Option<CrystalHit> {
        let oc = ro.sub(self.bound_center);
        let b = oc.dot(rd);
        let c = oc.len_sq() - self.bound_radius * self.bound_radius;
        if c > 0.0 && b > 0.0 {
            return None;
        }
        let disc = b * b - c;
        if disc < 0.0 {
            return None;
        }

        let mut t_near = -1e9f32;
        let mut t_far = 1e9f32;
        let mut near_idx = 0usize;
        let mut far_idx = 0usize;

        for (i, pl) in self.planes.iter().enumerate() {
            let denom = pl.n.dot(rd);
            let numer = pl.d - pl.n.dot(ro);
            if denom.abs() < 1e-7 {
                if numer < 0.0 {
                    return None;
                }
            } else {
                let t = numer / denom;
                if denom < 0.0 {
                    if t > t_near {
                        t_near = t;
                        near_idx = i;
                    }
                } else if t < t_far {
                    t_far = t;
                    far_idx = i;
                }
                if t_near > t_far {
                    return None;
                }
            }
        }

        if t_far <= 0.001 || t_near < 0.001 {
            return None;
        }

        let hit_p = ro.add(rd.mul(t_near));
        let mut min_edge_dist = 1e9f32;
        for (i, pl) in self.planes.iter().enumerate() {
            if i == near_idx {
                continue;
            }
            let dist = (pl.d - pl.n.dot(hit_p)).max(0.0);
            if dist < min_edge_dist {
                min_edge_dist = dist;
            }
        }

        let height_frac = clamp01(hit_p.sub(self.base).dot(self.axis) / self.length.max(0.05));

        Some(CrystalHit {
            t_near,
            t_far,
            n_front: self.planes[near_idx].n,
            n_back: self.planes[far_idx].n,
            edge_dist: min_edge_dist,
            height_frac,
            is_tip_face: (6..12).contains(&near_idx),
        })
    }
}

#[derive(Clone, Copy)]
struct CrystalHit {
    t_near: f32,
    t_far: f32,
    n_front: Vec3,
    n_back: Vec3,
    edge_dist: f32,
    height_frac: f32,
    is_tip_face: bool,
}

/// Thin-shelled volcanic grey basalt rock bowl cradling the rainbow crystal cluster.
#[derive(Clone, Copy)]
struct RockBowl {
    noise_seed: u32,
    rx: f32,
    ry: f32,
    rz: f32,
    center: Vec3,
    cut_tilt_z: f32,
    cut_base_y: f32,
    shell_thick: f32,
}

impl RockBowl {
    fn from_seed(seed: u64) -> Self {
        let mut rng = SeedRng::new(seed ^ 0x55AA_33CC_11EE_7722);
        Self {
            noise_seed: (rng.next_u64() as u32) | 1,
            rx: rng.range(1.13, 1.20),
            ry: rng.range(0.66, 0.72),
            rz: rng.range(0.86, 0.94),
            center: Vec3::new(0.0, -0.36, 0.0),
            cut_tilt_z: rng.range(-0.23, -0.17),
            cut_base_y: rng.range(-0.14, -0.09),
            // Crisp, realistic thin geode rock shell!
            shell_thick: rng.range(0.072, 0.096),
        }
    }

    #[inline]
    fn crack_height(&self, x: f32, z: f32) -> f32 {
        let angle = z.atan2(x);
        let jag = 0.046 * (angle * 3.0 + 0.5).sin()
            + 0.028 * (angle * 6.0 - 1.2).cos()
            + 0.014 * (angle * 11.0 + 2.1).sin();
        let side_cradle = (x * x) * 0.052;
        self.cut_base_y + self.cut_tilt_z * z + side_cradle + jag
    }

    #[inline]
    fn eval(&self, p: Vec3) -> (f32, f32, f32, f32) {
        let q = p.sub(self.center);
        let flat_bottom = (-0.96) - p.y;

        let ell_norm = Vec3::new(q.x / self.rx, q.y / self.ry, q.z / self.rz);
        let r_ell = ell_norm.len();
        let (frac_h, crease) = rock_fracture_height(p.mul(2.15), self.noise_seed);
        let disp = (frac_h - 0.34) * 0.125;
        let d_outer = ((r_ell - 1.0) * 0.72 - disp).max(flat_bottom);

        // Wide hollow interior cavity hugged tightly by the thin basalt + agate rind
        let inner_rx = self.rx - self.shell_thick;
        let inner_ry = self.ry - self.shell_thick * 0.85;
        let inner_rz = self.rz - self.shell_thick;
        let inner_q = Vec3::new(q.x / inner_rx, (q.y - 0.05) / inner_ry, q.z / inner_rz);
        let d_cavity = (inner_q.len() - 1.0) * 0.66 - (frac_h - 0.34) * 0.024;

        let cut_y = self.crack_height(p.x, p.z) + (frac_h - 0.35) * 0.036;
        let d_cut = p.y - cut_y;

        let d_shell = d_outer.max(-d_cavity);
        let d = d_shell.max(d_cut);

        let rim_prox = clamp01(1.0 - d_cut.abs() / 0.044);
        let radial_band = clamp01(d_cavity / (self.shell_thick * 0.90));
        (d, rim_prox, radial_band, crease)
    }

    fn normal(&self, p: Vec3) -> Vec3 {
        let e = 0.0045;
        let dx = self.eval(p.add(Vec3::new(e, 0.0, 0.0))).0
            - self.eval(p.sub(Vec3::new(e, 0.0, 0.0))).0;
        let dy = self.eval(p.add(Vec3::new(0.0, e, 0.0))).0
            - self.eval(p.sub(Vec3::new(0.0, e, 0.0))).0;
        let dz = self.eval(p.add(Vec3::new(0.0, 0.0, e))).0
            - self.eval(p.sub(Vec3::new(0.0, 0.0, e))).0;
        Vec3::new(dx, dy, dz).norm()
    }

    fn raymarch(&self, ro: Vec3, rd: Vec3, t_max: f32) -> Option<(f32, Vec3, f32, f32, f32)> {
        let oc = ro.sub(self.center);
        let b = oc.dot(rd);
        let br = 1.48f32;
        let c = oc.len_sq() - br * br;
        if c > 0.0 && b > 0.0 {
            return None;
        }
        let disc = b * b - c;
        if disc < 0.0 {
            return None;
        }
        let sq = disc.sqrt();
        let mut t = (-b - sq).max(0.05);
        let t_end = (-b + sq).min(t_max);

        for _ in 0..34 {
            if t > t_end {
                return None;
            }
            let p = ro.add(rd.mul(t));
            let (d, rim_prox, radial_band, crease) = self.eval(p);
            if d < 0.0030 {
                let n = self.normal(p);
                return Some((t, n, rim_prox, radial_band, crease));
            }
            t += d * 0.78;
        }
        None
    }
}

/// Generate a museum-grade mineral crystal cluster:
/// Hero central spires + dense faceted flanking crystals + sparkling frosted white drusy
/// quartz collar hugging the thin agate rind (sealing the transition organically!).
fn build_crystal_cluster(recipe: &GeodeRecipe, bowl: &RockBowl) -> Vec<HexCrystal> {
    let mut rng = SeedRng::new(recipe.seed ^ 0xC0FF_EE42_9182_7364);
    let mut crystals = Vec::with_capacity(78);

    // 1. Dominant sculptural hero prism (slightly tilted museum focal point)
    let main_lean = if rng.next_f32() < 0.5 { 1.0 } else { -1.0 };
    let hero_dir = Vec3::new(main_lean * rng.range(0.18, 0.34), 1.0, rng.range(0.06, 0.20)).norm();
    let mut asym0 = [1.0f32; 6];
    for a in &mut asym0 {
        *a = rng.range(0.84, 1.16);
    }
    crystals.push(HexCrystal::build(
        Vec3::new(-main_lean * 0.05, -0.52, -0.02),
        hero_dir,
        rng.range(1.14, 1.28),
        rng.range(0.175, 0.215),
        rng.range(0.24, 0.31),
        rng.range(0.0, TAU),
        asym0,
        0,
        0.0,
        rng.range(0.82, 1.0),
        true,
        false,
        (rng.next_u64() as u32) | 1,
    ));

    // 2. Secondary hero spires fanning organically around the main crystal (6 crystals)
    let sec_count = 6usize;
    for i in 0..sec_count {
        let frac = (i as f32 / (sec_count - 1) as f32) * 2.0 - 1.0;
        let bx = frac * rng.range(0.30, 0.54) + rng.range(-0.07, 0.07);
        let bz = rng.range(-0.26, 0.24);
        let by = -0.48 + rng.range(-0.06, 0.05);

        let dir = Vec3::new(
            bx * rng.range(0.55, 1.05) + rng.range(-0.18, 0.18),
            rng.range(0.75, 1.05),
            bz * rng.range(0.45, 0.85) + rng.range(-0.10, 0.18),
        )
        .norm();

        let length = rng.range(0.64, 0.96) - frac.abs() * 0.10;
        let radius = rng.range(0.115, 0.165);
        let tip_ratio = rng.range(0.24, 0.36);
        let twist = rng.range(0.0, TAU);
        let mut asym = [1.0f32; 6];
        for a in &mut asym {
            *a = rng.range(0.80, 1.18);
        }

        crystals.push(HexCrystal::build(
            Vec3::new(bx, by, bz),
            dir,
            length,
            radius,
            tip_ratio,
            twist,
            asym,
            (i + 1) % NUM_SPIRE_BANDS,
            rng.range(-0.13, 0.13),
            rng.range(0.70, 0.95),
            true,
            false,
            (rng.next_u64() as u32) | 1,
        ));
    }

    // 3. Mid-tier sharp prismatic crystal points filling the open cavity densely (18 crystals)
    let mid_count = 18usize;
    for i in 0..mid_count {
        let ang = (i as f32 / mid_count as f32) * TAU + rng.range(-0.20, 0.20);
        let r_ring = rng.range(0.26, 0.78);
        let bx = ang.cos() * r_ring * 1.10;
        let bz = ang.sin() * r_ring * 0.74;
        let by = -0.44 + rng.range(-0.08, 0.06) + (-bz * 0.08);

        let dir = Vec3::new(
            bx * rng.range(0.55, 1.18) + rng.range(-0.18, 0.18),
            rng.range(0.72, 1.10),
            bz * rng.range(0.45, 0.90) + rng.range(-0.12, 0.18),
        )
        .norm();

        let length = rng.range(0.40, 0.72);
        let radius = rng.range(0.066, 0.118);
        let tip_ratio = rng.range(0.26, 0.40);
        let twist = rng.range(0.0, TAU);
        let mut asym = [1.0f32; 6];
        for a in &mut asym {
            *a = rng.range(0.78, 1.20);
        }

        crystals.push(HexCrystal::build(
            Vec3::new(bx, by, bz),
            dir,
            length,
            radius,
            tip_ratio,
            twist,
            asym,
            (i + 2) % NUM_SPIRE_BANDS,
            rng.range(-0.20, 0.20),
            rng.range(0.55, 0.88),
            false,
            false,
            (rng.next_u64() as u32) | 1,
        ));
    }

    // 4. Inner-cavity small gem teeth filling between larger spires (20 crystals)
    let inner_count = 20usize;
    for i in 0..inner_count {
        let ang = (i as f32 / inner_count as f32) * TAU + rng.range(-0.16, 0.16);
        let rx = (bowl.rx - bowl.shell_thick * 1.45) * rng.range(0.52, 0.86);
        let rz = (bowl.rz - bowl.shell_thick * 1.45) * rng.range(0.50, 0.84);
        let bx = ang.cos() * rx;
        let bz = ang.sin() * rz;
        let rim_y = bowl.crack_height(bx, bz);
        let by = rim_y - rng.range(0.22, 0.34);

        let dir = Vec3::new(
            -bx * rng.range(0.08, 0.35) + rng.range(-0.20, 0.20),
            rng.range(0.78, 1.15),
            -bz * rng.range(0.08, 0.32) + rng.range(-0.16, 0.16),
        )
        .norm();

        let length = rng.range(0.26, 0.44);
        let radius = rng.range(0.048, 0.082);
        let tip_ratio = rng.range(0.30, 0.44);
        let twist = rng.range(0.0, TAU);
        let mut asym = [1.0f32; 6];
        for a in &mut asym {
            *a = rng.range(0.82, 1.18);
        }

        crystals.push(HexCrystal::build(
            Vec3::new(bx, by, bz),
            dir,
            length,
            radius,
            tip_ratio,
            twist,
            asym,
            i % NUM_SPIRE_BANDS,
            rng.range(-0.22, 0.22),
            rng.range(0.48, 0.82),
            false,
            false,
            (rng.next_u64() as u32) | 1,
        ));
    }

    // 5. Dense low-profile sparkling druzy micro-quartz collar lining the thin agate rim
    let drusy_count = 44usize;
    for i in 0..drusy_count {
        let ang = (i as f32 / drusy_count as f32) * TAU + rng.range(-0.06, 0.06);
        let rx = (bowl.rx - bowl.shell_thick * 1.12) * rng.range(0.86, 0.98);
        let rz = (bowl.rz - bowl.shell_thick * 1.12) * rng.range(0.84, 0.97);
        let bx = ang.cos() * rx;
        let bz = ang.sin() * rz;
        let rim_y = bowl.crack_height(bx, bz);
        let by = rim_y - rng.range(0.08, 0.13);

        let dir = Vec3::new(
            -bx * rng.range(0.24, 0.48) + rng.range(-0.22, 0.22),
            rng.range(0.75, 1.10),
            -bz * rng.range(0.22, 0.44) + rng.range(-0.18, 0.18),
        )
        .norm();

        let length = rng.range(0.085, 0.145);
        let radius = rng.range(0.036, 0.058);
        let tip_ratio = rng.range(0.42, 0.56);
        let twist = rng.range(0.0, TAU);
        let mut asym = [1.0f32; 6];
        for a in &mut asym {
            *a = rng.range(0.84, 1.16);
        }

        crystals.push(HexCrystal::build(
            Vec3::new(bx, by, bz),
            dir,
            length,
            radius,
            tip_ratio,
            twist,
            asym,
            i % NUM_SPIRE_BANDS,
            rng.range(-0.15, 0.15),
            0.38,
            false,
            true,
            (rng.next_u64() as u32) | 1,
        ));
    }

    crystals
}

#[inline]
fn hue_rotate_rgb(rgb: [f32; 3], angle_rad: f32) -> [f32; 3] {
    let cos_a = angle_rad.cos();
    let sin_a = angle_rad.sin();
    let k = 1.0 / 3.0;
    let sq = (1.0f32 / 3.0).sqrt();
    let r = rgb[0] * (cos_a + (1.0 - cos_a) * k)
        + rgb[1] * ((1.0 - cos_a) * k - sq * sin_a)
        + rgb[2] * ((1.0 - cos_a) * k + sq * sin_a);
    let g = rgb[0] * ((1.0 - cos_a) * k + sq * sin_a)
        + rgb[1] * (cos_a + (1.0 - cos_a) * k)
        + rgb[2] * ((1.0 - cos_a) * k - sq * sin_a);
    let b = rgb[0] * ((1.0 - cos_a) * k - sq * sin_a)
        + rgb[1] * ((1.0 - cos_a) * k + sq * sin_a)
        + rgb[2] * (cos_a + (1.0 - cos_a) * k);
    [r.max(0.0), g.max(0.0), b.max(0.0)]
}

/// Filmic saturation-preserving tone curve for jewel-rich gemstones + crisp white glass speculars.
#[inline]
fn filmic_tonemap_rgb(rgb: [f32; 3]) -> [u8; 3] {
    let lum = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]).max(1e-6);
    let mapped_lum = lum / (1.0 + lum * 0.65);
    let scale = mapped_lum / lum;
    let mut out = [0u8; 3];
    for k in 0..3 {
        let v_lum = rgb[k] * scale;
        let v_ch = rgb[k] / (1.0 + rgb[k] * 0.82);
        let c = clamp01(lerp(v_lum, v_ch, 0.36));
        let s = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        out[k] = (clamp01(s) * 255.0 + 0.5) as u8;
    }
    out
}

pub struct GeodeBake {
    pub seed: u64,
    pub width: usize,
    pub height: usize,
    base_rgb: Vec<[f32; 3]>,
    glow_rgb: Vec<[f32; 3]>,
    band_id: Vec<u8>,
    hit_mask: Vec<u8>,
    caustic_rgb: [f32; 3],
}

impl GeodeBake {
    pub fn generate(recipe: &GeodeRecipe) -> Self {
        let w = STAGE_W;
        let h = STAGE_H;
        let n_px = w * h;
        let mut base_rgb = vec![[0.0f32; 3]; n_px];
        let mut glow_rgb = vec![[0.0f32; 3]; n_px];
        let mut band_id = vec![255u8; n_px];
        let mut hit_mask = vec![0u8; n_px];

        let bowl = RockBowl::from_seed(recipe.seed);
        let crystals = build_crystal_cluster(recipe, &bowl);
        let palette = recipe.gem.palette();

        let cam_pos = Vec3::new(0.0, 0.36, 3.60);
        let target = Vec3::new(0.0, -0.18, 0.0);
        let cam_fwd = target.sub(cam_pos).norm();
        let cam_right = cam_fwd.cross(Vec3::new(0.0, 1.0, 0.0)).norm();
        let cam_up = cam_right.cross(cam_fwd).norm();
        let fov_scale = 0.415f32;
        let aspect = w as f32 / h as f32;

        // Crisp macro studio lighting: overhead gallery softbox + crisp left key + cool right rim
        let light_top = Vec3::new(0.12, 0.95, 0.30).norm();
        let light_key = Vec3::new(-0.74, 0.50, 0.45).norm();
        let light_rim = Vec3::new(0.80, 0.34, -0.49).norm();

        let floor_y_frac = 0.725f32;
        let side_wall_w = 0.095f32;

        let scene_center = Vec3::new(0.0, -0.12, 0.0);
        let scene_rad_sq = 1.62f32 * 1.62f32;

        let trace_ray = |rd: Vec3, bg: ([f32; 3], [f32; 3])| -> ([f32; 3], [f32; 3], u8, u8) {
            let mut best_c_t = 1e9f32;
            let mut best_c_idx = usize::MAX;
            let mut best_c_hit: Option<CrystalHit> = None;

            for (ci, crys) in crystals.iter().enumerate() {
                if let Some(hit) = crys.intersect(cam_pos, rd) {
                    if hit.t_near < best_c_t {
                        best_c_t = hit.t_near;
                        best_c_idx = ci;
                        best_c_hit = Some(hit);
                    }
                }
            }

            let rock_hit = bowl.raymarch(cam_pos, rd, best_c_t.min(8.0));

            if let Some((t_r, n_r, rim_prox, radial_band, crease)) = rock_hit {
                if t_r < best_c_t {
                    let hit_p = cam_pos.add(rd.mul(t_r));
                    let (col, glw) = shade_basalt_rock(
                        hit_p,
                        n_r,
                        rd,
                        rim_prox,
                        radial_band,
                        crease,
                        bowl.noise_seed,
                        light_top,
                        light_key,
                        light_rim,
                        palette.core_glow,
                    );
                    return (col, glw, 2, 255);
                }
            }

            if let Some(ch) = best_c_hit {
                let crys = &crystals[best_c_idx];
                let hit_p = cam_pos.add(rd.mul(ch.t_near));

                // Trace real secondary refracted ray through the glassy prism to see overlapping
                // crystal facets & internal refracted depth behind the front spire!
                let rd_in = rd.refract(ch.n_front, 1.0 / 1.54);
                let exit_p = hit_p.add(rd_in.mul((ch.t_far - ch.t_near).clamp(0.02, 0.9)));
                let rd_exit = rd_in.refract(ch.n_back.mul(-1.0), 1.54);

                let mut refracted_bg = [0.025, 0.025, 0.030];
                let mut bg_t = 1e9f32;
                let mut bg_crystal_hit = false;
                for (ci2, crys2) in crystals.iter().enumerate() {
                    if ci2 == best_c_idx {
                        continue;
                    }
                    if let Some(h2) = crys2.intersect(exit_p, rd_exit) {
                        if h2.t_near < bg_t {
                            bg_t = h2.t_near;
                            bg_crystal_hit = true;
                            // Quick optical shading of the refracted rear crystal facet!
                            let n2 = h2.n_front;
                            let rear_lit = (0.14
                                + 0.65 * n2.dot(light_top).max(0.0)
                                + 0.55 * n2.dot(light_key).max(0.0))
                                * lerp(0.45, 1.0, h2.height_frac);
                            let rear_edge = smoothstep(0.010, 0.001, h2.edge_dist) * 0.65;
                            let t2 = if crys2.is_drusy_white {
                                [0.78, 0.80, 0.84]
                            } else {
                                hue_rotate_rgb(palette.body_tint, crys2.hue_shift * 0.45)
                            };
                            refracted_bg = [
                                t2[0] * rear_lit + rear_edge * palette.tip_highlight[0],
                                t2[1] * rear_lit + rear_edge * palette.tip_highlight[1],
                                t2[2] * rear_lit + rear_edge * palette.tip_highlight[2],
                            ];
                        }
                    }
                }
                if !bg_crystal_hit {
                    // If refracted ray exits into open studio background behind top spires, catch soft gallery light
                    let studio_up = smoothstep(-0.35, 0.85, rd_exit.y);
                    let l = lerp(0.03, 0.22, studio_up);
                    refracted_bg = [l, l, l * 1.04];
                }

                let (col, glw) = shade_crystal_spire(
                    hit_p,
                    rd,
                    rd_in,
                    ch,
                    crys,
                    refracted_bg,
                    bg_crystal_hit,
                    &palette,
                    light_top,
                    light_key,
                    light_rim,
                );
                return (col, glw, 1, crys.band_idx as u8);
            }

            (bg.0, bg.1, 0, 255)
        };

        // Multithreaded scanline bake across CPU cores (~120-160ms total!)
        let num_threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 8))
            .unwrap_or(4);
        let rows_per_chunk = h.div_ceil(num_threads);

        let base_chunks = base_rgb.chunks_mut(rows_per_chunk * w);
        let glow_chunks = glow_rgb.chunks_mut(rows_per_chunk * w);
        let band_chunks = band_id.chunks_mut(rows_per_chunk * w);
        let mask_chunks = hit_mask.chunks_mut(rows_per_chunk * w);

        std::thread::scope(|scope| {
            let trace_ref = &trace_ray;
            for (chunk_idx, (((b_slice, g_slice), bid_slice), m_slice)) in base_chunks
                .zip(glow_chunks)
                .zip(band_chunks)
                .zip(mask_chunks)
                .enumerate()
            {
                let y_start = chunk_idx * rows_per_chunk;
                let chunk_rows = b_slice.len() / w;
                scope.spawn(move || {
                    for local_y in 0..chunk_rows {
                        let py = y_start + local_y;
                        let v_screen = py as f32 / (h - 1) as f32;
                        for px in 0..w {
                            let u_screen = px as f32 / (w - 1) as f32;
                            let idx = local_y * w + px;

                            let bg = render_chamber_backdrop(
                                u_screen,
                                v_screen,
                                px as i32,
                                py as i32,
                                floor_y_frac,
                                side_wall_w,
                                palette.caustic_rgb,
                            );

                            let sx0 =
                                (((px as f32 + 0.5) / w as f32) * 2.0 - 1.0) * aspect * fov_scale;
                            let sy0 = (1.0 - ((py as f32 + 0.5) / h as f32) * 2.0) * fov_scale;
                            let rd0 = cam_fwd
                                .add(cam_right.mul(sx0))
                                .add(cam_up.mul(sy0))
                                .norm();

                            let oc = cam_pos.sub(scene_center);
                            let b_s = oc.dot(rd0);
                            let c_s = oc.len_sq() - scene_rad_sq;
                            if b_s * b_s - c_s < 0.0 {
                                b_slice[idx] = bg.0;
                                g_slice[idx] = bg.1;
                                continue;
                            }

                            let (c0, g0, m0, b0) = trace_ref(rd0, bg);
                            if m0 == 0 {
                                let mut edge_hit = false;
                                let mut acc_c = c0;
                                let mut acc_g = g0;
                                let mut c_hits = 0u8;
                                let mut r_hits = 0u8;
                                let mut band = 255u8;

                                const EDGE_OFFS: [(f32, f32); 3] =
                                    [(-0.32, -0.24), (0.30, -0.28), (0.24, 0.32)];
                                for &(ox, oy) in &EDGE_OFFS {
                                    let sx = (((px as f32 + 0.5 + ox) / w as f32) * 2.0 - 1.0)
                                        * aspect
                                        * fov_scale;
                                    let sy = (1.0 - ((py as f32 + 0.5 + oy) / h as f32) * 2.0)
                                        * fov_scale;
                                    let rd = cam_fwd
                                        .add(cam_right.mul(sx))
                                        .add(cam_up.mul(sy))
                                        .norm();
                                    let (ci, gi, mi, bi) = trace_ref(rd, bg);
                                    if mi != 0 {
                                        edge_hit = true;
                                        if mi == 1 {
                                            c_hits += 1;
                                            band = bi;
                                        } else {
                                            r_hits += 1;
                                        }
                                    }
                                    for k in 0..3 {
                                        acc_c[k] += ci[k];
                                        acc_g[k] += gi[k];
                                    }
                                }

                                if edge_hit {
                                    b_slice[idx] =
                                        [acc_c[0] * 0.25, acc_c[1] * 0.25, acc_c[2] * 0.25];
                                    g_slice[idx] =
                                        [acc_g[0] * 0.25, acc_g[1] * 0.25, acc_g[2] * 0.25];
                                    if c_hits >= 2 {
                                        m_slice[idx] = 1;
                                        bid_slice[idx] = band;
                                    } else if r_hits >= 2 {
                                        m_slice[idx] = 2;
                                    }
                                } else {
                                    b_slice[idx] = bg.0;
                                    g_slice[idx] = bg.1;
                                }
                                continue;
                            }

                            const OFFSETS: [(f32, f32); 3] =
                                [(-0.28, -0.22), (0.26, -0.26), (-0.18, 0.28)];
                            let mut acc_c = c0;
                            let mut acc_g = g0;
                            let mut c_hits = u8::from(m0 == 1);
                            let mut r_hits = u8::from(m0 == 2);
                            let mut band = b0;

                            for &(ox, oy) in &OFFSETS {
                                let sx = (((px as f32 + 0.5 + ox) / w as f32) * 2.0 - 1.0)
                                    * aspect
                                    * fov_scale;
                                let sy =
                                    (1.0 - ((py as f32 + 0.5 + oy) / h as f32) * 2.0) * fov_scale;
                                let rd = cam_fwd
                                    .add(cam_right.mul(sx))
                                    .add(cam_up.mul(sy))
                                    .norm();
                                let (ci, gi, mi, bi) = trace_ref(rd, bg);
                                if mi == 1 {
                                    c_hits += 1;
                                    band = bi;
                                } else if mi == 2 {
                                    r_hits += 1;
                                }
                                for k in 0..3 {
                                    acc_c[k] += ci[k];
                                    acc_g[k] += gi[k];
                                }
                            }

                            b_slice[idx] = [acc_c[0] * 0.25, acc_c[1] * 0.25, acc_c[2] * 0.25];
                            g_slice[idx] = [acc_g[0] * 0.25, acc_g[1] * 0.25, acc_g[2] * 0.25];
                            if c_hits >= 2 {
                                m_slice[idx] = 1;
                                bid_slice[idx] = band;
                            } else if r_hits >= 2 {
                                m_slice[idx] = 2;
                            }
                        }
                    }
                });
            }
        });

        Self {
            seed: recipe.seed,
            width: w,
            height: h,
            base_rgb,
            glow_rgb,
            band_id,
            hit_mask,
            caustic_rgb: palette.caustic_rgb,
        }
    }

    pub fn hit_test(&self, norm_x: f32, norm_y: f32) -> u8 {
        let px = (clamp01(norm_x) * (self.width - 1) as f32) as usize;
        let py = (clamp01(norm_y) * (self.height - 1) as f32) as usize;
        self.hit_mask[py * self.width + px]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn composite_frame(
        &self,
        out_rgba: &mut [u8],
        midi_glow: f32,
        spire_glow: &[f32; NUM_SPIRE_BANDS],
        crack_anim: f32,
        time_s: f32,
    ) {
        let w = self.width;
        let h = self.height;
        assert_eq!(out_rgba.len(), w * h * 4);

        let shake_x = if crack_anim > 0.55 {
            let s = (crack_anim - 0.55) / 0.45;
            ((time_s * 160.0).sin() * 4.5 * s) as i32
        } else {
            0
        };
        let shake_y = if crack_anim > 0.55 {
            let s = (crack_anim - 0.55) / 0.45;
            ((time_s * 195.0).cos() * 2.8 * s) as i32
        } else {
            0
        };

        let burst = if crack_anim > 0.0 {
            let peak = (crack_anim * 1.45).min(1.0);
            peak * peak
        } else {
            0.0
        };

        let idle_breath = 0.04 + 0.02 * (time_s * 1.5).sin();
        let global_glow = idle_breath + midi_glow * 0.52 + burst * 1.25;

        for py in 0..h {
            let sy = (py as i32 + shake_y).clamp(0, h as i32 - 1) as usize;
            let v = py as f32 / (h - 1) as f32;
            for px in 0..w {
                let sx = (px as i32 + shake_x).clamp(0, w as i32 - 1) as usize;
                let s_idx = sy * w + sx;
                let d_idx = (py * w + px) * 4;

                let base = self.base_rgb[s_idx];
                let glow = self.glow_rgb[s_idx];
                let band = self.band_id[s_idx];

                let band_boost = if (band as usize) < NUM_SPIRE_BANDS {
                    spire_glow[band as usize] * 0.46
                } else {
                    0.0
                };
                let g_mult = global_glow + band_boost;

                let mut rgb = [
                    base[0] + glow[0] * g_mult,
                    base[1] + glow[1] * g_mult,
                    base[2] + glow[2] * g_mult,
                ];

                if crack_anim > 0.02 {
                    let u = px as f32 / (w - 1) as f32;
                    let dx = (u - 0.50) * (w as f32 / h as f32);
                    let dy = v - 0.52;
                    let dist = dx.hypot(dy);
                    let ang = dy.atan2(dx);

                    let ray_pattern =
                        (0.5 + 0.5 * (ang * 7.0 + self.seed as f32 * 0.01).sin()).powf(4.0);
                    let ring_wave = (-((dist - (1.0 - crack_anim) * 0.72) * 8.5).powi(2)).exp();
                    let flash = burst * (-dist * 3.4).exp() * (0.50 + 0.85 * ray_pattern)
                        + burst * 0.28 * ring_wave;

                    rgb[0] += flash * (0.35 + 0.75 * self.caustic_rgb[0]);
                    rgb[1] += flash * (0.35 + 0.75 * self.caustic_rgb[1]);
                    rgb[2] += flash * (0.35 + 0.75 * self.caustic_rgb[2]);
                }

                let srgb = filmic_tonemap_rgb(rgb);
                out_rgba[d_idx] = srgb[0];
                out_rgba[d_idx + 1] = srgb[1];
                out_rgba[d_idx + 2] = srgb[2];
                out_rgba[d_idx + 3] = 255;
            }
        }
    }
}

fn render_chamber_backdrop(
    u: f32,
    v: f32,
    px: i32,
    py: i32,
    floor_y: f32,
    side_w: f32,
    caustic_rgb: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let grain = (hash2(px, py) - 0.5) * 0.0042;

    let floor_t = clamp01((v - floor_y) / (1.0 - floor_y));
    let left_edge = side_w * (1.0 - 0.65 * floor_t);
    let right_edge = 1.0 - left_edge;

    let mut base: [f32; 3];
    let mut glow = [0.0f32; 3];

    if v >= floor_y && u >= left_edge && u <= right_edge {
        let depth = (v - floor_y) / (1.0 - floor_y);
        let floor_lum = lerp(0.024, 0.046, depth) + grain;
        let center_pool = (-((u - 0.5) * 2.8).powi(2) - ((depth - 0.45) * 2.0).powi(2)).exp();
        let l = floor_lum + center_pool * 0.024;
        base = [l, l, l * 1.02];

        // Tight deep studio contact umbra directly beneath the grounded basalt base
        let sx = (u - 0.50) / 0.148;
        let sy = (v - 0.818) / 0.062;
        let shadow_r2 = sx * sx + sy * sy;
        let umbra = 1.0 - 0.94 * (-shadow_r2 * 2.15).exp();
        let penumbra = 1.0 - 0.48 * (-shadow_r2 * 0.52).exp();
        let ao = umbra * penumbra;
        for k in 0..3 {
            base[k] *= ao;
        }

        // Delicate whispered studio floor caustics spilling softly past the grounded contact shadow
        let cx = (u - 0.50) * 4.2;
        let cy = (v - 0.835) * 11.5;
        let cr = cx.hypot(cy);
        let c_ang = cy.atan2(cx);
        let caustic_band = (-((cr - 1.05) * 2.0).powi(2)).exp() * smoothstep(0.40, 0.90, cr);
        let rays = 0.38
            + 0.38 * (0.5 + 0.5 * (c_ang * 6.0 + 0.6).sin()).powf(3.0)
            + 0.24 * (0.5 + 0.5 * (c_ang * 4.0 - 1.1).cos()).powf(3.0);
        let caustic_val = caustic_band * rays * 0.028;
        let disp = hue_rotate_rgb(caustic_rgb, c_ang * 0.42);
        for k in 0..3 {
            base[k] += disp[k] * caustic_val * 0.60;
            glow[k] += disp[k] * caustic_val * 2.2;
        }

        let seam = smoothstep(0.0, 0.015, v - floor_y);
        let seam_dim = 0.66 + 0.34 * seam;
        for k in 0..3 {
            base[k] *= seam_dim;
        }
    } else if u < left_edge {
        let t = u / left_edge.max(1e-4);
        let l = lerp(0.038, 0.017, t) * (1.0 - 0.22 * v) + grain;
        base = [l, l, l * 1.02];
    } else if u > right_edge {
        let t = (1.0 - u) / (1.0 - right_edge).max(1e-4);
        let l = lerp(0.038, 0.017, t) * (1.0 - 0.22 * v) + grain;
        base = [l, l, l * 1.02];
    } else {
        let dx = (u - 0.50) * 2.3;
        let dy = v * 1.60;
        let spot = (-(dx * dx * 1.15 + dy * dy * 1.45)).exp();
        let top_wash = (-((u - 0.50) * 4.0).powi(2) - (v * 5.4).powi(2)).exp();
        let vign = 1.0 - 0.38 * ((u - 0.50) * 2.0).powi(2);
        let l = (0.015 + spot * 0.056 + top_wash * 0.13) * vign + grain;
        base = [l, l, l * 1.02];

        let halo_r2 = ((u - 0.50) / 0.18).powi(2) + ((v - 0.45) / 0.24).powi(2);
        let halo = (-halo_r2 * 1.8).exp();
        for k in 0..3 {
            base[k] += caustic_rgb[k] * halo * 0.015;
            glow[k] += caustic_rgb[k] * halo * 0.10;
        }
    }

    let top_ao = smoothstep(0.0, 0.055, v);
    let bot_ao = smoothstep(0.0, 0.035, 1.0 - v);
    let side_ao = smoothstep(0.0, 0.022, u) * smoothstep(0.0, 0.022, 1.0 - u);
    let border_ao = (0.52 + 0.48 * top_ao) * (0.72 + 0.28 * bot_ao) * (0.68 + 0.32 * side_ao);
    for k in 0..3 {
        base[k] *= border_ao;
    }

    (base, glow)
}

/// Photorealistic dry volcanic grey basalt bottom half with high-frequency micro-bump normals,
/// dry ridge catchlights, dusty mineral flecks, and a delicate thin frosted agate/quartz rind.
#[allow(clippy::too_many_arguments)]
fn shade_basalt_rock(
    p: Vec3,
    n_macro: Vec3,
    rd: Vec3,
    rim_prox: f32,
    radial_band: f32,
    crease: f32,
    noise_seed: u32,
    light_top: Vec3,
    light_key: Vec3,
    light_rim: Vec3,
    gem_bounce_rgb: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let view = rd.mul(-1.0);
    let is_rim_face = rim_prox * smoothstep(0.18, 0.72, n_macro.y.max(0.0) + 0.22);

    // High-frequency crisp mineral micro-bump perturbation (stronger on rough basalt, smoother on glassy agate!)
    let bump_strength = lerp(0.0135, 0.0032, is_rim_face);
    let n = perturb_basalt_normal(p, n_macro, noise_seed, bump_strength);

    let macro_var = rock_fbm(p.mul(3.4), noise_seed.wrapping_add(17));
    let grit = value_noise3(p.mul(26.0), noise_seed.wrapping_add(211));
    let micro_grain = value_noise3(p.mul(62.0), noise_seed.wrapping_add(617));
    let ridge_dust = smoothstep(0.42, 0.88, crease) * smoothstep(0.25, 0.82, n_macro.y);

    // Authentic natural dry volcanic basalt greys (warm dusty stone on dry ridges, deep charcoal in crevices)
    let stone_base = lerp(0.085, 0.235, macro_var)
        * lerp(0.74, 1.24, grit)
        * lerp(0.86, 1.14, micro_grain)
        + ridge_dust * 0.055;
    let mut albedo = [stone_base * 1.04, stone_base * 1.00, stone_base * 0.93];

    // Thin delicate frosted chalcedony / white quartz inner rim (matching real Brazilian geodes!)
    if is_rim_face > 0.02 {
        let wave = (radial_band * 15.0 + macro_var * 3.5).sin();
        let inner_white = smoothstep(0.55, 0.0, radial_band);
        let dark_agate_line = (-((radial_band - 0.58) * 10.0).powi(2)).exp();
        let band_l = lerp(0.22, 0.42, 0.5 + 0.5 * wave) + inner_white * 0.46 - dark_agate_line * 0.14;
        // Frosted milky chalcedony/white quartz with crystalline micro-sparkle
        let sparkle = smoothstep(0.78, 0.97, micro_grain) * inner_white * 0.30;
        let agate = [
            band_l * 0.96 + sparkle,
            band_l * 0.98 + sparkle,
            band_l * 1.04 + sparkle,
        ];
        albedo = lerp3(albedo, agate, is_rim_face * 0.92);
    }

    let ndl_top = n.dot(light_top).max(0.0);
    let ndl_key = n.dot(light_key).max(0.0);
    let ndl_rim = n.dot(light_rim).max(0.0);

    // Deep grounded cavity & crevice ambient occlusion
    let ground_ao = smoothstep(-1.00, -0.56, p.y);
    let ao = lerp(0.24, 1.0, crease) * (0.26 + 0.74 * ground_ao);
    let ambient = 0.042 * ao;
    let diff = (ndl_top * 0.92 + ndl_key * 0.56 + ndl_rim * 0.28) * ao;

    // Subtle dry mica micro-sparkle on fractured rock grains + frosty glint on agate edge
    let half_top = light_top.add(view).norm();
    let mica = smoothstep(0.84, 0.98, micro_grain) * ndl_top * 0.10;
    let spec_pow = lerp(24.0, 58.0, is_rim_face);
    let spec = n.dot(half_top).max(0.0).powf(spec_pow) * lerp(0.035, 0.22, is_rim_face) * ao + mica;

    let mut col = [
        albedo[0] * (ambient + diff) + spec,
        albedo[1] * (ambient + diff) + spec,
        albedo[2] * (ambient + diff) + spec,
    ];

    let inner_spill = is_rim_face * smoothstep(0.45, 0.0, radial_band) * 0.22;
    let glow = [
        gem_bounce_rgb[0] * inner_spill * 1.5,
        gem_bounce_rgb[1] * inner_spill * 1.5,
        gem_bounce_rgb[2] * inner_spill * 1.5,
    ];
    for k in 0..3 {
        col[k] += gem_bounce_rgb[k] * inner_spill * 0.36;
    }

    (col, glow)
}

/// Photorealistic glassy quartz/gemstone crystal shader:
/// Real Snell secondary-ray refraction of crystals behind + volumetric internal cleavage veins
/// & milky mineral phantom clouds + color zoning (frosted root -> deep jewel body -> crisp apex)
/// + dark total-internal-reflection contrast + razor glass speculars!
#[allow(clippy::too_many_arguments)]
fn shade_crystal_spire(
    hit_p: Vec3,
    rd: Vec3,
    rd_in: Vec3,
    hit: CrystalHit,
    crys: &HexCrystal,
    refracted_bg: [f32; 3],
    has_bg_crystal: bool,
    palette: &crate::engine::GemPalette,
    light_top: Vec3,
    light_key: Vec3,
    light_rim: Vec3,
) -> ([f32; 3], [f32; 3]) {
    let n = hit.n_front;
    let view = rd.mul(-1.0);
    let ndv = n.dot(view).clamp(0.0, 1.0);

    let thickness = (hit.t_far - hit.t_near).clamp(0.015, 1.3);

    // 1. Sample 3 depths along the refracted ray inside the prism for volumetric internal
    // quartz fracture veils, milky phantom wisps, and crystalline cleavage sparkles!
    let p_in1 = hit_p.add(rd_in.mul(thickness * 0.26));
    let p_in2 = hit_p.add(rd_in.mul(thickness * 0.56));
    let p_in3 = hit_p.add(rd_in.mul(thickness * 0.82));
    let (v1, h1) = crystal_internal_veil(p_in1, crys.veil_seed);
    let (v2, h2) = crystal_internal_veil(p_in2, crys.veil_seed.wrapping_add(17));
    let (v3, h3) = crystal_internal_veil(p_in3, crys.veil_seed.wrapping_add(43));
    let internal_fracture = (v1 * 0.52 + v2 * 0.36 + v3 * 0.28).clamp(0.0, 1.4);
    let internal_cloud = (h1 * 0.45 + h2 * 0.35 + h3 * 0.25).clamp(0.0, 1.0);

    // 2. Natural quartz/amethyst color zoning:
    // Frosted milky quartz near the very base, richest saturated gem color through upper body & tip!
    let zone_rich = smoothstep(0.08, 0.58, hit.height_frac);
    let frosted_root = smoothstep(0.32, 0.02, hit.height_frac);

    // Drusy collar crystals along the agate edge are glittering frosted white-tinted quartz!
    if crys.is_drusy_white {
        let top_lit = 0.26 + 0.72 * n.dot(light_top).max(0.0) + 0.50 * n.dot(light_key).max(0.0);
        let half_top = light_top.add(view).norm();
        let half_key = light_key.add(view).norm();
        let glitter = n.dot(half_top).max(0.0).powf(48.0) * 1.45
            + n.dot(half_key).max(0.0).powf(42.0) * 0.95
            + smoothstep(0.010, 0.001, hit.edge_dist) * 0.48;
        let tint = lerp3([0.74, 0.76, 0.82], palette.tip_highlight, 0.46);
        let col = [
            tint[0] * top_lit * 0.54 + glitter * 0.65 + refracted_bg[0] * 0.20,
            tint[1] * top_lit * 0.54 + glitter * 0.65 + refracted_bg[1] * 0.20,
            tint[2] * top_lit * 0.56 + glitter * 0.68 + refracted_bg[2] * 0.20,
        ];
        let glow = [
            palette.core_glow[0] * 0.18,
            palette.core_glow[1] * 0.18,
            palette.core_glow[2] * 0.18,
        ];
        return (col, glow);
    }

    // 3. Beer-Lambert optical absorption modulated by natural color zoning
    let d_opt = thickness * lerp(3.8, 2.3, crys.clarity) * lerp(0.55, 1.15, zone_rich)
        + if has_bg_crystal { 0.18 } else { 0.0 };
    let trans = [
        (-palette.absorption[0] * d_opt).exp(),
        (-palette.absorption[1] * d_opt).exp(),
        (-palette.absorption[2] * d_opt).exp(),
    ];

    let base_tint = hue_rotate_rgb(palette.body_tint, crys.hue_shift * 0.42);
    let core_tint = hue_rotate_rgb(palette.core_glow, crys.hue_shift * 0.35);

    // Subtle horizontal quartz growth striations on prism walls
    let striation = 0.91 + 0.09 * ((hit_p.y * 84.0 + hit_p.x * 14.0).sin());

    // 4. Dramatic flat-facet light vs dark total-internal-reflection chiaroscuro!
    let key_face = n.dot(light_key).max(0.0);
    let top_face = n.dot(light_top).max(0.0);
    let rim_face = n.dot(light_rim).max(0.0);
    let root_ao = lerp(0.36, 1.0, smoothstep(0.06, 0.52, hit.height_frac));

    // Rear internal facet catchlight (sharp jewel facets glowing from inside)
    let n_back_in = hit.n_back.mul(-1.0);
    let back_catch = (n_back_in.dot(light_top).max(0.0).powf(2.6) * 1.10
        + n_back_in.dot(light_key).max(0.0).powf(2.2) * 0.88
        + n_back_in.dot(light_rim).max(0.0).powf(3.0) * 0.72)
        * striation
        * root_ao;

    // 5. Crisp dielectric glass Fresnel + mirror-sharp overhead gallery reflection
    let f0 = 0.055f32;
    let fresnel = f0 + (1.0 - f0) * (1.0 - ndv).powf(4.8);

    let half_top = light_top.add(view).norm();
    let half_key = light_key.add(view).norm();
    let half_rim = light_rim.add(view).norm();

    let spec_top = n.dot(half_top).max(0.0).powf(160.0) * 2.40;
    let spec_key = n.dot(half_key).max(0.0).powf(110.0) * 1.45;
    let spec_rim = n.dot(half_rim).max(0.0).powf(80.0) * 0.90;

    // Razor-sharp bevel glint where crystal faces meet
    let edge_glint =
        smoothstep(0.0075, 0.0005, hit.edge_dist) * (0.24 + 0.76 * (1.0 - ndv)) * root_ao;

    // Overhead studio softbox reflection on flat glossy faces
    let refl = rd.reflect(n);
    let env_softbox = smoothstep(0.38, 0.92, refl.y) * 0.58;

    // Tip clarity catchlight
    let thin_tip = smoothstep(0.22, 0.03, thickness)
        * if hit.is_tip_face { 0.75 } else { 0.25 }
        * root_ao;

    let mut col = [0.0f32; 3];
    let mut glow = [0.0f32; 3];

    for k in 0..3 {
        // Real refracted light passing through the prism from behind (attenuated by Beer-Lambert!)
        let refr_through = refracted_bg[k] * trans[k] * (0.58 + 0.42 * crys.clarity);

        // Deep saturated internal crystal body + back-facet caustic bounce
        let facet_lit = (0.08 + 0.50 * top_face + 0.46 * key_face + 0.22 * rim_face) * root_ao;
        let body = base_tint[k] * trans[k] * (0.22 * facet_lit + 0.62 * back_catch)
            + base_tint[k] * facet_lit * 0.16;

        // Volumetric internal quartz fracture veils & milky phantom inclusions (the photorealism key!)
        let veil_col = lerp(palette.tip_highlight[k], 1.0, 0.45);
        let veil_lit = (0.35 + 0.65 * (top_face + key_face).min(1.0)) * root_ao;
        let fractures =
            veil_col * (internal_fracture * 0.64 + internal_cloud * 0.16 + frosted_root * 0.16)
                * veil_lit
                * (0.45 + 0.55 * trans[k]);

        // Glassy Fresnel surface reflection + subtle rainbow dispersion
        let disp_col = lerp(env_softbox, palette.dispersion_shift[k] * 0.48, 0.26);
        let refl_c = disp_col * fresnel;

        // Crisp glassy white specular highlights + razor facet ridges
        let spec_c = (spec_top + spec_key + spec_rim) * lerp(1.0, palette.tip_highlight[k], 0.20)
            + edge_glint * lerp(palette.tip_highlight[k], 1.0, 0.48) * 0.46
            + palette.tip_highlight[k] * thin_tip * 0.12;

        col[k] = refr_through + body + fractures + refl_c + spec_c;

        // Live MIDI-reactive internal gem luminescence (illuminates internal fractures & prism core!)
        let core_mask = (0.24 + 0.52 * back_catch + 0.68 * internal_fracture + 0.36 * edge_glint)
            * root_ao
            * if crys.is_hero { 1.15 } else { 0.82 };
        glow[k] = core_tint[k] * core_mask * (0.38 + 0.62 * trans[k]);
    }

    (col, glow)
}

pub fn generate_geode_chassis_rgba() -> Vec<u8> {
    let w = CHASSIS_W;
    let h = CHASSIS_H;
    let mut rgba = vec![0u8; w * h * 4];

    let sx0 = STAGE_X as f32;
    let sy0 = STAGE_Y as f32;
    let sx1 = (STAGE_X + STAGE_W) as f32;
    let sy1 = (STAGE_Y + STAGE_H) as f32;

    let screws = [
        (15.0f32, 15.0f32),
        (w as f32 - 15.0, 15.0),
        (15.0, h as f32 - 15.0),
        (w as f32 - 15.0, h as f32 - 15.0),
    ];

    for py in 0..h {
        let fy = py as f32;
        let v = fy / (h - 1) as f32;
        for px in 0..w {
            let fx = px as f32;
            let u = fx / (w - 1) as f32;

            let grain = (hash2(px as i32, py as i32) - 0.5) * 0.016
                + (hash2(px as i32 / 2, py as i32) - 0.5) * 0.008;
            let sheen = (-((u - 0.48) * 1.4).powi(2)).exp() * 0.028;
            let base_l = lerp(0.845, 0.775, v) + sheen + grain;
            let mut r = base_l * 1.005;
            let mut g = base_l * 1.000;
            let mut b = base_l * 0.985;

            if py == 0 || py == 1 {
                r += 0.09;
                g += 0.09;
                b += 0.09;
            } else if py >= h - 2 {
                r -= 0.14;
                g -= 0.14;
                b -= 0.14;
            }
            if px == 0 || px == 1 {
                r += 0.05;
                g += 0.05;
                b += 0.05;
            } else if px >= w - 2 {
                r -= 0.10;
                g -= 0.10;
                b -= 0.10;
            }

            let pad = 6.0f32;
            let in_bezel =
                fx >= sx0 - pad && fx <= sx1 + pad && fy >= sy0 - pad && fy <= sy1 + pad;
            let in_stage = fx >= sx0 && fx < sx1 && fy >= sy0 && fy < sy1;
            if in_bezel && !in_stage {
                let d_top = fy - (sy0 - pad);
                let d_bot = (sy1 + pad) - fy;
                let bezel_l = if d_top < 1.5 {
                    0.56
                } else if d_bot < 1.5 {
                    0.92
                } else {
                    0.16 + grain * 0.5
                };
                r = bezel_l;
                g = bezel_l;
                b = bezel_l * 1.01;
            } else if in_stage {
                r = 0.06;
                g = 0.06;
                b = 0.065;
            }

            for &(cx, cy) in &screws {
                let dx = fx - cx;
                let dy = fy - cy;
                let dist = dx.hypot(dy);
                if dist < 5.6 {
                    if dist > 4.2 {
                        let ring = 0.62 + 0.14 * (dy / dist.max(1e-4));
                        r = ring;
                        g = ring;
                        b = ring * 0.99;
                    } else if dist > 1.9 {
                        let head = 0.78 - 0.09 * (dy / 4.2);
                        r = head;
                        g = head;
                        b = head * 0.99;
                    } else {
                        r = 0.44;
                        g = 0.44;
                        b = 0.45;
                    }
                }
            }

            let idx = (py * w + px) * 4;
            rgba[idx] = (clamp01(r) * 255.0) as u8;
            rgba[idx + 1] = (clamp01(g) * 255.0) as u8;
            rgba[idx + 2] = (clamp01(b) * 255.0) as u8;
            rgba[idx + 3] = 255;
        }
    }

    rgba
}

pub fn crystal_icon_points(cx: f32, cy: f32, r: f32) -> [(f32, f32); 6] {
    let mut pts = [(0.0f32, 0.0f32); 6];
    for (i, pt) in pts.iter_mut().enumerate() {
        let ang = -PI * 0.5 + (i as f32) * (TAU / 6.0);
        *pt = (cx + ang.cos() * r * 0.86, cy + ang.sin() * r);
    }
    pts
}
