#!/usr/bin/env python3
"""BTA: checks a compiled replacement shader against our translation of the same program:

    replace-check.py <translation.dxil> <replacement.dxil> [--dxc <dxc>] [-v]

Both are disassembled with `dxc -dumpbin` and read as what they bind and how:

- the thread group and the wave size;
- the user-data dwords read (`b0 space0`);
- every view taken from the view heap: which table dword and which descriptor of the table its
  index comes from (found by running the index's arithmetic on made-up table dwords), whether it is
  the slot or its raw twin, and the kind the handle is annotated with;
- a view at a slot the program picks itself (a console `ResourceHeap` parameter): the user-data
  dword that is the slot, or, for a slot read from a buffer, the views that buffer's loads go
  through; either way clamped to the null slot;
- which of them are written, which rows of a table's constants are read;
- which immediate sampler samples which view, and whether as a comparison.

The replacement passes when its thread group and wave size are the translation's and everything
it binds, the translation binds the same way, and it writes exactly the views the translation
writes. What it cannot see: whether the code computes the same values. Exit status 0: passed.
"""
import re, subprocess, sys, random

# The host's view heap, by `--layout`: capped (the default: null slot 999,999, no raw twins) or twins
# (null slot 2,097,151, raw twins from 2,097,152). shaders/replace/bta_views.hlsli.
LAYOUTS = {"capped": (999999, 0), "twins": (2097151, 2097152)}
NULL_SLOT, RAW_TWINS = LAYOUTS["capped"]
MASK = 0xFFFFFFFF


def disassemble(dxc, path):
    return subprocess.run([dxc, "-dumpbin", path], capture_output=True, text=True, check=True).stdout


CALL = re.compile(r"^\s*(?:(%[\w.]+) = )?(?:tail )?call [^@]*@([\w.]+)\((.*)\)\s*(?:;.*)?$")
BIN = re.compile(r"^\s*(%[\w.]+) = (add|sub|mul|shl|lshr|ashr|and|or|xor|udiv|urem)(?: nuw| nsw| exact)* i32 ([^,]+), (.+?)\s*(?:;.*)?$")
EXTRACT = re.compile(r"^\s*(%[\w.]+) = extractvalue [^,]+ (%[\w.]+), (\d+)")
SELECT = re.compile(r"^\s*(%[\w.]+) = select i1 ([^,]+), i32 ([^,]+), i32 (.+?)\s*(?:;.*)?$")
PHI = re.compile(r"^\s*(%[\w.]+) = phi i32 (.+)$")
CAST = re.compile(r"^\s*(%[\w.]+) = bitcast (?:float|i32) (%[\w.]+) to (?:float|i32)")
ICMP = re.compile(r"^\s*(%[\w.]+) = icmp (\w+) i32 ([^,]+), (.+?)\s*(?:;.*)?$")


def split_args(s):
    out, depth, cur = [], 0, ""
    for ch in s:
        if ch in "({[":
            depth += 1
        elif ch in ")}]":
            depth -= 1
        if ch == "," and depth == 0:
            out.append(cur.strip())
            cur = ""
        else:
            cur += ch
    if cur.strip():
        out.append(cur.strip())
    return out


def last_token(arg):
    return arg.split()[-1]


