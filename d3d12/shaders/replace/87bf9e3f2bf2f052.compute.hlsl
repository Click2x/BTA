// BTA (bta-vodka-ports, 18 Dec 2026): a replacement written here, by hand, from the console listing
// of the program (`translate_cdxil`'s `.s`) and from our translation of it. Not from VODKA 0.7.0, which
// has no form of this program; only `bta_views.hlsli` is shared with the ported files. GPL-3.0-or-later.
//
// 87bf9e3f2bf2f052, compute: CS_BatchCullPreSkinnedMeshlets_ParaboloidShadows.
// One group of 128 threads culls one meshlet of a pre-skinned mesh for a paraboloid shadow view: thread
// t transforms vertex min(t, last), the group asks whether any vertex passes the view's tests, whether
// the meshlet's box is hidden behind the depth pyramid, and whether any triangle faces the view; thread
// 0 then appends the meshlet to the view's list (one atomic add, one store).
//
// Interface (the translation's; scripts/replace-check.py holds the two together):
// - b0 space0, user data: dword 4 the table, 5 the view's switches and list stride, 6 the heap slot of
//   the batch buffer, 7 and 8 the heap slots of the two vertex buffers
// - t255 space1, the host's strides by heap slot: tells a buffer view (not 0) from a constant buffer
//   at a slot the program picks itself; scalar loads take whichever is there, lane loads are raw
// - table +0 raw (the pyramid's size at 68), +32 raw (the view: record bases, two matrices, sphere,
//   planes), +64 Texture2D (the depth pyramid), +96 RWBuffer<float4> (the list), +128 RW raw (its counts)
// - heap: the batch buffer (slot of dword 6), the mesh buffer (slot from the batch record), a vertex
//   buffer (slot of dword 7 or 8)
//
// What is the console's, kept operation for operation (addresses of the listing):
// - every load and its address arithmetic (0x38-0x1ec), the three vertex formats (0x1f4-0x35c)
// - the float arithmetic in the console's order with the translation's forms: v_mul_legacy as a product
//   that is 0 when either factor is 0, v_fma and v_fmac as mad, v_min and v_max as min and max that
//   take -0 below +0, v_log and v_exp as log2 and exp2, v_rcp as 1/x, v_cvt_i32 as a plain cast
// - the plane loop's cap of 4096 turns is the translation's, not the console's
// - gather4 at a level (0xef0-0x1064) as the translation makes it: four loads at the level, texel
//   floor(u w - 0.5) + offset and the next one, each clamped to the level
// - the atomic add and the store (0x1234, 0x1244): same buffer, same offset, same values
//
// What is ours:
// - Group memory. The console keeps dword 0 for the two group flags, 128 x 12 bytes of positions, and
//   2 x 64 x 12 bytes for a pairwise min and max tree of seven levels with a barrier each (0x778-0xcd8).
//   Here: the flags, the positions (clip x, y, w: what the console's holds when the triangles read it,
//   0x4c4 or 0xd10), and five dwords of bounds kept by atomic min and max on the floats as ordered
//   integers (min x, y; max x, y, z; the tree's min z is never read, 0xcec-0xd00). A min over the same
//   128 values in another order is the same value: min and max as the translation makes them are a
//   total order with NaN left out; when every value is NaN the result is a NaN, of another payload,
//   and what follows (0xd28 on) does not tell payloads apart.
// - Threads past the last vertex repeat it on the console (0x110). Here they compute nothing: their
//   flag and bounds are those of thread `last`, and a triangle index past the last vertex reads `last`.
// - Three barriers for sixteen: after thread 0 clears, after the visibility flag, and before thread 0's
//   verdict. The depth test (0xce4-0x10a4) is the same for every thread on the console (its inputs are
//   the group's bounds and constants; the v_readfirstlane values are the same in every lane), so thread
//   0 alone makes it here; the facing flag is gathered whether or not the depth test passes, and thread
//   0 asks for both. The store happens under the same conditions.
// - Group memory is not read after the program; what it holds at the end differs.
//
// Counts (dxc -dumpbin): the translation 3,568 IR lines (capped; 3,574 twins) and 15 barrier calls; this
// file's are in the README.

cbuffer UserData : register(b0, space0)
{
    uint4 ud[3];
};

#include "bta_views.hlsli"

// The host's strides by heap slot (leonida-shader `SLOT_STRIDES`): dword i is not 0 in its low 30 bits
// when slot i holds a buffer view.
ByteAddressBuffer t_strides : register(t255, space1);

