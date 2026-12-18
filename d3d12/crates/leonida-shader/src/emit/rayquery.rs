// Ported from VODKA 0.7.0 (skuza-oss/vodka, GPL-3.0-or-later), crates/larp-shader/src/emit/rayquery.rs, adapted for Leonida.

//! The synthetic instructions of [`super::super::sites`](crate::emit::sites) as inline DXIL ray queries
//! (`AllocateRayQuery`, `TraceRayInline`, `Proceed`, `CommittedStatus`). (VODKA's diagnostics
//! builds also count the sites with a candidate body into a root UAV; Leonida leaves that out.)
//!
//! The query of a site without a candidate body, under the instruction's lane guard:
//!
//! ```text
//! ray valid (no NaN among t min, t max, origin, direction; t min <= t max):
//!     q = AllocateRayQuery(flags); TraceRayInline(q, structure, flags, mask, ray)
//!     while Proceed(q) {}      (triangles only, all opaque: no candidate to look at)
//!     hit = CommittedStatus(q) == triangle
//!     t = CommittedRayT(q)    (when an output gives it)
//! else: a miss
//! ```
//!
//! A site with a candidate body is a loop the program's own control flow makes
//! ([`sites`]' substitution); each synthetic instruction of it does one step, under its
//! lane guard:
//!
//! ```text
//! E (Trace):          q = AllocateRayQuery(flags); traced = guard and ray valid;
//!                     where traced: TraceRayInline(q, ...)
//! P (Proceed):        flag = traced and Proceed(q)        (in every lane)
//! P' (Candidate):     candidate registers and fields from q's candidate getters -> C
//! J (Commit):         where the decision register holds a commit value:
//!                     CommitNonOpaqueTriangleHit(q)        -> P
//! X' (Committed):     outputs and committed fields from q's committed getters, the
//!                     outputs' values at E where it missed -> X
//! ```

use super::super::sites::{self, Kind, Meaning, RTAS_VIEWS, SLOT_RTAS, Synthetic, Tmin, USER_RT_COPIES, USER_RT_POOL, USER_RTAS};
use super::{Attr, Bin, Cast, Inst, Lower, Reg, Term, V, Why, pred};
use crate::native::RootType;

/// `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` (`0x200`): all BLASes built by
/// the host (`leonida-gpu`, PLAN-1214-vodka-rt phase 2) contain triangle geometry only (no procedural AABBs), so
/// setting this static flag lets the GPU driver/RT cores take the hardware
/// triangle-only traversal fast path.
const RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES: u32 = 0x200;

/// The gate's value without corners (`sites::Field::Gate`): a pointer kind the code before
/// the corner reads refuses (`< 4`).
const NO_CORNERS: u32 = 4;

/// What [`Lower::ray_query`] gives.
struct Traced {
    /// Whether it hit (false in lanes it does not run).
    hit: V,
    /// The committed t (0 where it did not hit), when the site gives it.
    t: Option<V>,
}

/// A site's structure and ray ([`Lower::site_ray`]).
struct Ray {
    handle: V,
    tmax: V,
    origin: [V; 3],
    direction: [V; 3],
    tmin: V,
}

/// The query of a site with a candidate body, from its trace at E to its committed hit at
/// X' ([`Kind::Trace`]).
pub(super) struct OpenQuery {
    rq: V,
    /// Whether the lane traced (in E's guard, with a valid ray).
    traced: V,
}

/// Validate, trace and sample the same interval in both traversal paths.
/// Ordered <= maps -0 to +0 and leaves NaNs for ray_valid to reject.
pub(super) fn clamp_tmin(s: &mut super::Shader, c: usize, bits: V) -> V {
    let t = s.m.cast(c, Cast::Bitcast, bits, s.t.f32);
    let zero = s.m.f32(0);
    let non_positive = s.m.cmp(c, pred::OLE, t, zero);
    let zero_bits = s.m.i32(0);
    s.m.select(c, non_positive, zero_bits, bits)
}

