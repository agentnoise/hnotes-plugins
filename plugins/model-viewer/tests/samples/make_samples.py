#!/usr/bin/env python3
"""Write the sample models: cube.stl (binary, 20 mm cube) and parts.3mf
(a 10 mm cube and a tetrahedron; the tetrahedron lives in a second model
part, reached through a component with p:path, the way Bambu/Orca write
3MF files). Run: python3 tests/samples/make_samples.py"""

import struct
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent

CUBE_V = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
CUBE_T = [(0, 2, 1), (0, 3, 2), (4, 5, 6), (4, 6, 7), (0, 1, 5), (0, 5, 4),
          (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
TETRA_V = [(0, 0, 0), (10, 0, 0), (0, 10, 0), (0, 0, 10)]
TETRA_T = [(0, 2, 1), (0, 1, 3), (1, 2, 3), (0, 3, 2)]


def binary_stl(path, size):
    tris = [[tuple(c * size for c in CUBE_V[i]) for i in t] for t in CUBE_T]
    with open(path, "wb") as f:
        f.write(b"binary STL cube from make_samples.py".ljust(80, b" "))
        f.write(struct.pack("<I", len(tris)))
        for t in tris:
            f.write(struct.pack("<3f", 0, 0, 0))
            for v in t:
                f.write(struct.pack("<3f", *v))
            f.write(b"\0\0")


def mesh_xml(verts, tris):
    v = "".join(f'<vertex x="{x}" y="{y}" z="{z}"/>' for x, y, z in verts)
    t = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in tris)
    return f"<mesh><vertices>{v}</vertices><triangles>{t}</triangles></mesh>"


def three_mf(path):
    ns = 'xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"'
    pns = 'xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"'
    cube = mesh_xml([tuple(c * 10 for c in v) for v in CUBE_V], CUBE_T)
    main = f"""<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" {ns} {pns} requiredextensions="p">
 <metadata name="Title">model-viewer sample</metadata>
 <resources>
  <object id="1" type="model">{cube}</object>
  <object id="3" type="model"><components>
   <component p:path="/3D/Objects/object_1.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 5 0 0"/>
  </components></object>
 </resources>
 <build>
  <item objectid="1"/>
  <item objectid="3" transform="1 0 0 0 1 0 0 0 1 20 0 0"/>
 </build>
</model>
"""
    obj = f"""<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" {ns}>
 <resources><object id="2" type="model">{mesh_xml(TETRA_V, TETRA_T)}</object></resources>
 <build/>
</model>
"""
    ct = """<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>
"""
    rels = """<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>
"""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, text in [("[Content_Types].xml", ct), ("_rels/.rels", rels),
                           ("3D/3dmodel.model", main), ("3D/Objects/object_1.model", obj)]:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, text)


if __name__ == "__main__":
    binary_stl(HERE / "cube.stl", 20)
    three_mf(HERE / "parts.3mf")
    print("wrote", HERE / "cube.stl", "and", HERE / "parts.3mf")
