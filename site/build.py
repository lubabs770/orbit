#!/usr/bin/env python3
"""Builds the landing site into site/dist: the pages, the install scripts
from the repo root, and examples.html from examples/*.lua.
Deploy: python3 site/build.py && npx wrangler pages deploy site/dist --project-name orbit-editor"""
import html, pathlib, shutil

site = pathlib.Path(__file__).resolve().parent
root = site.parent
dist = site / "dist"
shutil.rmtree(dist, ignore_errors=True)
dist.mkdir()
for f in ["index.html", "style.css", "_redirects", "icon.png", "demo.mp4", "demo.png", "demo.vtt"]:
    shutil.copy(site / f, dist / f)
for f in ["install.sh", "install.ps1"]:
    shutil.copy(root / f, dist / f)

parts = []
for f in sorted((root / "examples").glob("*.lua")):
    src = f.read_text()
    parts.append(
        f'<article class="example" id="{f.stem}">\n<h2>{f.name}</h2>\n'
        f'<pre class="code">{html.escape(src)}</pre>\n'
        f'<p class="muted"><a href="https://github.com/lubabs770/orbit/blob/main/examples/{f.name}">'
        f"View on GitHub</a></p>\n</article>"
    )
page = (site / "examples.html").read_text().replace("<!-- examples -->", "\n".join(parts))
(dist / "examples.html").write_text(page)
print(f"built {dist}")