impl<'a> Lower<'a> {
    /// A synthetic instruction of [`sites`].
    pub(super) fn synthetic(&mut self, inst: &Inst, b: usize, i: usize, s: Synthetic) -> Result<(), Why> {
        let site = sites::site(s.site).ok_or("a ray-query site not in the table")?;
        match s.kind {
            Kind::Init => {
                let zero = self.s.m.i32(0);
                for r in s.zeroed() {
                    self.write_placed(inst, r, zero, None);
                }
                Ok(())
            }
            Kind::Query => {
                let guard = self.guard(b, i)?;
                let q = self.ray_query(inst, s, site, guard)?;
                for &(reg, meaning) in site.outputs {
                    let v = self.output(inst, reg, meaning, q.hit, q.t)?;
                    self.write_placed(inst, Reg::V(reg), v, guard);
                }
                Ok(())
            }
            Kind::Trace => self.ray_trace(inst, b, i, s, site),
            Kind::Proceed => self.ray_proceed(inst, s),
            Kind::Candidate => self.ray_candidate(inst, b, i, s, site),
            Kind::Commit => self.ray_commit(inst, b, i, s, site),
            Kind::Committed => self.ray_committed(inst, b, i, s, site),
        }
    }

    /// The value of output `reg` with this meaning after the query: `hit` and the committed
    /// t (when the site gives it), the register's value at E read from `inst`.
    fn output(&mut self, inst: &Inst, reg: u8, meaning: Meaning, hit: V, t: Option<V>) -> Result<V, Why> {
        let (one, zero) = (self.s.m.i32(1), self.s.m.i32(0));
        Ok(match meaning {
            Meaning::Hit => self.s.m.select(self.cur, hit, one, zero),
            Meaning::Zero => zero,
            Meaning::CommittedTOrEntry => {
                let entry = inst.read(Reg::V(reg)).ok_or("an unread committed-t output")?;
                let entry = self.i32_of(entry)?;
                let t = t.ok_or("a committed-t output without the query's t")?;
                let t = self.as_int(t);
                self.s.m.select(self.cur, hit, t, entry)
            }
            _ => return Err("an output a query without a candidate body cannot give"),
        })
    }

    /// The query of site `s` in the lanes `guard` lets through ([`Traced`]). Ends in a block
    /// of its own (`self.cur`).
    fn ray_query(&mut self, inst: &Inst, s: Synthetic, site: &sites::Site, guard: Option<V>) -> Result<Traced, Why> {
        let Ray { handle, tmax, origin, direction, tmin } = self.site_ray(inst, s, site)?;
        let (i1, i32t, f32t, void) = (self.s.t.i1, self.s.t.i32, self.s.t.f32, self.s.t.void);
        let fls = self.s.m.bool(false);
        let no_t = self.s.m.f32(0);
        let gate = self.begin_guarded(guard);
        let c = self.cur;
        let valid = self.ray_valid(tmin, tmax, origin, direction);
        let (trace, walk, done, join) =
            (self.s.m.new_block(), self.s.m.new_block(), self.s.m.new_block(), self.s.m.new_block());
        // (an SGPR's mask is read in E's block, before its branch)
        let by_reg = match site.mask_reg() {
            Some(_) => Some(self.site_mask(inst, site, c)?),
            None => None,
        };
        self.s.m.terminate(c, Term::CondBr(valid, trace, join));
        let flags = self.s.m.i32(site.flags | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES);
        let rq = self.s.op(trace, "allocateRayQuery", Attr::NoUnwind, i32t, 178, &[flags]);
        let mask = match by_reg {
            Some(m) => m,
            None => self.s.m.i32(site.mask),
        };
        let mut args = vec![rq, handle, flags, mask];
        args.extend(origin);
        args.push(tmin);
        args.extend(direction);
        args.push(tmax);
        self.s.op(trace, "rayQuery_TraceRayInline", Attr::NoUnwind, void, 179, &args);
        self.s.m.terminate(trace, Term::Br(walk));
        // Every candidate is an opaque triangle: nothing to decide between the steps.
        let more = self.s.op(walk, "rayQuery_Proceed.i1", Attr::NoUnwind, i1, 180, &[rq]);
        self.s.m.terminate(walk, Term::CondBr(more, walk, done));
        let status = self.s.op(done, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 184, &[rq]);
        // (COMMITTED_TRIANGLE_HIT)
        let one = self.s.m.i32(1);
        let hit = self.s.m.cmp(done, pred::EQ, status, one);
        // (CommittedRayT)
        let t = site.needs_t().then(|| self.s.op(done, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 200, &[rq]));
        self.s.m.terminate(done, Term::Br(join));
        self.cur = join;
        let phi = self.s.m.phi(join, i1);
        self.s.m.set_phi(phi, vec![(hit, done), (fls, c)]);
        let mut values = vec![(phi, fls)];
        if let Some(t) = t {
            let phi_t = self.s.m.phi(join, f32t);
            self.s.m.set_phi(phi_t, vec![(t, done), (no_t, c)]);
            values.push((phi_t, no_t));
        }
        let out = self.end_guarded(gate, &values);
        Ok(Traced { hit: out[0], t: t.map(|_| out[1]) })
    }

