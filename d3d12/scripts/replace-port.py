#!/usr/bin/env python3
"""BTA: re-binds a VODKA 0.7.0 replacement shader (shaders/replace/<hash>.compute.hlsl of its
tree, GPL-3.0-or-later) to this runtime's translation interface, mechanically:

    replace-port.py <vodka shaders/replace folder> <hash> [<hash> ...]

writes d3d12/shaders/replace/<hash>.compute.hlsl. Only the binding prelude changes
(bta_views.hlsli says what and why); the body is VODKA's text, with `ByteAddressBuffer` spelt
`BtaBytes`. A file whose prelude is not of the form this script knows is refused: port it by hand.
Check every port with replace-check.py before using it.
"""
import re, sys, pathlib

HERE = pathlib.Path(__file__).resolve().parent.parent / "shaders" / "replace"

NOTE = """// BTA port (bta-vodka-ports) of VODKA 0.7.0's shaders/replace/{name} (skuza-oss/vodka, by skuza,
// with the work it carries from larpcity/larp; GPL-3.0-or-later, as this file is). Re-bound to this
// runtime's translation of the program by scripts/replace-port.py: the view helpers below read our
// interface (bta_views.hlsli); the code after them is VODKA's, unchanged but for `BtaBytes` where it
// had `ByteAddressBuffer` and for what a comment beginning "BTA:" marks. VODKA's own header follows; where it says t252, t253, 999999 or
// Other(260), read bta_views.hlsli.
//
"""

# Changes to VODKA's code itself, per program: (VODKA's text, ours, why). Each is marked in the file.
FIXES = {
    "a25ed0e3d4d521ba": [(
        """    float sum =
        (isnan(nXm) ? centerP : nXm) +
        (isnan(nXp) ? centerP : nXp) +
        (isnan(nYm) ? centerP : nYm) +
        (isnan(nYp) ? centerP : nYp) +
        (isnan(nZm) ? centerP : nZm) +
        (isnan(nZp) ? centerP : nZp);
""",
        """    // BTA: the six neighbours in the console's order of additions (0x22c-0x270: x+ and x-, then y+, y-,
    // z+, z-; VODKA's: x-, x+, y-, y+, z-, z+), so that the sum rounds as the console's.
    float sum =
        (isnan(nXp) ? centerP : nXp) +
        (isnan(nXm) ? centerP : nXm) +
        (isnan(nYp) ? centerP : nYp) +
        (isnan(nYm) ? centerP : nYm) +
        (isnan(nZp) ? centerP : nZp) +
        (isnan(nZm) ? centerP : nZm);
""",
    )],
}


def fail(why):
    raise SystemExit(f"refused: {why}")

def sub1(text, pattern, repl, what, flags=re.S, optional=False, count=1):
    new, n = re.subn(pattern, repl, text, count=count, flags=flags)
    if n == 0 and not optional:
        fail(f"no {what}")
    return new

def port(src: pathlib.Path, name: str) -> str:
    t = src.read_text(encoding="utf-8").replace("\r\n", "\n")
    if "#include" in t:
        fail("it includes other files")
    for word in ("SamplerDescriptorHeap", "RaytracingAccelerationStructure", "space1") :
        if word == "space1":
            continue
        if word in t:
            fail(f"it uses {word}")
    # the registers of VODKA's lists and shifts: ours are the header's stand-ins
    t = sub1(t, r"ByteAddressBuffer t_tables : register\(t252, space1\);\n", '#include "bta_views.hlsli"\n', "t252 declaration", flags=0)
    t = sub1(t, r"ByteAddressBuffer t_shifts : register\(t253, space1\);\n", "", "t253 declaration", flags=0, optional=True)
    if "space1" in t.split("void main", 1)[0].replace("// ", ""):
        pass
    if re.search(r"register\([tub]\d+, space1\)", t):
        fail("it binds another register of space1")
    # the heap's numbers
    t = sub1(t, r"static const uint NULL_VIEW_SLOT\s*= 999999u;", "static const uint NULL_VIEW_SLOT = BTA_NULL_SLOT;", "null slot", flags=0)
    t = sub1(t, r"static const uint HEAP_VIEW_SLOT\s*= 606783u;\n", "", "heap view slot", flags=0)
    t = re.sub(r"static const uint VIEW_TITLE_LIMIT\s*= 606782u;\n", "", t)
    if "VIEW_TITLE_LIMIT" in t:
        fail("it clamps an index it computes to VODKA's title limit")
    # the openers: constants and raw buffers by list dword
    def opener(m):
        kind, word_form, args = m.group("kind"), m.group("word") or "", m.group("args")
        w = "w" if word_form else "table_word(table_base, byte_off)"
        if kind == "cbv":
            return f"BtaBytes open_cbv{word_form}({args})\n{{\n    base_off = 0u;\n    return bta_constants({w});\n}}\n"
        if kind == "raw":
            return f"BtaBytes open_raw{word_form}({args})\n{{\n    base_off = 0u;\n    return bta_raw({w});\n}}\n"
        return f"RWByteAddressBuffer open_rw_raw{word_form}({args})\n{{\n    base_off = 0u;\n    return bta_rw_raw({w});\n}}\n"
    pattern = r"(?:RW)?ByteAddressBuffer open_(?P<kind>cbv|raw|rw_raw)(?P<word>_word)?\((?P<args>[^)]*)\)\n\{\n.*?\n\}\n"
    t, n = re.subn(pattern, opener, t, flags=re.S)
    if n == 0:
        fail("no opener")
    if "HEAP_VIEW_SLOT" in t or "t_shifts.Load" in t.replace("bta_views", ""):
        fail("the heap view or the shifts are used outside the openers")
    head, body = t.split('#include "bta_views.hlsli"\n', 1)
    # the first group of a part of a dispatch (VODKA's Other(260)): none here
    if m := re.search(r"ud\[(\d)\]\.([xyzw]) = USER_GROUP_BASE", head):
        body = body.replace(f"ud[{m.group(1)}].{m.group(2)}", "BTA_GROUP_BASE")
    elif "260" in head or "GROUP_BASE" in t:
        fail("it reads the group base at a dword this script does not find")
    body = re.sub(r"(?<![A-Za-z_])ByteAddressBuffer(?![A-Za-z_])", "BtaBytes", body)
    body = body.replace("RWBtaBytes", "RWByteAddressBuffer")
    # a raw buffer opened in the body without an opener would miss its twin
    for m in re.finditer(r"(RW)?ByteAddressBuffer\s+\w+\s*=\s*ResourceDescriptorHeap", body):
        fail(f"a raw view opened outside the openers: {m.group(0)}")
    for m in re.finditer(r"BtaBytes\s+\w+\s*=\s*ResourceDescriptorHeap", body):
        fail(f"a raw view opened outside the openers: {m.group(0)}")
    for theirs, ours in FIXES.get(name.split(".")[0], []):
        if body.count(theirs) != 1:
            fail("a change to VODKA's code no longer finds its text")
        body = body.replace(theirs, ours)
    return NOTE.format(name=name) + head + '#include "bta_views.hlsli"\n' + body

def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    folder = pathlib.Path(sys.argv[1])
    for h in sys.argv[2:]:
        name = f"{h}.compute.hlsl"
        try:
            text = port(folder / name, name)
        except SystemExit as e:
            print(f"{h}: {e}")
            continue
        (HERE / name).write_text(text, encoding="utf-8", newline="\n")
        print(f"{h}: written")

if __name__ == "__main__":
    main()