class Program:
    def __init__(self, text):
        self.text = text
        self.defs = {}
        m = re.search(r"NumThreads=\((\d+),(\d+),(\d+)\)", text)
        self.threads = tuple(int(x) for x in m.groups()) if m else None
        m = re.search(r"; WaveSize=(\d+)", text)
        self.wave = int(m.group(1)) if m else 0
        self.calls = []
        for full in text.splitlines():
            # (dxc's note after a call: two spaces, a semicolon)
            line, _, comment = full.partition("  ; ")
            if m := CALL.match(line):
                name, fn, args = m.group(1), m.group(2), split_args(m.group(3))
                rec = ("call", fn, args, comment)
                if name:
                    self.defs[name] = rec
                self.calls.append((name, fn, args, comment))
            elif m := BIN.match(line):
                self.defs[m.group(1)] = ("bin", m.group(2), m.group(3).strip(), m.group(4).strip())
            elif m := EXTRACT.match(line):
                self.defs[m.group(1)] = ("extract", m.group(2), int(m.group(3)))
            elif m := SELECT.match(line):
                self.defs[m.group(1)] = ("select", m.group(2).strip(), m.group(3).strip(), m.group(4).strip())
            elif m := PHI.match(line):
                self.defs[m.group(1)] = ("phi", re.findall(r"\[ ([^,]+), %[\w.]+ \]", m.group(2)))
            elif m := ICMP.match(line):
                self.defs[m.group(1)] = ("icmp", m.group(2), m.group(3).strip(), m.group(4).strip())
            elif m := CAST.match(line):
                # (bits kept: followed only where a slot read from a buffer is traced, `data_place`)
                self.defs[m.group(1)] = ("cast", m.group(2))
        self.user_dwords = set()
        self.memo_handle = {}
        self.arms = {}
        self.open = set()

    # --- handles -------------------------------------------------------------------------
    def handle(self, v):
        """What a handle value is: ('bind', class, space, register), or ('heap', index value,
        sampler heap), with its annotated kind."""
        if v in self.memo_handle:
            return self.memo_handle[v]
        d = self.defs.get(v)
        out = None
        if d and d[0] == "call":
            fn, args, comment = d[1], d[2], d[3]
            if fn.startswith("dx.op.annotateHandle"):
                inner = self.handle(last_token(args[1]))
                kind = comment.split("resource:", 1)[1].strip() if "resource:" in comment else "?"
                out = inner + (kind,) if inner else None
            elif fn.startswith("dx.op.createHandleFromBinding"):
                m = re.search(r"ResBind \{ i32 (\d+), i32 (\d+), i32 (\d+), i8 (\d+) \}", args[1])
                lo, _hi, space, cls = (int(x) for x in m.groups())
                out = ("bind", cls, space, lo)
            elif fn.startswith("dx.op.createHandleFromHeap"):
                out = ("heap", last_token(args[1]), last_token(args[2]) == "true")
        self.memo_handle[v] = out
        return out

    def is_user_data(self, h):
        return h and h[0] == "bind" and h[1] == 2 and h[2] == 0 and h[3] == 0

    # --- the arithmetic of an index, on made-up user data ----------------------------------
    def value(self, v, user, depth=0):
        """The number `v` holds when user-data dword k holds user[k]; None when it depends on
        anything else."""
        if depth > 64:
            return None
        if re.fullmatch(r"-?\d+", v):
            return int(v) & MASK
        d = self.defs.get(v)
        if d is None:
            return None
        if d[0] == "bin":
            a, b = self.value(d[2], user, depth + 1), self.value(d[3], user, depth + 1)
            if a is None or b is None:
                return None
            op = d[1]
            if op == "add":
                return (a + b) & MASK
            if op == "sub":
                return (a - b) & MASK
            if op == "mul":
                return (a * b) & MASK
            if op == "shl":
                return (a << (b & 31)) & MASK
            if op == "lshr":
                return a >> (b & 31)
            if op == "and":
                return a & b
            if op == "or":
                return a | b
            if op == "xor":
                return a ^ b
            if op == "udiv":
                return a // b if b else None
            if op == "urem":
                return a % b if b else None
            return None
        if d[0] == "extract":
            src = self.defs.get(d[1])
            if src and src[0] == "call" and src[1].startswith("dx.op.cbufferLoadLegacy"):
                h = self.handle(last_token(src[2][1]))
                row = last_token(src[2][2])
                if self.is_user_data(h) and row.isdigit():
                    k = int(row) * 4 + d[2]
                    self.user_dwords.add(k)
                    return user[k]
            return None
        if d[0] == "call" and d[1].startswith("dx.op.binary"):
            code = int(last_token(d[2][0]))
            a, b = self.value(last_token(d[2][1]), user, depth + 1), self.value(last_token(d[2][2]), user, depth + 1)
            if a is None or b is None:
                return None
            if code == 40:  # UMin
                return min(a, b)
            if code == 39:  # UMax
                return max(a, b)
            return None
        if d[0] == "select":
            c = self.value(d[1], user, depth + 1)
            if c is None:
                # (a choice between two descriptors made at run time: `places` follows both arms)
                arm = self.arms.get(v, 0)
                self.open.add((v, 2))
                return self.value(d[2] if arm else d[3], user, depth + 1)
            return self.value(d[2] if c else d[3], user, depth + 1)
        if d[0] == "phi":
            # (as a select between its incoming values)
            self.open.add((v, len(d[1])))
            return self.value(d[1][self.arms.get(v, 0)].strip(), user, depth + 1)
        if d[0] == "icmp":
            a, b = self.value(d[2], user, depth + 1), self.value(d[3], user, depth + 1)
            if a is None or b is None:
                return None
            return int({"eq": a == b, "ne": a != b, "ugt": a > b, "uge": a >= b, "ult": a < b, "ule": a <= b}.get(d[1], False))
        return None

    def places(self, index):
        """Every place a heap index can point: the one of [`place`], or one per arm of the
        selects in its arithmetic whose condition the user data does not decide."""
        out, todo, tried = set(), [{}], 0
        while todo and tried < 256:
            self.arms = todo.pop()
            self.open = set()
            tried += 1
            out.add(self.place(index))
            for v, arms in self.open:
                if v not in self.arms:
                    todo.extend({**self.arms, v: arm} for arm in range(1, arms))
        self.arms = {}
        return out

    def place(self, index):
        """Where a heap index points: (table dword, byte of the table, raw twin), or
        ('computed',) when it is not a table's descriptor."""
        rnd = random.Random(1217)
        found = None
        for _ in range(4):
            # (table dwords: distinct slots far apart, times 32, as the host fills them)
            user = [((k + 1) * 60000 + rnd.randrange(0, 20000)) * 32 for k in range(64)]
            n = self.value(index, user)
            if n is None:
                return self.data_place(index)
            if n == self.value(index, [0] * 64):
                # (the same whatever the tables are: a literal, as the 0 a variable starts with)
                return ("constant", n)
            twin = bool(n & RAW_TWINS)
            slot = n & ~RAW_TWINS
            here = None
            for k in range(64):
                off = slot - user[k] // 32
                if 0 <= off < 8192:
                    here = (k, off * 32, twin)
            if here is None and found is None:
                return self.slot_place(index)
            if here is None or (found is not None and here != found):
                return ("computed",)
            found = here
            # (and the clamp: a table dword past the heap must give the null slot)
            big = list(user)
            big[here[0]] = 0x7FFFFF00
            if (self.value(index, big) or 0) & ~RAW_TWINS != NULL_SLOT:
                return ("unclamped",) + here
        return found

    def slot_place(self, index):
        """A heap index that is a user-data dword itself (the slot of a view the program picks from
        the whole heap, a console `ResourceHeap` parameter): ('slot', dword, raw twin), clamped;
        ('computed',) otherwise."""
        found = None
        for seed in (1217, 1218):
            rnd = random.Random(seed)
            # (slots: distinct, small, as the host fills them)
            user = rnd.sample(range(1000, 900000), 64)
            n = self.value(index, user)
            if n is None:
                return ("computed",)
            twin = bool(n & RAW_TWINS)
            ks = [k for k in range(64) if user[k] == n & ~RAW_TWINS]
            if len(ks) != 1 or (found is not None and found != ("slot", ks[0], twin)):
                return ("computed",)
            found = ("slot", ks[0], twin)
            # (and the clamp: a dword past the heap must give the null slot)
            big = list(user)
            big[ks[0]] = 0x07FFFF00
            if (self.value(index, big) or 0) & ~RAW_TWINS != NULL_SLOT:
                return ("unclamped",) + found
        return found

    def data_place(self, index):
        """A heap index made of what the program loads (a slot read from a buffer):
        ('data', raw twin, the views the loads go through), when the index is a value clamped to
        the null slot (and, for a raw twin, or-ed with the twins' first slot); ('computed',)
        otherwise."""
        v, twin = index, False
        d = self.defs.get(v)
        if RAW_TWINS and d and d[0] == "bin" and d[1] == "or" and str(RAW_TWINS) in (d[2], d[3]):
            v, twin = (d[3] if d[2] == str(RAW_TWINS) else d[2]), True
            d = self.defs.get(v)
        if not (d and d[0] == "call" and d[1].startswith("dx.op.binary") and last_token(d[2][0]) == "40"):
            return ("computed",)
        a, b = last_token(d[2][1]), last_token(d[2][2])
        if str(NULL_SLOT) not in (a, b):
            return ("unclamped", "data")
        sources, seen, todo = set(), set(), [b if a == str(NULL_SLOT) else a]
        while todo:
            v = todo.pop()
            if v in seen or re.fullmatch(r"-?\d+", v) or v == "undef":
                continue
            seen.add(v)
            d = self.defs.get(v)
            if d is None:
                return ("computed",)
            if d[0] == "bin":
                todo += [d[2], d[3]]
            elif d[0] == "select":
                todo += [d[2], d[3]]
            elif d[0] == "phi":
                todo += [x.strip() for x in d[1]]
            elif d[0] == "cast":
                todo.append(d[1])
            elif d[0] == "call" and d[1].startswith("dx.op.binary"):
                todo += [last_token(d[2][1]), last_token(d[2][2])]
            elif d[0] == "extract":
                src = self.defs.get(d[1])
                if not (src and src[0] == "call" and src[1].split(".")[2] in ("cbufferLoadLegacy", "rawBufferLoad", "bufferLoad")):
                    return ("computed",)
                h = self.handle(last_token(src[2][1]))
                if h is None:
                    return ("computed",)
                if self.is_user_data(h):
                    sources.add(f"user dword {int(last_token(src[2][2])) * 4 + d[2]}")
                elif h[0] == "bind":
                    sources.add(show(("bind", h[1], h[2], h[3])))
                else:
                    # (the places of the view loaded from, read apart from this index's)
                    arms, open_ = self.arms, self.open
                    places = self.places(h[1])
                    self.arms, self.open = arms, open_
                    if any(place[0] in ("computed", "unclamped") for place in places):
                        return ("computed",)
                    sources.update(show(place) for place in places)
            else:
                return ("computed",)
        return ("data", twin, tuple(sorted(sources)))

    # --- the whole reading -------------------------------------------------------------------
    def read(self):
        views, writes, rows, samples, issues = {}, set(), {}, set(), []
        zero = [0] * 64

        def view_of(v):
            h = self.handle(v)
            if not h:
                return None
            if h[0] == "bind":
                return [(("bind", h[1], h[2], h[3]), (h[4] if len(h) > 4 else "?"))]
            kind = h[3] if len(h) > 3 else "?"
            return [((("sampler heap",) + place) if h[2] else place, kind) for place in sorted(self.places(h[1]), key=str)]

        for name, fn, args, comment in self.calls:
            if not fn.startswith("dx.op."):
                continue
            op = fn.split(".")[2]
            if op in ("createHandleFromHeap", "createHandleFromBinding", "annotateHandle", "createHandle"):
                if op == "createHandle":
                    issues.append("a handle made the old way (createHandle)")
                continue
            handles = [last_token(a) for a in args if a.startswith("%dx.types.Handle")]
            if not handles:
                continue
            seen = [view_of(h) for h in handles]
            if seen[0] is None:
                issues.append(f"{op}: a handle this script cannot follow")
                continue
            for place, kind in seen[0]:
                if place[0] == "bind" and place[1:] == (2, 0, 0):
                    row = last_token(args[2])
                    if op == "cbufferLoadLegacy" and row.isdigit():
                        # (which dwords: by the extractvalues of this load)
                        for d in self.defs.values():
                            if d[0] == "extract" and d[1] == name:
                                self.user_dwords.add(int(row) * 4 + d[2])
                    else:
                        issues.append("user data read at a row that is not a constant")
                    continue
                views.setdefault(place, set()).add(kind)
                if op in ("textureStore", "bufferStore", "rawBufferStore", "atomicBinOp", "atomicCompareExchange", "textureStoreSample"):
                    writes.add(place)
                if op == "cbufferLoadLegacy":
                    row = self.value(last_token(args[2]), zero)
                    rows.setdefault(place, set()).add(row if row is not None else "computed")
                if op.startswith("sample") or op.startswith("textureGather") or op == "calculateLOD":
                    if len(seen) > 1 and seen[1] is not None:
                        for sampler, sampler_kind in seen[1]:
                            samples.add((place, sampler, "Cmp" in op))
                            views.setdefault(sampler, set()).add(sampler_kind)
        return {"views": views, "writes": writes, "rows": rows, "samples": samples, "issues": issues, "user": set(self.user_dwords)}