    /// The structure site `s` traces against and its ray, as `inst` (at E) reads them.
    fn site_ray(&mut self, inst: &Inst, s: Synthetic, site: &sites::Site) -> Result<Ray, Why> {
        let k = sites::view_slot(s.site).ok_or("a ray-query site not in the table")?;
        if k >= u32::from(RTAS_VIEWS) {
            return Err("more structure views in a program than structure slots");
        }
        // The structure the site's view names: the host's, bound at `t<SLOT_RTAS + k>`; the
        // user-data dword tells the host which view that is.
        let (slot, dword) = self.rtas_view(site.view)?;
        self.host_word(RootType::Other(USER_RTAS + k), slot, dword);
        let handle = self.s.rtas_handle(SLOT_RTAS + k as u8);
        let mut bits = Vec::with_capacity(8);
        for &r in &site.ray {
            let v = inst.read(Reg::V(r)).ok_or("an unread ray register")?;
            bits.push(self.i32_of(v)?);
        }
        let tmin_bits = match site.tmin {
            Tmin::Const(f) => self.s.m.i32(if f <= 0.0 { 0 } else { f.to_bits() }),
            Tmin::Reg { reg, .. } => {
                let v = inst.read(Reg::V(reg)).ok_or("an unread t min register")?;
                let bits = self.i32_of(v)?;
                clamp_tmin(&mut self.s, self.cur, bits)
            }
        };
        bits.push(tmin_bits);
        let x: Vec<V> = bits.iter().map(|&b| self.as_float(b)).collect();
        Ok(Ray {
            handle,
            tmax: x[0],
            origin: [x[1], x[2], x[3]],
            direction: [x[4], x[5], x[6]],
            tmin: x[7],
        })
    }

    /// The site's instance mask, in block `c`: its constant, or the low byte of its SGPR as
    /// `inst` (at E) reads it ([`sites::MASK_SGPR`]).
    fn site_mask(&mut self, inst: &Inst, site: &sites::Site, c: usize) -> Result<V, Why> {
        let Some(r) = site.mask_reg() else { return Ok(self.s.m.i32(site.mask)) };
        let v = inst.read(Reg::S(r)).ok_or("an unread instance mask register")?;
        let v = self.i32_of(v)?;
        let low = self.s.m.i32(0xFF);
        Ok(self.s.m.bin(c, Bin::And, v, low))
    }

    /// Whether the ray is valid: every input ordered, t min <= t max (in `self.cur`).
    /// t min <= t max is compared on the endpoints' bits (as ordered integers, -0 taken as +0),
    /// so the guard agrees with the range the host traces even where the GPU's float compare
    /// flushes subnormals to zero (SousaTrashBin/larp 188da6b, larp #4550).
    fn ray_valid(&mut self, tmin: V, tmax: V, origin: [V; 3], direction: [V; 3]) -> V {
        let c = self.cur;
        let lo = self.order_key(tmin);
        let hi = self.order_key(tmax);
        let in_order = self.s.m.cmp(c, pred::SLE, lo, hi);
        let ordered = self.s.m.cmp(c, pred::ORD, tmin, tmax);
        let mut valid = self.s.m.bin(c, Bin::And, ordered, in_order);
        for &v in origin.iter().chain(&direction) {
            let ordered = self.s.m.cmp(c, pred::ORD, v, v);
            valid = self.s.m.bin(c, Bin::And, valid, ordered);
        }
        valid
    }

