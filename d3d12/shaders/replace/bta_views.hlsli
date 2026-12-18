// BTA: how a replacement from VODKA 0.7.0 (shaders/replace, GPL-3.0-or-later) reads its views on
// this runtime. VODKA's files bind the interface of VODKA's translation; a file ported here binds
// the interface of OUR translation of the same program instead, and this header is the whole of
// the difference, so that a ported file's body stays VODKA's text (README.md beside this file).
//
//   VODKA 0.7.0                                         here (leonida-shader, emit/lower.rs)
//   -------------------------------------------------   ------------------------------------------
//   table dword ud: byte offset of the table's list     table dword ud: the table's first view-heap
//   in t252 times 8; the view of the descriptor at      slot times 32; the view of the descriptor at
//   byte b is at the slot in dword (ud + b) / 32 of     byte b is at slot (ud + b) / 32, clamped to
//   t252, clamped to the null slot 999,999              the null slot BTA_NULL_SLOT
//   a raw buffer view: that slot, begun on 16 bytes,    a raw buffer view: the slot's raw twin, slot
//   the bytes before the console's start in t253        | BTA_RAW_TWINS, begun where the console's is
//   a table's constants: raw bytes of the view at the   a table's constants: the constant buffer view
//   slot, or of the heap view at slot 606,783 from      at the slot itself (rows of 16 bytes)
//   the offset in the dword when its top bit is set
//   typed buffers and textures: the slot                the same
//   Other(260), the first group of a dispatch's part    none: a dispatch is not split, the dword is 0
//
// So t252 read at dword d gives d (`t_tables` below), t253 gives 0 (`t_shifts`), no list dword has
// the top bit, and a `ByteAddressBuffer` VODKA opens is a `BtaBytes`: constants or the raw twin.
//
// The two numbers are the host's (leonida-gpu `descriptor::host::probe_view_limit`), and there are two
// hosts, so every replacement is compiled twice (scripts/build-replacements.py):
//   capped (the default here): a card that caps view heaps at 1,000,000 views (NVIDIA): the null slot
//     is 999,999 and there are no raw twins: a buffer read as raw bytes is read at its own slot.
//   twins (-D BTA_LAYOUT_TWINS): a card that takes heaps of 2^22 views: the null slot is 2,097,151 and
//     the raw view of the buffer at a slot is at slot | 2,097,152.
// A compiled replacement is used only on a host whose translations hold the same two
// (`leonida_shader::emit::host_settings`), and never with constants read as raw bytes
// (`LEONIDA_PORT_CBV=1`); `leonida-gpu/src/shader_replace.rs` picks by them.

#ifndef BTA_VIEWS_INCLUDED
#define BTA_VIEWS_INCLUDED

#ifdef BTA_LAYOUT_TWINS
static const uint BTA_NULL_SLOT = 2097151u;   // the view heap's null slot: every index is clamped to it
static const uint BTA_RAW_TWINS = 2097152u;   // slot | this: the raw view of the buffer at the slot
#else
static const uint BTA_NULL_SLOT = 999999u;
static const uint BTA_RAW_TWINS = 0u;         // none: the slot itself
#endif

// VODKA's Other(260), the first group in x of this part of a dispatch: here a dispatch runs whole.
static const uint BTA_GROUP_BASE = 0u;

// VODKA's t252 (`SLOT_TABLES`): here the dword index is the slot.
struct BtaTableLists
{
    uint unused;
    uint  Load(uint at)  { return at >> 2u; }
    uint2 Load2(uint at) { uint d = at >> 2u; return uint2(d, d + 1u); }
    uint3 Load3(uint at) { uint d = at >> 2u; return uint3(d, d + 1u, d + 2u); }
    uint4 Load4(uint at) { uint d = at >> 2u; return uint4(d, d + 1u, d + 2u, d + 3u); }
};
static const BtaTableLists t_tables = { 0u };

// VODKA's t253 (`SLOT_SHIFTS`): here a raw twin begins where the console's view does.
struct BtaShifts
{
    uint unused;
    uint Load(uint at) { return 0u; }
};
static const BtaShifts t_shifts = { 0u };

// The rows of a constant buffer view, as the translation reads them (`cbufferLoadLegacy`).
struct BtaRows
{
    uint4 row[4096];
};

// What VODKA reads as the raw bytes of a view: a table's constants (the constant buffer view at
// `slot`) or a raw buffer (the raw twin of `slot`). `slot` is clamped by who makes it.
struct BtaBytes
{
    uint slot;
    bool constants;

    uint Load(uint at)
    {
        if (constants)
        {
            ConstantBuffer<BtaRows> c = ResourceDescriptorHeap[slot];
            return c.row[at >> 4u][(at >> 2u) & 3u];
        }
        ByteAddressBuffer b = ResourceDescriptorHeap[slot | BTA_RAW_TWINS];
        return b.Load(at);
    }
    uint2 Load2(uint at)
    {
        if (constants)
        {
            return uint2(Load(at), Load(at + 4u));
        }
        ByteAddressBuffer b = ResourceDescriptorHeap[slot | BTA_RAW_TWINS];
        return b.Load2(at);
    }
    uint3 Load3(uint at)
    {
        if (constants)
        {
            return uint3(Load(at), Load(at + 4u), Load(at + 8u));
        }
        ByteAddressBuffer b = ResourceDescriptorHeap[slot | BTA_RAW_TWINS];
        return b.Load3(at);
    }
    uint4 Load4(uint at)
    {
        if (constants)
        {
            return uint4(Load(at), Load(at + 4u), Load(at + 8u), Load(at + 12u));
        }
        ByteAddressBuffer b = ResourceDescriptorHeap[slot | BTA_RAW_TWINS];
        return b.Load4(at);
    }
};

// The constants of the table descriptor whose list dword (here: slot) is `w`.
BtaBytes bta_constants(uint w)
{
    BtaBytes b;
    b.slot = min(w, BTA_NULL_SLOT);
    b.constants = true;
    return b;
}

// The raw buffer of the table descriptor whose list dword (here: slot) is `w`.
BtaBytes bta_raw(uint w)
{
    BtaBytes b;
    b.slot = min(w, BTA_NULL_SLOT);
    b.constants = false;
    return b;
}

// The writable raw buffer of the table descriptor whose list dword (here: slot) is `w`.
RWByteAddressBuffer bta_rw_raw(uint w)
{
    RWByteAddressBuffer b = ResourceDescriptorHeap[min(w, BTA_NULL_SLOT) | BTA_RAW_TWINS];
    return b;
}

#endif
