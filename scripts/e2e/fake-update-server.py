#!/usr/bin/env python3
"""Serve a fake Febeco v9.9.9 update feed for the release E2E gate."""
import argparse, functools, hashlib, http.server, json
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("dir", type=Path)
ap.add_argument("base_url")
ap.add_argument("--port", type=int, default=18765)
a = ap.parse_args()
rel = a.dir / "releases/download/v9.9.9"
rel.mkdir(parents=True, exist_ok=True)
names = ["FebecoSetup-9.9.9-x64.exe", "febeco-9.9.9-linux-x64.tar.gz", "febeco-9.9.9-linux-x64.deb"]
sums = []
for n in names:
    data = f"dummy {n}\n".encode()
    (rel / n).write_bytes(data)
    sums.append(f"{hashlib.sha256(data).hexdigest()}  {n}")
(rel / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n")
assets = [{"name": n, "size": (rel / n).stat().st_size,
           "browser_download_url": f"{a.base_url}/releases/download/v9.9.9/{n}"}
          for n in names + ["SHA256SUMS.txt"]]
(a.dir / "latest.json").write_text(json.dumps({"tag_name": "v9.9.9", "version": "9.9.9", "assets": assets}))
(a.dir / "page.html").write_text("<!doctype html><title>Febeco E2E</title><h1>Febeco E2E test page</h1>")
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(a.dir))
http.server.ThreadingHTTPServer(("0.0.0.0", a.port), handler).serve_forever()
