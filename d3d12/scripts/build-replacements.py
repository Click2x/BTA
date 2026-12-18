#!/usr/bin/env python3
"""BTA: compiles the replacement shaders (d3d12/shaders/replace/<hash>.compute.hlsl), each once
per layout of the host's view heap (bta_views.hlsli: capped, and twins with -D BTA_LAYOUT_TWINS),
into d3d12/shaders/replace/compiled/<layout>/<hash>.compute.dxil and writes compiled/MANIFEST, which
the program's build takes in (crates/leonida-gpu/src/shader_replace.rs) and its tests hold to.

    build-replacements.py [--dxc <dxc>] [--translations <folder>]

dxc: `--dxc`, else the DXC environment variable, else `dxc` on the path. Flags as VODKA 0.7.0's
build (apps/larp/build.rs): cs_6_6, entry main, HLSL 2021, -O3, reflection stripped; validated, so
the container is signed (a dxc without a validator leaves the digest zero, which is refused here
and at run time). And one VODKA's build does not pass: -Gis, every float operation strict (no
`fast` flag), as our translation's are: the compiler and the driver then keep the order of the
source's float arithmetic. `--fast` leaves it out (VODKA's form), for a comparison.

`--translations <folder>`: also checks each container against our translation of its program for
the same layout, `<folder>/<layout>/<hash>.compute.dxil` (as the `interface` example of
leonida-shader writes them with INTERFACE_DXIL=<folder>/capped, and with INTERFACE_HOST=twins
INTERFACE_DXIL=<folder>/twins), with replace-check.py; a replacement that does not pass is not written.
"""
import os, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCES = ROOT / "shaders" / "replace"
OUT = SOURCES / "compiled"


def fnv(parts):
    h = 0xCBF29CE484222325
    for part in parts:
        for b in part:
            h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{h:016x}"


def text(path):
    return path.read_bytes().replace(b"\r", b"")


def includes(path, seen=None):
    seen = [] if seen is None else seen
    for name in re.findall(r'^\s*#include\s+"([^"]+)"', path.read_text(encoding="utf-8"), flags=re.M):
        if name not in seen:
            seen.append(name)
            includes(SOURCES / name, seen)
    return seen


def main():
    args = sys.argv[1:]
    dxc = os.environ.get("DXC", "dxc")
    translations = None
    strict = ["-Gis"]
    while args:
        a = args.pop(0)
        if a == "--dxc":
            dxc = args.pop(0)
        elif a == "--fast":
            strict = []
        elif a == "--translations":
            translations = pathlib.Path(args.pop(0))
        else:
            raise SystemExit(__doc__)
    lines, failed = [], 0
    for layout, define in (("capped", []), ("twins", ["-D", "BTA_LAYOUT_TWINS"])):
        out = OUT / layout
        out.mkdir(parents=True, exist_ok=True)
        for source in sorted(SOURCES.glob("*.compute.hlsl")):
            h = source.name.split(".")[0]
            to = out / f"{h}.compute.dxil"
            tmp = out / f"{h}.compute.dxil.new"
            run = subprocess.run(
                [dxc, "-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021", "-O3", "-Qstrip_reflect", *strict, *define, source.name, "-Fo", str(tmp)],
                cwd=SOURCES, capture_output=True, text=True,
            )
            if run.returncode != 0 or not tmp.exists():
                print(f"{layout} {h}: dxc failed\n{run.stdout}{run.stderr}")
                failed += 1
                continue
            if run.stderr.strip():
                print(f"{layout} {h}: {run.stderr.strip()}")
            data = tmp.read_bytes()
            if data[:4] != b"DXBC" or data[4:20] == bytes(16):
                print(f"{layout} {h}: the container is not signed (this dxc has no validator): not written")
                tmp.unlink()
                failed += 1
                continue
            if translations is not None:
                check = subprocess.run(
                    [sys.executable, str(ROOT / "scripts" / "replace-check.py"), str(translations / layout / f"{h}.compute.dxil"), str(tmp), "--dxc", dxc, "--layout", layout],
                    capture_output=True, text=True,
                )
                print(f"{layout} {h}: " + check.stdout.strip().replace("\n", f"\n{layout} {h}: "))
                if check.returncode != 0:
                    print(f"{layout} {h}: {check.stderr.strip()} not written")
                    tmp.unlink()
                    failed += 1
                    continue
            tmp.replace(to)
            inc = includes(source)
            lines.append(" ".join([layout, h, fnv([text(source)] + [text(SOURCES / i) for i in inc]), fnv([data])] + inc))
            print(f"{layout} {h}: {len(data)} bytes")
    manifest = "# <layout> <hash> <sum of the source and its includes> <sum of the container> <includes...>\n# (FNV-1a 64, line endings left out of the sources; scripts/build-replacements.py writes this file)\n"
    (OUT / "MANIFEST").write_text(manifest + "\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(lines)} compiled, {failed} failed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
