#!/usr/bin/env python3
"""Build ../model.html from this folder: parse.js and viewer.js inlined into
the model.html template. Run it after changing any of them and commit the
result: the registry packs views as committed. --check only compares."""

import sys
from pathlib import Path

SRC = Path(__file__).resolve().parent
OUT = SRC.parent / "model.html"


def build():
    script = "\n".join((SRC / f).read_text() for f in ("parse.js", "viewer.js"))
    if "</script" in script.lower():
        sys.exit("a view script contains </script>, which would end the inline script")
    html = (SRC / "model.html").read_text().replace("/*SCRIPT*/", script)
    for bad in ("http://", "https://", 'src="', "@import"):
        # The frame can't load anything; catch accidental outside URLs.
        # (Namespace URIs in comments would trip this, so keep them out.)
        if bad in html:
            sys.exit(f"view contains {bad!r}: views must not reference outside resources")
    return html


if __name__ == "__main__":
    html = build()
    if "--check" in sys.argv:
        if OUT.read_text() != html:
            sys.exit("views/model.html is out of date: run build_view.py")
        print("views/model.html is up to date")
    else:
        OUT.write_text(html)