static const uint STRIDES_LAST = 2097151u;
static const uint STRIDE_BITS = 1073741823u;

// A table's descriptor at byte `at`: its slot, clamped.
uint table_slot(uint table, uint at)
{
    return min((table + at) >> 5u, BTA_NULL_SLOT);
}

// The dword at byte `at` of its row of 16 bytes, as the translation picks it.
uint dword_of(uint4 row, uint at)
{
    const uint k = (at >> 2u) & 3u;
    return select(k == 3u, row.w, select(k == 2u, row.z, select(k == 1u, row.y, row.x)));
}

// A buffer at a heap slot the program picks: as raw bytes when the host says a buffer view is there,
// as a constant buffer otherwise (lower.rs, "A buffer the program picks from the view heap").
struct PickedBytes
{
    uint index; // the heap index: the slot clamped, its raw twin where there are twins
    bool raw;

    uint Load(uint at)
    {
        if (raw)
        {
            ByteAddressBuffer b = ResourceDescriptorHeap[index];
            return b.Load(at);
        }
        ConstantBuffer<BtaRows> c = ResourceDescriptorHeap[index];
        return dword_of(c.row[at >> 4u], at);
    }
    uint2 Load2(uint at)
    {
        if (raw)
        {
            ByteAddressBuffer b = ResourceDescriptorHeap[index];
            return b.Load2(at);
        }
        ConstantBuffer<BtaRows> c = ResourceDescriptorHeap[index];
        uint a1 = at + 4u;
        return uint2(dword_of(c.row[at >> 4u], at), dword_of(c.row[a1 >> 4u], a1));
    }
    uint4 Load4(uint at)
    {
        if (raw)
        {
            ByteAddressBuffer b = ResourceDescriptorHeap[index];
            return b.Load4(at);
        }
        ConstantBuffer<BtaRows> c = ResourceDescriptorHeap[index];
        uint a1 = at + 4u, a2 = at + 8u, a3 = at + 12u;
        return uint4(dword_of(c.row[at >> 4u], at), dword_of(c.row[a1 >> 4u], a1),
                     dword_of(c.row[a2 >> 4u], a2), dword_of(c.row[a3 >> 4u], a3));
    }
    // A lane load (buffer_load_dword): raw whatever the host says.
    uint LoadRaw(uint at)
    {
        ByteAddressBuffer b = ResourceDescriptorHeap[index];
        return b.Load(at);
    }
};

PickedBytes picked(uint slot)
{
    slot = (slot << 5u) >> 5u;
    PickedBytes p;
    p.index = min(slot, BTA_NULL_SLOT) | BTA_RAW_TWINS;
    p.raw = (t_strides.Load(min(slot, STRIDES_LAST) << 2u) & STRIDE_BITS) != 0u;
    return p;
}

// v_mul_legacy_f32: 0 when either factor is 0.
float ml(float a, float b)
{
    return select(or(a == 0.0f, b == 0.0f), 0.0f, a * b);
}
float4 ml(float4 a, float b)
{
    return select(or(a == 0.0f, (b == 0.0f).xxxx), (0.0f).xxxx, a * b);
}

// v_min_f32 and v_max_f32 as the translation makes them: of two zeros, min is -0 if either is, max is
// +0 if either is.
float cmin(float a, float b)
{
    uint o = asuint(a) | asuint(b);
    return select((o & 0x7fffffffu) == 0u, asfloat(o), min(a, b));
}
float cmax(float a, float b)
{
    uint o = asuint(a) | asuint(b);
    return select((o & 0x7fffffffu) == 0u, asfloat(asuint(a) & asuint(b)), max(a, b));
}

// A float as an integer that orders as the float does, -0 below +0. A NaN takes `nan`: the value that
// loses (min: all ones; max: 0).
uint ordered(float f, uint nan)
{
    uint b = asuint(f);
    uint k = b ^ (uint(int(b) >> 31) | 0x80000000u);
    return select((b & 0x7fffffffu) > 0x7f800000u, nan, k);
}
// And back. All ones gives 0x7fffffff and 0 gives 0xffffffff: NaN, when every value was.
float unordered(uint k)
{
    return asfloat(select((k & 0x80000000u) != 0u, k ^ 0x80000000u, ~k));
}