    /// `v`'s bits as an i32 that orders as the float does (in `self.cur`): -0 becomes +0, a
    /// negative value's magnitude bits are flipped so it sorts below every positive one.
    fn order_key(&mut self, v: V) -> V {
        let c = self.cur;
        let i32t = self.s.t.i32;
        let bits = self.s.m.cast(c, Cast::Bitcast, v, i32t);
        let neg_zero = self.s.m.i32((-0.0_f32).to_bits());
        let zero = self.s.m.i32(0);
        let is_neg_zero = self.s.m.cmp(c, pred::EQ, bits, neg_zero);
        let bits = self.s.m.select(c, is_neg_zero, zero, bits);
        let k31 = self.s.m.i32(31);
        let sign = self.s.m.bin(c, Bin::AShr, bits, k31);
        let low = self.s.m.i32(0x7fff_ffff);
        let flip = self.s.m.bin(c, Bin::And, sign, low);
        self.s.m.bin(c, Bin::Xor, bits, flip)
    }

    /// The root parameter slot and table dword of the structure view the scalar load at
    /// `offset` reads (as `Self::view_address` takes it).
    fn rtas_view(&mut self, offset: usize) -> Result<(u8, u32), Why> {
        let at = self
            .x
            .p
            .blocks
            .iter()
            .enumerate()
            .find_map(|(b, block)| block.insts.iter().position(|i| i.machine.offset == offset).map(|i| (b, i)))
            .ok_or("a ray-query site's structure view load is gone")?;
        let a = self.scalar.get(&at).copied().ok_or("an untracked structure view load")?;
        let rp = *self.x.native.layout.get(a.param).ok_or("a structure view not in a table")?;
        if rp.root != RootType::Table || a.dynamic.is_some() || a.offset % 32 != 0 {
            return Err("a structure view not at a fixed place of a table");
        }
        Ok((rp.slot, a.offset / 4))
    }

    /// A site with a candidate body, at E: allocates its query and traces the ray in the
    /// lanes of the guard whose ray is valid.
    fn ray_trace(&mut self, inst: &Inst, b: usize, i: usize, s: Synthetic, site: &sites::Site) -> Result<(), Why> {
        let guard = self.guard(b, i)?;
        let Ray { handle, tmax, origin, direction, tmin } = self.site_ray(inst, s, site)?;
        let (i32t, void) = (self.s.t.i32, self.s.t.void);
        let c = self.cur;
        let flags = self.s.m.i32(site.flags | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES);
        let rq = self.s.op(c, "allocateRayQuery", Attr::NoUnwind, i32t, 178, &[flags]);
        let valid = self.ray_valid(tmin, tmax, origin, direction);
        let traced = match guard {
            Some(g) => self.s.m.bin(c, Bin::And, g, valid),
            None => valid,
        };
        let (trace, join) = (self.s.m.new_block(), self.s.m.new_block());
        let mask = self.site_mask(inst, site, c)?;
        self.s.m.terminate(c, Term::CondBr(traced, trace, join));
        let mut args = vec![rq, handle, flags, mask];
        args.extend(origin);
        args.push(tmin);
        args.extend(direction);
        args.push(tmax);
        self.s.op(trace, "rayQuery_TraceRayInline", Attr::NoUnwind, void, 179, &args);
        self.s.m.terminate(trace, Term::Br(join));
        self.cur = join;
        self.ray_queries.insert(s.site, OpenQuery { rq, traced });
        Ok(())
    }

    /// The query of a site with a candidate body (its [`Kind::Trace`] came first: E
    /// dominates the loop).
    fn open_query(&self, s: Synthetic) -> Result<(V, V), Why> {
        let q = self.ray_queries.get(&s.site).ok_or("a ray query used before its trace")?;
        Ok((q.rq, q.traced))
    }

