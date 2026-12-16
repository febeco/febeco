#!/usr/bin/env python3
"""Rebrand the product name inside a Chromium runtime's locale .pak files.

Chromium and Chrome for Testing put their product name into window titles,
menus and dialogs from the locale string packs. This rewrites every string resource in
``<runtime>/locales/*.pak`` (pak format v5, UTF-8) with the Febeco product
name, rebuilding the offset table so strings may change length.

Usage: brand-runtime-paks.py <runtime-dir> [--name "Febeco Browser"]
"""

import argparse
import struct
import sys
from pathlib import Path

PAK_VERSION = 5


KO_PARTICLES = [("으로", "로"), ("이나", "나"), ("을", "를"), ("은", "는"), ("과", "와"), ("이", "가")]
SOURCE_NAMES = ["Google Chrome for Testing", "Chrome for Testing", "Chromium"]
# Must match BRAND_REVISION / MARKER_FILE in crates/febeco-launcher/src/branding.rs.
BRAND_REVISION = "febeco-brand-v2"
MARKER_FILE = ".febeco-branded"


def rebrand_text(text: str, name: str, korean: bool) -> str:
    for src in SOURCE_NAMES:
        if not (korean and src == "Chromium"):
            text = text.replace(src, name)
            continue
        out, rest = [], text
        while (pos := rest.find(src)) >= 0:
            out.append(rest[:pos] + name)
            rest = rest[pos + len(src):]
            for old, new in KO_PARTICLES:
                if rest.startswith(old):
                    after = rest[len(old):]
                    if not after or not ("\uac00" <= after[0] <= "\ud7a3"):
                        out.append(new)
                        rest = after
                    break
        out.append(rest)
        text = "".join(out)
    return text


def rebrand_pak(data: bytes, name: str, korean: bool) -> tuple[bytes, int]:
    version, encoding = struct.unpack_from("<IB", data, 0)
    if version != PAK_VERSION:
        raise ValueError(f"unsupported pak version {version}")
    count, alias_count = struct.unpack_from("<HH", data, 8)
    header = 12
    entries = [struct.unpack_from("<HI", data, header + i * 6) for i in range(count + 1)]
    alias_start = header + (count + 1) * 6
    aliases = data[alias_start : alias_start + alias_count * 4]

    blobs = []
    changed = 0
    for i in range(count):
        res_id, start = entries[i]
        blob = data[start : entries[i + 1][1]]
        try:
            text = blob.decode("utf-8")
        except UnicodeDecodeError:
            text = None
        if text is not None and any(src in text for src in SOURCE_NAMES):
            blob = rebrand_text(text, name, korean).encode("utf-8")
            changed += 1
        blobs.append((res_id, blob))

    data_start = alias_start + len(aliases)
    out = bytearray(struct.pack("<IBxxxHH", version, encoding, count, alias_count))
    offset = data_start
    for res_id, blob in blobs:
        out += struct.pack("<HI", res_id, offset)
        offset += len(blob)
    out += struct.pack("<HI", 0, offset)
    out += aliases
    for _, blob in blobs:
        out += blob
    return bytes(out), changed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("runtime_dir", type=Path)
    parser.add_argument("--name", default="Febeco Browser")
    args = parser.parse_args()

    paks = sorted((args.runtime_dir / "locales").glob("*.pak"))
    if not paks:
        print(f"no locale paks under {args.runtime_dir}", file=sys.stderr)
        return 1
    total = 0
    for pak in paks:
        new, changed = rebrand_pak(pak.read_bytes(), args.name, pak.stem == "ko")
        if changed:
            pak.write_bytes(new)
            total += changed
    (args.runtime_dir / MARKER_FILE).write_text(BRAND_REVISION)
    print(f"rebranded {total} strings in {len(paks)} locale paks")
    return 0


if __name__ == "__main__":
    sys.exit(main())