groupshared uint g_flags;      // bit 0: a vertex passes the view's tests; bit 1: a triangle faces the view
groupshared float g_pos[384];  // per vertex: clip x, y, w
groupshared uint g_min[2];     // the least x and y after the divide, as `ordered`
groupshared uint g_max[3];     // the greatest x, y and z

// image_gather4_l with an offset, as the translation makes it: x (u0, v1), y (u1, v1), z (u1, v0), w (u0, v0).
float4 gather_level(Texture2D<float4> pyramid, float u, float v, float lod, float ox, float oy)
{
    uint mip = (uint)round(max(lod, 0.0f));
    uint w, h, levels;
    pyramid.GetDimensions(mip, w, h, levels);
    float fw = (float)w;
    float wl = fw - 1.0f;
    float x = floor(u * fw - 0.5f) + ox;
    int x0 = (int)min(max(x, 0.0f), wl);
    int x1 = (int)min(max(x + 1.0f, 0.0f), wl);
    float fh = (float)h;
    float hl = fh - 1.0f;
    float y = floor(v * fh - 0.5f) + oy;
    int y0 = (int)min(max(y, 0.0f), hl);
    int y1 = (int)min(max(y + 1.0f, 0.0f), hl);
    return float4(pyramid.Load(int3(x0, y1, mip)).x, pyramid.Load(int3(x1, y1, mip)).x,
                  pyramid.Load(int3(x1, y0, mip)).x, pyramid.Load(int3(x0, y0, mip)).x);
}

// One of the three later gathers (0xf48, 0xfc4, 0x103c): the texels the box reaches, with what is known.
float gather_more(Texture2D<float4> pyramid, float u, float v, float lod, float ox, float oy, bool wide, bool tall, float nearest)
{
    float4 g = gather_level(pyramid, u, v, lod, ox, oy);
    float a = select(wide, g.z, nearest);
    float b = select(and(tall, wide), g.y, nearest);
    float c = select(tall, g.x, nearest);
    a = cmin(a, g.w);
    c = cmin(c, b);
    return cmin(cmin(nearest, c), a);
}