    /// At the loop head: the proceed flag, 1 where the query has a candidate (in the lanes
    /// that traced), else 0, in every lane.
    fn ray_proceed(&mut self, inst: &Inst, s: Synthetic) -> Result<(), Why> {
        let (rq, traced) = self.open_query(s)?;
        let (i1, i32t) = (self.s.t.i1, self.s.t.i32);
        let c = self.cur;
        let (step, join) = (self.s.m.new_block(), self.s.m.new_block());
        self.s.m.terminate(c, Term::CondBr(traced, step, join));
        let more = self.s.op(step, "rayQuery_Proceed.i1", Attr::NoUnwind, i1, 180, &[rq]);
        let fls = self.s.m.bool(false);
        let into = vec![(fls, c), (more, step)];
        self.s.m.terminate(step, Term::Br(join));
        self.cur = join;
        let phi = self.s.m.phi(join, i1);
        self.s.m.set_phi(phi, into);
        let flag = self.s.m.cast(join, Cast::ZExt, phi, i32t);
        self.write_placed(inst, s.proceed(), flag, None);
        Ok(())
    }

    /// The field registers' values from the query's getters (`committed`: the committed
    /// hit's, else the candidate's), in [`sites::Field::slot`] order, in block `c`.
    fn query_fields(&mut self, c: usize, rq: V, committed: bool) -> Vec<V> {
        let i32t = self.s.t.i32;
        // (Candidate / Committed InstanceID, InstanceContributionToHitGroupIndex,
        // InstanceIndex, GeometryIndex, PrimitiveIndex)
        let ops: [(u32, u32); 5] = [(202, 208), (214, 215), (201, 207), (203, 209), (204, 210)];
        let mut out = Vec::with_capacity(ops.len());
        for (slot, &(candidate, commit)) in ops.iter().enumerate() {
            let op = if committed { commit } else { candidate };
            let mut v = self.s.op(c, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, op, &[rq]);
            if slot == 3 {
                // (the geometry's word holds its index from bit 8)
                let eight = self.s.m.i32(8);
                v = self.s.m.bin(c, Bin::Shl, v, eight);
            }
            out.push(v);
        }
        out
    }

    /// The triangle's barycentrics (`committed`: the committed hit's), in block `c`.
    fn query_barycentrics(&mut self, c: usize, rq: V, committed: bool) -> [V; 2] {
        let f32t = self.s.t.f32;
        let op = if committed { 194 } else { 193 };
        let (i, j) = (self.s.m.i8(0), self.s.m.i8(1));
        let bi = self.s.op(c, "rayQuery_StateVector.f32", Attr::ReadOnly, f32t, op, &[rq, i]);
        let bj = self.s.op(c, "rayQuery_StateVector.f32", Attr::ReadOnly, f32t, op, &[rq, j]);
        [bi, bj]
    }

    /// The hit kind of a triangle hit: 0xFE front face, 0xFF back face.
    fn hit_kind(&mut self, c: usize, front: V) -> V {
        let (f, k) = (self.s.m.i32(0xFE), self.s.m.i32(0xFF));
        self.s.m.select(c, front, f, k)
    }

    /// At P', under the guard: the candidate registers and the candidate's field registers.
    fn ray_candidate(&mut self, inst: &Inst, b: usize, i: usize, s: Synthetic, site: &sites::Site) -> Result<(), Why> {
        let body = site.body.as_ref().ok_or("a candidate at a site without a body")?;
        let (rq, _) = self.open_query(s)?;
        let (i1, f32t) = (self.s.t.i1, self.s.t.f32);
        let guard = self.guard(b, i)?;
        let gate = self.begin_guarded(guard);
        let c = self.cur;
        let zero = self.s.m.i32(0);
        let t = self.s.op(c, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 199, &[rq]);
        let front = self.s.op(c, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1, 191, &[rq]);
        let bary = body
            .candidates
            .iter()
            .any(|o| matches!(o.1, Meaning::BaryI | Meaning::BaryJ))
            .then(|| self.query_barycentrics(c, rq, false));
        let mut regs = Vec::new();
        let mut values = Vec::new();
        for &(reg, meaning) in body.candidates {
            let v = match meaning {
                Meaning::T => self.as_int(t),
                Meaning::HitKind => self.hit_kind(c, front),
                Meaning::Hit | Meaning::Instance => self.s.m.i32(1),
                Meaning::BaryI | Meaning::BaryJ => {
                    let [bi, bj] = bary.ok_or("barycentrics not read")?;
                    self.as_int(if meaning == Meaning::BaryI { bi } else { bj })
                }
                Meaning::Zero => zero,
                Meaning::CommittedTOrEntry => return Err("a candidate register the query cannot give"),
            };
            regs.push(Reg::V(reg));
            values.push((v, zero));
        }
        for (reg, v) in s.candidate_fields().into_iter().zip(self.query_fields(c, rq, false)) {
            regs.push(reg);
            values.push((v, zero));
        }
        let out = self.end_guarded(gate, &values);
        for (reg, v) in regs.into_iter().zip(out) {
            self.write_placed(inst, reg, v, guard);
        }
        Ok(())
    }

