#!/usr/bin/env python3
"""Writes testdata/proj.txt.gz, the coordinates that PROJ computes for one point in the area of use of every
projected system: SRID, longitude and latitude in the base system in degrees, x and y in metres.
Needs pyproj, which has PROJ and proj.db: reference.py areas.txt systems.txt.gz testdata/proj.txt.gz"""
import gzip, sys, warnings
from pyproj import CRS, Transformer, proj_version_str

warnings.simplefilter("ignore")
GRAD = 0.9

def pipeline(text):
    return Transformer.from_pipeline("+proj=pipeline +step +proj=unitconvert +xy_in=deg +xy_out=rad +step " + text)

def own(system, base, x, y):
    """Methods that PROJ does not take from the EPSG dataset, with false coordinates added here."""
    method, p, ell = system[5], [float(v) for v in system[6].split()], "+a=%s +rf=%s " % (base[8], base[9])
    east, north, sx, sy = 0, 0, 1, 1
    if method == "9826":
        text, east, north, sx = "+proj=lcc +lat_1=%r +lat_0=%r +lon_0=%r +k_0=%r" % (p[0], p[0], p[1], p[2]), p[3], p[4], -1
    elif method == "9817":
        text, east, north = "+proj=lcca +lat_1=%r +lat_0=%r +lon_0=%r +k_0=%r" % (p[0], p[0], p[1], p[2]), p[3], p[4]
    elif method == "9828":
        text, east, north, sx, sy = "+proj=bonne +lat_1=%r +lon_0=%r" % (p[0], p[1]), p[2], p[3], -1, -1
    elif method == "9824":
        zone = int((x + 180) // 6) + 1
        text, east, north = "+proj=etmerc +lat_0=0 +lon_0=%d +k_0=%r" % (zone * 6 - 183, p[3]), zone * 1e6 + p[4], p[5]
    elif method == "9804":
        text, east, north = "+proj=merc +lon_0=%r +k_0=%r" % (p[1], p[2]), p[3], p[4]
    elif method == "9830":
        text = "+proj=stere +lat_0=%d +lat_ts=%r +lon_0=%r" % (90 if p[0] > 0 else -90, p[0], p[1])
        east, north = p[2], p[3] - pipeline(text + " " + ell).transform(p[1], p[0])[1]
    else:
        return None
    x, y = pipeline(text + " " + ell).transform(x, y)
    return east + sx * x, north + sy * y

areas = {f[0]: [float(v) for v in f[1:]] for f in map(str.split, open(sys.argv[1]))}
systems = {f[1]: f for f in (l.rstrip("\n").split("\t") for l in gzip.open(sys.argv[2], "rt"))}
print("PROJ", proj_version_str)
with open(sys.argv[3], "wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", mtime=0, filename="") as out:
    for id, system in systems.items():
        if system[0] != "P" or id not in areas:
            continue
        base = systems[system[4]]
        west, south, east, north = areas[id]
        x = west + ((east - west) % 360 or 360) * 0.7
        x, y = round((x + 180) % 360 - 180 - float(base[13]) * (GRAD if base[14] == "9105" else 1), 3), round(south + (north - south) * 0.35, 3)
        crs = CRS.from_epsg(int(id))
        try:
            r = Transformer.from_crs(crs.geodetic_crs, crs, always_xy=True).transform(*(v / (GRAD if base[14] == "9105" else 1) for v in (x, y)))
            r = [v * crs.axis_info[0].unit_conversion_factor for v in r]
        except Exception:
            r = own(system, base, x, y)
        if r is None:
            print("no answer for", id, "method", system[5])
        else:
            out.write(("%s\t%r\t%r\t%.6f\t%.6f\n" % (id, x, y, *r)).encode())