[numthreads(128, 1, 1)]
void main(uint3 gid : SV_GroupID, uint tid : SV_GroupIndex)
{
    const uint table = ud[1].x;
    const uint view_bits = ud[1].y;

    // 0x3c-0x78: the view's constants and this group's batch word.
    BtaBytes view;
    view.slot = table_slot(table, 32u);
    view.constants = false;
    const uint4 c0 = view.Load4(0u);
    PickedBytes batch = picked(ud[1].z);
    const uint word = batch.Load(c0.z + (gid.x << 2u));
    const uint meshlet = word >> 16u;

    // 0x84-0x1bc: the batch record, the mesh's header, the meshlet's record.
    const uint record_at = c0.x + (word & 0xffffu) * 24u;
    const uint2 rec = batch.Load2(record_at);
    const uint2 rec3 = batch.Load2(record_at + 12u);
    const uint mesh_bits = rec.x >> 24u;
    PickedBytes mesh = picked(rec.x & 0x00ffffffu);
    const uint2 m = mesh.Load2((meshlet << 4u) | 12u);
    const uint2 head = mesh.Load2(0u);
    const uint last = m.x & 0x7fu;
    const uint lists_at = ((head.x << 4u) & 0x001ffff0u) | 12u;
    const uint indices_at = lists_at + (head.y << 2u) + ((((m.x << 2u) & 0x10000u) | (m.y & 0xffffu)) << 1u);
    const uint triangles = ((m.x >> 7u) & 0x7fu) + 1u;
    const uint triangles_at = ((m.x << 1u) & 0x10000u) | (m.y >> 16u);
    const uint packed10 = rec3.x & 0x10000000u;
    const uint floats = rec3.x & 0x20000000u;
    const uint second = rec3.x & 0x03000000u;
    const uint vertices_at = (rec3.x << 4u) & 0x0ffffff0u;
    const uint vertex_bytes = select(floats == 0u, ((packed10 >> 26u) ^ 4u) + 4u, 12u);
    const uint list_first = rec3.y & 0x000fffffu;
    const uint list_row = (rec3.y >> 20u) & 0x3ffu;
    const bool depth_test = (mesh_bits & 4u) != 0u;
    const bool facing_test = (mesh_bits & 1u) == 1u;

    // 0x444: thread 0 clears the group's flags (and, ours, the bounds).
    if (tid == 0u)
    {
        g_flags = 0u;
        g_min[0] = 0xffffffffu;
        g_min[1] = 0xffffffffu;
        g_max[0] = 0u;
        g_max[1] = 0u;
        g_max[2] = 0u;
    }

    uint seen = 0u;
    uint min_x = 0xffffffffu, min_y = 0xffffffffu, max_x = 0u, max_y = 0u, max_z = 0u;
    if (tid <= last)
    {
        // 0x1a0-0x1bc: the instance's transform (three rows of the batch buffer).
        const uint transform_at = c0.y + (rec.y & 0x00ffffffu) * 48u;
        const float4 t0 = asfloat(batch.Load4(transform_at));
        const float4 t1 = asfloat(batch.Load4(transform_at + 16u));
        const float4 t2 = asfloat(batch.Load4(transform_at + 32u));

        // 0x110-0x1ec: this thread's vertex index, 16 bits of the mesh buffer.
        const uint index_at = (tid << 1u) + indices_at;
        const uint pair = mesh.LoadRaw(index_at & 0x7ffffffcu);
        const uint index = select(((index_at >> 1u) & 1u) == 1u, pair >> 16u, pair & 0xffffu);
        const uint vertex_at = index * vertex_bytes + vertices_at + 32u;

        // 0x1f4-0x35c: the position, in one of three formats; all ones is no vertex.
        const uint vertex_slot = (select(second == 0u, ud[1].w, ud[2].x) << 5u) >> 5u;
        ByteAddressBuffer vertices = ResourceDescriptorHeap[min(vertex_slot, BTA_NULL_SLOT) | BTA_RAW_TWINS];
        float3 p;
        bool none;
        if (floats != 0u)
        {
            const uint3 r = vertices.Load3(vertex_at);
            p = asfloat(r);
            none = (r.x & r.y & r.z) == 0xffffffffu;
        }
        else if (packed10 != 0u)
        {
            const uint r = vertices.Load(vertex_at);
            const float k = asfloat(0x3bc0300cu);
            p.x = mad(k, (float)(r & 0x3ffu), -3.0f);
            p.y = mad(k, (float)((r >> 10u) & 0x3ffu), -3.0f);
            p.z = mad(k, (float)((r >> 20u) & 0x3ffu), -3.0f);
            none = r == 0xffffffffu;
        }
        else
        {
            const uint2 r = vertices.Load2(vertex_at);
            const float k = asfloat(0x34c00001u);
            p.x = mad(k, (float)(r.x >> 8u), -3.0f);
            p.y = mad(k, (float)((r.x & 0xffu) | ((r.y & 0xffffu) << 8u)), -3.0f);
            p.z = mad(asfloat(0x38c000c0u), (float)(r.y >> 16u), -3.0f);
            none = (r.x & r.y) == 0xffffffffu;
        }
        p = select(none.xxx, (0.0f).xxx, p);

        // 0x384-0x3b8: to the world.
        const float wx = t0.w + mad(t2.x, p.z, mad(t1.x, p.y, ml(t0.x, p.x)));
        const float wy = t1.w + mad(t2.y, p.z, mad(t1.y, p.y, ml(t0.y, p.x)));
        const float wz = t2.w + mad(t2.z, p.z, mad(t1.z, p.y, ml(t0.z, p.x)));

        // 0x3bc-0x440: through the view's two matrices (bytes 12 and 76 of its constants).
        const float4 a0 = asfloat(view.Load4(12u));
        const float4 a1 = asfloat(view.Load4(28u));
        const float4 a2 = asfloat(view.Load4(44u));
        const float4 a3 = asfloat(view.Load4(60u));
        const float4 e = a3 + mad(a2, wz, mad(a1, wy, ml(a0, wx)));
        const float4 b0 = asfloat(view.Load4(76u));
        const float4 b1 = asfloat(view.Load4(92u));
        const float4 b2 = asfloat(view.Load4(108u));
        const float4 b3 = asfloat(view.Load4(124u));
        const float4 clip = mad(b3, e.w, mad(b2, e.z, mad(b1, e.y, ml(b0, e.x))));

        // 0x458-0x494: the divide.
        const float rw = 1.0f / clip.w;
        const float nx = ml(clip.x, rw);
        const float ny = ml(clip.y, rw);
        const float nz = ml(clip.z, rw);

        // 0x4c4, 0xd10: the triangles read clip x, y and w.
        g_pos[tid * 3u] = clip.x;
        g_pos[tid * 3u + 1u] = clip.y;
        g_pos[tid * 3u + 2u] = clip.w;

        // 0x4b8-0x51c: inside the view's sphere.
        seen = 1u;
        if ((view_bits & 0x10000000u) != 0u)
        {
            const float4 sphere = asfloat(view.Load4(244u));
            if (!(sphere.w <= 0.0f))
            {
                const float dy = wy - sphere.y;
                const float dx = wx - sphere.x;
                const float dz = wz - sphere.z;
                const float d = sqrt(mad(dz, dz, mad(dx, dx, ml(dy, dy))));
                seen = select(d < abs(sphere.w), 1u, 0u);
            }
        }
        // 0x524-0x598: in front of every plane of the view.
        if ((view_bits & 0x08000000u) != 0u)
        {
            const uint planes = view.Load(452u);
            if (planes != 0u)
            {
                uint i = 0u;
                do
                {
                    const float4 plane = asfloat(view.Load4(260u + (i << 4u)));
                    const float d = mad(plane.x, wx, mad(plane.y, wy, mad(plane.z, wz, plane.w)));
                    seen = select(and(seen != 0u, 0.0f <= d), 1u, 0u);
                    i += 1u;
                } while (i < planes && i < 4096u);
            }
        }
        // 0x59c-0x5e0: inside the unit square, in front.
        if ((mesh_bits & 2u) != 0u)
        {
            seen = select(and(and(seen != 0u, abs(nx) < 1.0f), and(abs(ny) < 1.0f, 0.0f < nz)), 1u, 0u);
        }

        // 0x7c4-0x814: what the tree's leaves take, after the divide.
        min_x = ordered(nx, 0xffffffffu);
        min_y = ordered(ny, 0xffffffffu);
        max_x = ordered(nx, 0u);
        max_y = ordered(ny, 0u);
        max_z = ordered(nz, 0u);
    }

    GroupMemoryBarrierWithGroupSync();

    // 0x5f4: any vertex.
    const bool wave_seen = WaveActiveAnyTrue(seen != 0u);
    if (WaveIsFirstLane() && wave_seen)
    {
        InterlockedOr(g_flags, 1u);
    }

    GroupMemoryBarrierWithGroupSync();

    // 0x604-0x618
    if ((g_flags & 1u) == 0u)
    {
        return;
    }

    // 0x778-0xcd8: the meshlet's box (only where the depth test reads it).
    if (depth_test)
    {
        const uint k0 = WaveActiveMin(min_x);
        const uint k1 = WaveActiveMin(min_y);
        const uint k2 = WaveActiveMax(max_x);
        const uint k3 = WaveActiveMax(max_y);
        const uint k4 = WaveActiveMax(max_z);
        if (WaveIsFirstLane())
        {
            InterlockedMin(g_min[0], k0);
            InterlockedMin(g_min[1], k1);
            InterlockedMax(g_max[0], k2);
            InterlockedMax(g_max[1], k3);
            InterlockedMax(g_max[2], k4);
        }
    }

    // 0x63c-0x734, 0x10c8-0x11c0: any triangle facing the view.
    if (facing_test)
    {
        bool facing = false;
        if (tid < triangles)
        {
            const uint tri = mesh.LoadRaw(((triangles_at + tid) << 2u) + lists_at);
            const uint i0 = min(tri & 0x7fu, last) * 3u;
            const uint i1 = min((tri >> 7u) & 0x7fu, last) * 3u;
            const uint i2 = min((tri >> 14u) & 0x7fu, last) * 3u;
            const float p0x = g_pos[i0], p0y = g_pos[i0 + 1u], p0w = g_pos[i0 + 2u];
            const float p1x = g_pos[i1], p1y = g_pos[i1 + 1u], p1w = g_pos[i1 + 2u];
            const float p2x = g_pos[i2], p2y = g_pos[i2 + 1u], p2w = g_pos[i2 + 2u];
            const float c1 = mad(p2w, p1x, -ml(p2x, p1w));
            const float c2 = mad(p2y, p1x, -ml(p2x, p1y));
            const float c3 = mad(p2w, p1y, -ml(p2y, p1w));
            const float det = mad(c3, p0x, mad(c2, p0w, -ml(c1, p0y)));
            facing = 0.0f < det;
        }
        const bool wave_facing = WaveActiveAnyTrue(facing);
        if (WaveIsFirstLane() && wave_facing)
        {
            InterlockedOr(g_flags, 2u);
        }
    }

    if (depth_test || facing_test)
    {
        GroupMemoryBarrierWithGroupSync();
    }

    // 0x764-0x770, 0x11f0-0x11fc: thread 0 alone goes on.
    if (tid != 0u)
    {
        return;
    }
    if (facing_test && (g_flags & 2u) == 0u)
    {
        return;
    }

    // 0xce4-0x10ac: the box against the depth pyramid.
    if (depth_test)
    {
        const float lo_x = unordered(g_min[0]);
        const float lo_y = unordered(g_min[1]);
        const float hi_x = unordered(g_max[0]);
        const float hi_y = unordered(g_max[1]);
        const float hi_z = unordered(g_max[2]);

        BtaBytes frame;
        frame.slot = table_slot(table, 0u);
        frame.constants = false;
        const float2 size = asfloat(frame.Load2(68u));

        const float top = mad(lo_y, -0.5f, 0.5f);
        const float sx = exp2(floor(log2(ml(size.x, 0.5f))));
        const float x0 = floor(ml(sx, mad(lo_x, 0.5f, 0.5f)));
        const float sy = exp2(floor(log2(ml(size.y, 0.5f))));
        const float y0 = floor(ml(sy, mad(hi_y, -0.5f, 0.5f)));
        const float y1 = ceil(ml(sy, top));
        const float x1 = ceil(ml(sx, mad(hi_x, 0.5f, 0.5f)));
        const float tall = y1 - y0;
        const float wide = x1 - x0;
        const float lod1 = cmax(0.0f, -1.0f + ceil(log2(cmax(wide, tall))));
        const float lod0 = cmax(0.0f, -1.0f + lod1);

        // 0xdb8-0xe74: the finer level when the box is at most four texels there.
        float lod = lod0;
        float scale = exp2(-lod0);
        int left = (int)floor(ml(scale, x0));
        int w = (int)ceil(ml(scale, x1)) - left;
        int up = (int)floor(ml(scale, y0));
        int h = (int)ceil(ml(scale, y1)) - up;
        if (!(w < 5 && h < 5))
        {
            lod = lod1;
            scale = exp2(-lod1);
            left = (int)floor(ml(scale, x0));
            w = (int)ceil(ml(scale, x1)) - left;
            up = (int)floor(ml(scale, y0));
            h = (int)ceil(ml(scale, y1)) - up;
        }

        // 0xe78-0xec8
        const float u = ml(0.5f + (float)left, 1.0f / floor(ml(scale, sx)));
        const float v = ml(0.5f + (float)up, 1.0f / floor(ml(scale, sy)));

        Texture2D<float4> pyramid = ResourceDescriptorHeap[table_slot(table, 64u)];
        float nearest = 1.0f;
        // 0xecc-0xf2c
        if (w > 0 && h > 0)
        {
            const float4 g = gather_level(pyramid, u, v, lod, 0.0f, 0.0f);
            float a = select(w > 1, g.z, 1.0f);
            float b = select(and(h > 1, w > 1), g.y, 1.0f);
            float c = select(h > 1, g.x, 1.0f);
            a = cmin(a, g.w);
            c = cmin(c, b);
            nearest = cmin(cmin(c, a), 1.0f);
        }
        // 0xf34-0xfa8
        if (w > 2 && h > 0)
        {
            nearest = gather_more(pyramid, u, v, lod, 2.0f, 0.0f, w > 3, h > 1, nearest);
        }
        // 0xfb0-0x1028
        if (w > 0 && h > 2)
        {
            nearest = gather_more(pyramid, u, v, lod, 0.0f, 2.0f, w > 1, h > 3, nearest);
        }
        // 0x1030-0x109c
        if (w > 2 && h > 2)
        {
            nearest = gather_more(pyramid, u, v, lod, 2.0f, 2.0f, w > 3, h > 3, nearest);
        }
        // 0x10a4
        if (!(hi_z >= nearest))
        {
            return;
        }
    }

    // 0x1200-0x1244: one more in the view's list.
    RWByteAddressBuffer counts = bta_rw_raw((table + 128u) >> 5u);
    uint before;
    counts.InterlockedAdd(list_row * (view_bits & 0x03ffffffu), 1u, before);
    RWBuffer<float4> list = ResourceDescriptorHeap[table_slot(table, 96u)];
    list[list_first + before] = asfloat(meshlet).xxxx;
}