    /// At J: `CommitNonOpaqueTriangleHit` where the decision register holds the commit
    /// value, under J's guard.
    fn ray_commit(&mut self, inst: &Inst, b: usize, i: usize, s: Synthetic, site: &sites::Site) -> Result<(), Why> {
        let body = site.body.as_ref().ok_or("a commit at a site without a body")?;
        let (rq, _) = self.open_query(s)?;
        let void = self.s.t.void;
        let guard = self.guard(b, i)?;
        let d = inst.read(Reg::V(body.decision)).ok_or("an unread decision register")?;
        let d = self.i32_of(d)?;
        let c = self.cur;
        let (p, value) = match body.commit {
            sites::Commit::Eq(k) => (pred::EQ, k),
            sites::Commit::Ne(k) => (pred::NE, k),
        };
        let want = self.s.m.i32(value);
        let yes = self.s.m.cmp(c, p, d, want);
        let yes = match guard {
            Some(g) => self.s.m.bin(c, Bin::And, g, yes),
            None => yes,
        };
        let (commit, join) = (self.s.m.new_block(), self.s.m.new_block());
        self.s.m.terminate(c, Term::CondBr(yes, commit, join));
        self.s.op(commit, "rayQuery_CommitNonOpaqueTriangleHit", Attr::NoUnwind, void, 182, &[rq]);
        self.s.m.terminate(commit, Term::Br(join));
        self.cur = join;
        Ok(())
    }