def show(place):
    if place[0] == "bind":
        return f"{'tubs'[place[1]] if place[1] < 4 else '?'}{place[3]} space{place[2]}"
    if place[0] in ("computed", "unclamped", "sampler heap", "constant"):
        return " ".join(str(p) for p in place)
    if place[0] == "slot":
        return f"the slot in user dword {place[1]}{' (raw twin)' if place[2] else ''}"
    if place[0] == "data":
        return f"a slot read through [{'; '.join(place[2])}]{' (raw twin)' if place[1] else ''}"
    k, off, twin = place
    return f"table dword {k} +{off}{' (raw twin)' if twin else ''}"


def main():
    global NULL_SLOT, RAW_TWINS
    args = [a for a in sys.argv[1:] if not a.startswith("-")]
    if "--layout" in sys.argv:
        layout = sys.argv[sys.argv.index("--layout") + 1]
        args.remove(layout)
        NULL_SLOT, RAW_TWINS = LAYOUTS[layout]
    dxc = "dxc"
    if "--dxc" in sys.argv:
        dxc = sys.argv[sys.argv.index("--dxc") + 1]
        args.remove(dxc)
    verbose = "-v" in sys.argv
    if len(args) != 2:
        raise SystemExit(__doc__)
    ours, theirs = (Program(disassemble(dxc, p)) for p in args)
    a, b = ours.read(), theirs.read()
    bad, notes = [], []
    if ours.threads != theirs.threads:
        bad.append(f"thread group {theirs.threads}, the translation's {ours.threads}")
    # (a translation without a wave size runs in the host's waves, 32 lanes where a replacement is used)
    if theirs.wave not in (ours.wave, 32):
        bad.append(f"wave size {theirs.wave}, the translation's {ours.wave}")
    for issue in b["issues"]:
        bad.append(issue)
    extra = b["user"] - a["user"]
    if extra:
        bad.append(f"user-data dwords the translation does not read: {sorted(extra)}")
    for place, kinds in sorted(b["views"].items(), key=str):
        if place[0] == "constant":
            notes.append(f"slot {place[1]}, a literal, on one path to a view {sorted(kinds)}: check that the path is dead")
            continue
        if place[0] in ("computed", "unclamped"):
            bad.append(f"a view at an index that is not a clamped table descriptor: {show(place)} {sorted(kinds)}")
            continue
        if place not in a["views"]:
            bad.append(f"{show(place)} {sorted(kinds)}: the translation does not bind it")
        elif not kinds <= a["views"][place]:
            bad.append(f"{show(place)}: as {sorted(kinds)}, the translation's {sorted(a['views'][place])}")
    for place in sorted(b["writes"] ^ a["writes"], key=str):
        who = "the replacement" if place in b["writes"] else "the translation"
        bad.append(f"{show(place)}: written by {who} alone")
    for place, rs in sorted(b["rows"].items(), key=str):
        if place[0] == "constant":
            continue
        more = rs - a["rows"].get(place, set())
        if "computed" in a["rows"].get(place, set()):
            more = set()
        if more:
            bad.append(f"{show(place)}: constant rows the translation does not read: {sorted(more, key=str)}")
    for s in sorted(b["samples"] - a["samples"], key=str):
        bad.append(f"{show(s[0])} sampled with {show(s[1])}{' (comparison)' if s[2] else ''}: not so in the translation")
    unused = sorted((p for p in a["views"] if p not in b["views"]), key=str)
    print(f"translation: threads {ours.threads} wave {ours.wave}, {len(a['views'])} views, {len(a['writes'])} written, user dwords {sorted(a['user'])}")
    print(f"replacement: threads {theirs.threads} wave {theirs.wave}, {len(b['views'])} views, {len(b['writes'])} written, user dwords {sorted(b['user'])}")
    if a["issues"]:
        print("  (translation: " + "; ".join(sorted(set(a["issues"]))) + ")")
    if unused:
        print("  the replacement does not bind: " + "; ".join(show(p) for p in unused))
    if verbose:
        for place, kinds in sorted(b["views"].items(), key=str):
            print(f"  {show(place)}: {sorted(kinds)}{' written' if place in b['writes'] else ''}")
    for line in notes:
        print("  NOTE " + line)
    for line in bad:
        print("  FAIL " + line)
    print("passed" if not bad else f"{len(bad)} difference(s)")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