    /// At X', under the guard: the outputs and the committed field registers from the
    /// committed hit, in lanes that traced; a miss elsewhere.
    fn ray_committed(&mut self, inst: &Inst, b: usize, i: usize, s: Synthetic, site: &sites::Site) -> Result<(), Why> {
        let (rq, traced) = self.open_query(s)?;
        let (i1, i32t, f32t) = (self.s.t.i1, self.s.t.i32, self.s.t.f32);
        let guard = self.guard(b, i)?;
        let c = self.cur;
        let run = match guard {
            Some(g) => self.s.m.bin(c, Bin::And, g, traced),
            None => traced,
        };
        let gate = self.begin_guarded(Some(run));
        let d = self.cur;
        let status = self.s.op(d, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 184, &[rq]);
        // (COMMITTED_TRIANGLE_HIT)
        let one = self.s.m.i32(1);
        let hit = self.s.m.cmp(d, pred::EQ, status, one);
        let t = self.s.op(d, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 200, &[rq]);
        let front = self.s.op(d, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1, 192, &[rq]);
        let needs_bary = site.outputs.iter().any(|o| matches!(o.1, Meaning::BaryI | Meaning::BaryJ));
        let bary = needs_bary.then(|| self.query_barycentrics(d, rq, true));
        let fields = self.query_fields(d, rq, true);
        // (the triangle's corners, for a site that reads them: [`Self::committed_corners`])
        let extra = if s.extra != 0 { self.committed_corners(s, site, rq, hit)? } else { Vec::new() };
        let (fls, zero, no_t) = (self.s.m.bool(false), self.s.m.i32(0), self.s.m.f32(0));
        let mut values = vec![(hit, fls), (t, no_t), (front, fls)];
        values.extend(bary.iter().flatten().map(|&v| (v, no_t)));
        values.extend(fields.iter().map(|&v| (v, zero)));
        let no_gate = self.s.m.i32(NO_CORNERS);
        values.extend(extra.iter().enumerate().map(|(k, &v)| (v, if k == 0 { no_gate } else { zero })));
        let out = self.end_guarded(gate, &values);
        let j = self.cur;
        let (hit, t, front) = (out[0], self.as_int(out[1]), out[2]);
        let bary: Vec<V> = out[3..3 + 2 * usize::from(needs_bary)].iter().map(|&v| self.as_int(v)).collect();
        let at = 3 + 2 * usize::from(needs_bary);
        let fields: Vec<V> = out[at..at + fields.len()].iter().map(|&v| self.s.m.select(j, hit, v, zero)).collect();
        let extra: Vec<V> = out[at + fields.len()..].to_vec();
        let kind = self.hit_kind(j, front);
        let (mut regs, mut vals) = (Vec::new(), Vec::new());
        for &(reg, meaning) in site.outputs {
            let at_e = |l: &mut Self| -> Result<V, Why> {
                let v = inst.read(Reg::V(reg)).ok_or("an unread output register")?;
                l.i32_of(v)
            };
            let v = match meaning {
                Meaning::Hit | Meaning::Instance => self.s.m.select(j, hit, one, zero),
                Meaning::Zero => zero,
                Meaning::CommittedTOrEntry => {
                    let e = at_e(self)?;
                    self.s.m.select(j, hit, t, e)
                }
                Meaning::HitKind => {
                    let e = at_e(self)?;
                    self.s.m.select(j, hit, kind, e)
                }
                Meaning::BaryI | Meaning::BaryJ => {
                    let e = at_e(self)?;
                    let v = bary[usize::from(meaning == Meaning::BaryJ)];
                    self.s.m.select(j, hit, v, e)
                }
                Meaning::T => return Err("an output the committed hit cannot give"),
            };
            regs.push(Reg::V(reg));
            vals.push(v);
        }
        regs.extend(s.committed_fields());
        vals.extend(fields.iter().copied());
        regs.extend(s.extra_regs());
        vals.extend(extra.iter().copied());
        for (reg, v) in regs.into_iter().zip(vals) {
            self.write_placed(inst, reg, v, guard);
        }
        Ok(())
    }
    /// The corner field registers of the committed hit (`sites::Field::extra` order), in
    /// `self.cur`, which it leaves in a block of its own: the gate, 1 where the host's
    /// triangle pool holds the committed triangle and else [`NO_CORNERS`]; the three corners
    /// from the pool (0 without them); the committed instance's object-to-world rows.
    ///
    /// The pool and each view's table of copies are raw views the host puts in the bound view
    /// heap, named by user-data dwords ([`USER_RT_POOL`], [`USER_RT_COPIES`]; layout in
    /// `D:/BTA-runs/rt-port-1214/p5/POOL-CONTRACT.md`); a dword of 0 (a host without the pool,
    /// which fills a kind it does not know with 0) and an instance without a copy take the
    /// console's own path for a triangle without corners.
    fn committed_corners(&mut self, s: Synthetic, site: &sites::Site, rq: V, hit: V) -> Result<Vec<V>, Why> {
        let k = sites::view_slot(s.site).ok_or("a ray-query site not in the table")?;
        let (slot, dword) = self.rtas_view(site.view)?;
        let pool = self.host_word(RootType::Other(USER_RT_POOL), 0, 0);
        let copies = self.host_word(RootType::Other(USER_RT_COPIES + k), slot, dword);
        let (i32t, f32t) = (self.s.t.i32, self.s.t.f32);
        let c = self.cur;
        // (CommittedObjectToWorld3x4, row by row)
        let mut rows = Vec::with_capacity(12);
        for r in 0..3 {
            for col in 0..4 {
                let (r, col) = (self.s.m.i32(r), self.s.m.i8(col));
                let x = self.s.op(c, "rayQuery_StateMatrix.f32", Attr::ReadOnly, f32t, 188, &[rq, r, col]);
                rows.push(self.as_int(x));
            }
        }
        // (0 without a committed hit, as the corners)
        let zero = self.s.m.i32(0);
        let rows: Vec<V> = rows.into_iter().map(|x| self.s.m.select(c, hit, x, zero)).collect();
        let has_pool = self.s.m.cmp(c, pred::NE, pool, zero);
        let has_copies = self.s.m.cmp(c, pred::NE, copies, zero);
        let go = self.s.m.bin(c, Bin::And, hit, has_pool);
        let go = self.s.m.bin(c, Bin::And, go, has_copies);
        let (look, join) = (self.s.m.new_block(), self.s.m.new_block());
        self.s.m.terminate(c, Term::CondBr(go, look, join));
        self.cur = look;
        let k = |l: &mut Self, x: u32| l.s.m.i32(x);
        let one = k(self, 1);
        let at_copies = self.s.m.bin(look, Bin::Sub, copies, one);
        let at_pool = self.s.m.bin(look, Bin::Sub, pool, one);
        let copies = self.s.heap_handle_at(look, at_copies, false, false, (11, 0), true);
        let pool = self.s.heap_handle_at(look, at_pool, false, false, (11, 0), true);
        // (CommittedInstanceIndex, CommittedGeometryIndex, CommittedPrimitiveIndex)
        let index = self.s.op(look, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 207, &[rq]);
        let geometry = self.s.op(look, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 209, &[rq]);
        let primitive = self.s.op(look, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 210, &[rq]);
        let load = |l: &mut Self, h: V, byte: V| -> V {
            let (u, mask, align) = (l.s.m.undef(l.s.t.i32), l.s.m.i8(1), l.s.m.i32(4));
            let r = l.s.op(look, "rawBufferLoad.f32", Attr::ReadOnly, l.s.t.res_ret, 139, &[h, byte, u, mask, align]);
            let x = l.s.m.extract(look, r, 0);
            l.as_int(x)
        };
        let four = k(self, 4);
        let at = self.s.m.bin(look, Bin::Mul, index, four);
        // The instance's copy: its dword in words plus 1, 0 none (also past the table's end).
        let word = load(self, copies, at);
        let has_copy = self.s.m.cmp(look, pred::NE, word, zero);
        let copy = self.s.m.bin(look, Bin::Sub, word, one);
        let copy = self.s.m.bin(look, Bin::Mul, copy, four);
        let geometries = load(self, pool, copy);
        let g4 = self.s.m.bin(look, Bin::Mul, geometry, four);
        let firsts = self.s.m.bin(look, Bin::Add, copy, g4);
        let at = self.s.m.bin(look, Bin::Add, firsts, four);
        let first = load(self, pool, at);
        let eight = k(self, 8);
        let at = self.s.m.bin(look, Bin::Add, firsts, eight);
        let next = load(self, pool, at);
        let in_copy = self.s.m.cmp(look, pred::IULT, geometry, geometries);
        let triangles = self.s.m.bin(look, Bin::Sub, next, first);
        let in_geometry = self.s.m.cmp(look, pred::IULT, primitive, triangles);
        let held = self.s.m.bin(look, Bin::And, has_copy, in_copy);
        let held = self.s.m.bin(look, Bin::And, held, in_geometry);
        // The triangle: 36 bytes from the copy's dword G + 2, by its place in the copy.
        let two = k(self, 2);
        let head = self.s.m.bin(look, Bin::Add, geometries, two);
        let head = self.s.m.bin(look, Bin::Mul, head, four);
        let head = self.s.m.bin(look, Bin::Add, copy, head);
        let place = self.s.m.bin(look, Bin::Add, first, primitive);
        let size = k(self, 36);
        let place = self.s.m.bin(look, Bin::Mul, place, size);
        let triangle = self.s.m.bin(look, Bin::Add, head, place);
        let triangle = self.s.m.select(look, held, triangle, zero);
        let mut found = Vec::with_capacity(10);
        let (yes, no) = (k(self, 1), k(self, NO_CORNERS));
        found.push(self.s.m.select(look, held, yes, no));
        for d in 0..9 {
            let off = k(self, 4 * d);
            let at = self.s.m.bin(look, Bin::Add, triangle, off);
            let x = load(self, pool, at);
            found.push(self.s.m.select(look, held, x, zero));
        }
        self.s.m.terminate(look, Term::Br(join));
        self.cur = join;
        let no = k(self, NO_CORNERS);
        let mut out = Vec::with_capacity(usize::from(sites::EXTRA_REGS));
        for (n, &v) in found.iter().enumerate() {
            let phi = self.s.m.phi(join, i32t);
            self.s.m.set_phi(phi, vec![(v, look), (if n == 0 { no } else { zero }, c)]);
            out.push(phi);
        }
        out.extend(rows);
        Ok(out)
    }
}
