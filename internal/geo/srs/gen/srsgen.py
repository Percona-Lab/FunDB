#!/usr/bin/env python3
"""Generates systems.txt.gz and units_gen.go of the package srs from the EPSG dataset in PROJ's proj.db.

    python3 -I internal/geo/srs/gen/srsgen.py proj.db internal/geo/srs

proj.db is part of PROJ (MIT) and of the pyproj wheel (pyproj/proj_dir/share/proj/proj.db).
Only the EPSG dataset and this file decide the result, see the rules below and NOTICE.
"""
import collections, gzip, io, math, re, sqlite3, sys

# SRIDs above are left to the user (and proj.db has a few entries of its own there).
MAX_ID = 32767

# Projection methods that systems may use, with the parameters in the order of the definition.
# The names are the ones used in WKT 1 definitions; the package has the same table (methods.go).
NATURAL = (8801, 8802, 8805, 8806, 8807)
METHODS = {
    1024: (8801, 8802, 8806, 8807), 1027: (8801, 8802, 8806, 8807), 1028: (8823, 8802, 8806, 8807),
    1029: (8823, 8802, 8806, 8807), 1041: (8811, 8833, 1036, 8818, 8819, 8806, 8807),
    1042: (8811, 8833, 1036, 8818, 8819, 8806, 8807), 1043: (8811, 8833, 1036, 8818, 8819, 8806, 8807),
    1051: (8821, 8822, 8823, 8824, 8826, 8827, 1038), 1052: (8801, 8802, 8806, 8807, 1039), 1078: (8802, 8806, 8807),
    9801: NATURAL, 9802: (8821, 8822, 8823, 8824, 8826, 8827), 9803: (8821, 8822, 8823, 8824, 8826, 8827),
    9804: NATURAL, 9805: (8823, 8802, 8806, 8807), 9806: (8801, 8802, 8806, 8807), 9807: NATURAL, 9808: NATURAL,
    9809: NATURAL, 9810: NATURAL, 9811: (8801, 8802, 8806, 8807), 9812: (8811, 8812, 8813, 8814, 8815, 8806, 8807),
    9813: (8811, 8812, 8813, 8815, 8806, 8807), 9815: (8811, 8812, 8813, 8814, 8815, 8816, 8817),
    9816: (8821, 8822, 8826, 8827), 9817: NATURAL, 9818: (8801, 8802, 8806, 8807),
    9819: (8811, 8833, 1036, 8818, 8819, 8806, 8807), 9820: (8801, 8802, 8806, 8807),
    9822: (8821, 8822, 8823, 8824, 8826, 8827), 9824: (8801, 8830, 8831, 8805, 8806, 8807), 9826: NATURAL,
    9827: (8801, 8802, 8806, 8807), 9828: (8801, 8802, 8806, 8807), 9829: (8832, 8833, 8806, 8807),
    9830: (8832, 8833, 8826, 8827), 9831: (8801, 8802, 8806, 8807), 9832: (8801, 8802, 8806, 8807),
    9833: (8801, 8802, 8806, 8807), 9834: (8823, 8802, 8806, 8807), 9835: (8823, 8802, 8806, 8807),
}

# Systems that EPSG renamed lately keep the name under which they are widely known. The names are
# aliases in the dataset, which is checked. Projected systems follow the name of their base system.
NAMES = {
    4151: "CHTRF95", 4171: "RGF93", 4181: "Luxembourg 1930", 4194: "Qornoq 1927", 4215: "Belge 1950", 4220: "Camacupa",
    4277: "OSGB 1936", 4313: "Belge 1972", 4661: "LKS92", 4728: "Pico de las Nieves 1984", 4737: "Korea 2000",
    4801: "Bern 1898 (Bern)", 4809: "Belge 1950 (Brussels)", 5360: "SIRGAS-Chile", 7084: "RGF93 (lon-lat)",
    8907: "CR-SIRGAS",
}

DATUM_NAMES = {
    6171: "Reseau Geodesique Francais 1993", 6181: "Luxembourg 1930", 6194: "Qornoq 1927", 6220: "Camacupa", 6277: "OSGB 1936",
    6661: "Latvia 1992", 1225: "CR-SIRGAS",
}

# Newer versions of the dataset base some systems on a national realisation of ETRS89 or a renamed
# datum. Systems that are older stay on the one on which they were defined: base now -> base here.
BASES = {9702: 4258, 10690: 4258, 10875: 4258, 10345: 4054, 10346: 4053, 8237: 4617}

# Shifts to WGS 84 of datums for which the dataset has no transformation (any more) that starts from
# one of their systems.
SHIFTS = {1064: ("EPSG", 5375), 6280: ("ESRI", 108452)}

# Transformations with a newer code are used only if there is no older one: several of them lead to one
# certain realisation of WGS 84 instead of the ensemble, and a shift must not change with the dataset.
# Corrections of older ones, which have the same name, are used.
LAST_SHIFT = 9160


def num(x, digits=0):
    """A number as it is written in a definition."""
    x = float(x)
    if digits:
        x = float("%.*g" % (digits, x))
    x += 0.0
    if x == int(x) and abs(x) < 1e15:
        return str(int(x))
    return repr(x)


def main(db_path, out):
    db = sqlite3.connect(db_path)
    version = dict(db.execute("SELECT key, value FROM metadata"))
    units = {r[0]: r for r in db.execute("SELECT code, name, type, conv_factor, deprecated FROM unit_of_measure WHERE auth_name='EPSG'")}

    def degrees(v, uom):
        if uom in (9110, 9111):  # sexagesimal DDD.MMSSsss
            sign = -1 if v < 0 else 1
            s = "%.10f" % abs(v)
            d, f = s.split(".")
            if uom == 9111:
                return sign * (int(d) + float(f[:2] + "." + f[2:]) / 60)
            return sign * (int(d) + int(f[:2]) / 60 + float(f[2:4] + "." + f[4:]) / 3600)
        if uom in (9102, 9122):
            return v
        return v * units[uom][3] / units[9102][3]

    def angle(v, uom, target):
        """The angle in the unit target of a geographic system."""
        if uom == target:
            return v
        d = degrees(v, uom)
        return d if target in (9102, 9122) else d * units[9102][3] / units[target][3]

    # Axes: the direction keeps its first word ("South along 90°E" is SOUTH).
    axes = collections.defaultdict(dict)
    for cs, order, abbrev, orientation, uom in db.execute(
            "SELECT coordinate_system_code, coordinate_system_order, abbrev, orientation, uom_code FROM axis WHERE auth_name='EPSG'"):
        axes[cs][order] = (abbrev, re.match(r"[A-Za-z]+", orientation)[0].upper(), uom)

    ellipsoids = {}
    for code, name, a, uom, inv, b in db.execute(
            "SELECT code, name, semi_major_axis, uom_code, inv_flattening, semi_minor_axis FROM ellipsoid WHERE auth_name='EPSG'"):
        if inv is None:
            inv = 0 if a == b else a / (a - b)
        ellipsoids[code] = (name, a if uom == 9001 else a * units[uom][3], inv)
    meridians = {r[0]: r for r in db.execute("SELECT code, name, longitude, uom_code FROM prime_meridian WHERE auth_name='EPSG'")}
    datums = {r[0]: r for r in db.execute("SELECT code, name, ellipsoid_code, prime_meridian_code FROM geodetic_datum WHERE auth_name='EPSG'")}

    aliases = collections.defaultdict(set)
    for table, code, name in db.execute("SELECT table_name, code, alt_name FROM alias_name WHERE auth_name='EPSG' AND source LIKE 'EPSG%'"):
        aliases[table, code].add(name)
    replaced = {}
    for table, code, new in db.execute(
            "SELECT table_name, deprecated_code, replacement_code FROM deprecation WHERE deprecated_auth_name='EPSG' AND replacement_auth_name='EPSG' ORDER BY replacement_code"):
        replaced[table, code] = new
    extents = {}
    for table, code, extent in db.execute(
            "SELECT object_table_name, object_code, extent_code FROM usage WHERE object_auth_name='EPSG' ORDER BY extent_code DESC"):
        extents[table, code] = extent

    # The shift of a datum to WGS 84: the transformation for the whole area of the system, else the one
    # with 7 before 3 parameters, the best accuracy and the highest version.
    crs = {r[0]: r for r in db.execute(
        "SELECT code, name, type, coordinate_system_code, datum_code, deprecated FROM geodetic_crs WHERE auth_name='EPSG'")}
    shifts = collections.defaultdict(list)
    wrong = {r[0] for r in db.execute("SELECT name FROM helmert_transformation_table WHERE auth_name='EPSG' AND deprecated")}
    for r in db.execute(
            "SELECT auth_name, code, name, method_code, source_crs_code, target_crs_code, accuracy, tx, ty, tz, rx, ry, rz, rotation_uom_code,"
            " scale_difference, scale_difference_uom_code, deprecated, translation_uom_code, px, py, pz FROM helmert_transformation_table WHERE epoch IS NULL AND auth_name='EPSG' AND target_crs_auth_name='EPSG'"):
        _, code, name, method, source, target, accuracy, tx, ty, tz, rx, ry, rz, runit, ds, dsunit, deprecated, tunit, px, py, pz = r
        if target not in (4326, 4978, 4979) or source not in crs:
            continue
        shift = [v * units[tunit][3] for v in (tx, ty, tz)] + [0, 0, 0, 0]
        if rx is not None:
            # Rotations as in the position vector method; the other methods have the opposite signs.
            sign = 1 if method in (1033, 1037, 9606, 1061, 1062, 1063) else -1
            if sign < 0 and method not in (1032, 1038, 9607, 1034, 1039, 9636):
                continue  # full matrix methods, whose large rotations TOWGS84 cannot express
            shift[3:6] = [sign * v * units[runit][3] / units[9104][3] for v in (rx, ry, rz)]
            shift[6] = ds * units[dsunit][3] / 1e-6
        if px is not None:
            # Molodensky-Badekas turns around a point: the same with a turn around the centre of the earth.
            x, y, z = (v * units[9104][3] for v in shift[3:6])
            m = 1 + shift[6] * 1e-6
            shift[0] += px - m * (px - z * py + y * pz)
            shift[1] += py - m * (z * px + py - x * pz)
            shift[2] += pz - m * (-y * px + x * py + pz)
            shift[:3] = [round(v, 4) for v in shift[:3]]
        version_no = re.search(r"\((\d+)\)$", name)
        kind = crs[source][2]
        shifts[crs[source][4]].append(dict(
            code=code, source=source, deprecated=deprecated, shift=[num(v, 15) for v in shift],
            geocentric=kind != "geographic 2D", new=LAST_SHIFT < code < 15000 and not 10000 <= code < 10100 and name not in wrong,
            extent=extents.get(("helmert_transformation", code)), parameters=0 if rx is None else 7 if px is None else 6.5,
            accuracy=accuracy if accuracy is not None else 1e9, version=int(version_no[1]) if version_no else 0))
    for d, (auth, code) in SHIFTS.items():
        r = db.execute("SELECT tx, ty, tz, rx FROM helmert_transformation_table WHERE auth_name=? AND code=?", (auth, code)).fetchone()
        assert r[3] is None
        shifts[d] = [dict(code=code, source=0, deprecated=0, shift=[num(v) for v in r[:3]] + ["0"] * 4, geocentric=False, new=False,
                          extent=None, parameters=0, accuracy=1, version=1)]

    # A system with another prime meridian has the shift of the same system based on Greenwich.
    greenwich = {}
    for source, target, value, uom in db.execute(
            "SELECT source_crs_code, target_crs_code, param1_value, param1_uom_code FROM other_transformation"
            " WHERE auth_name='EPSG' AND method_code=9601 AND NOT deprecated ORDER BY code DESC"):
        _, _, plon, puom = meridians[datums[crs[source][4]][3]]
        if plon and abs(degrees(value, uom) - degrees(plon, puom)) < 1e-9:
            greenwich[source] = target

    def shift(system, datum):
        c = shifts.get(datum)
        if not c:
            base = greenwich.get(system)
            return shift(base, crs[base][4]) if base else ("", 0)
        area = extents.get(("geodetic_crs", system))
        best = min(c, key=lambda t: (t["deprecated"], t["new"], t["geocentric"], t["extent"] != area, -t["parameters"], t["accuracy"], -t["version"], -t["code"]))
        return " ".join(best["shift"]), best["code"]

    def note(table, code, deprecated):
        if not deprecated:
            return ""
        new = replaced.get((table, code))
        if new and new <= MAX_ID:
            return "Deprecated in the EPSG dataset. Superseded by SRID %d." % new
        return "Deprecated in the EPSG dataset."

    lines, geographic, chosen = {}, {}, {}
    for code, name, kind, cs, datum, deprecated in crs.values():
        if kind != "geographic 2D" or code > MAX_ID:
            continue
        if code in NAMES:
            assert NAMES[code] in aliases["geodetic_crs", code], code
            name = NAMES[code]
        _, dname, ell, pm = datums[datum]
        if datum in DATUM_NAMES:
            assert DATUM_NAMES[datum] in aliases["geodetic_datum", datum], datum
            dname = DATUM_NAMES[datum]
        dname = re.sub(r" ensemble$", "", dname)
        ename, a, inv = ellipsoids[ell]
        _, pname, plon, puom = meridians[pm]
        ax = axes[cs]
        # Degrees, however they are written, are the unit 9122.
        unit = ax[1][2] if ax[1][2] == 9105 else 9122
        tow, chosen[code] = shift(code, datum)
        geographic[code] = (name, unit)
        lines[code] = "\t".join(["G", str(code), name, note("geodetic_crs", code, deprecated), dname, str(datum), ename, str(ell), num(a), num(inv), tow,
                                 pname, str(pm), num(angle(plon, puom, unit)), str(unit), ",".join(ax[1][:2] + ax[2][:2])])

    skipped = collections.Counter()
    for r in db.execute("SELECT p.code, p.name, p.coordinate_system_code, p.geodetic_crs_code, p.deprecated, c.* FROM projected_crs p"
                        " JOIN conversion_table c ON c.auth_name=p.conversion_auth_name AND c.code=p.conversion_code WHERE p.auth_name='EPSG'"):
        code, name, cs, base, deprecated = r[:5]
        method = r[10]
        if code > MAX_ID:
            continue
        if method not in METHODS or base not in geographic:
            skipped[method if base in geographic else "base %s" % base] += 1
            continue
        current = crs[base][1]
        rebased = base in BASES and code not in range(base, 20000)
        base = BASES[base] if rebased else base
        bname, bunit = geographic[base]
        if " / " in name and bname != current:
            first, rest = name.split(" / ", 1)
            old = sorted(a for a in aliases["projected_crs", code] if a.startswith(bname + " / "))
            if first == current and not rebased:
                name = bname + " / " + rest
            elif bname + " / " + rest in old:
                name = bname + " / " + rest
            elif len(old) == 1:
                name = old[0]
        ax = axes[cs]
        unit = ax[1][2]
        given = {}
        for i in range(7):
            _, pcode, value, _, uom = r[11 + 5 * i:16 + 5 * i]
            if pcode is not None:
                given[pcode] = (value, uom)
        values = []
        for p in METHODS[method]:
            value, uom = given.pop(p)
            kind = units[uom][2]
            if kind == "angle":
                values.append(num(angle(value, uom, bunit), 15))
            elif kind == "length" and uom != unit:
                values.append(num(value * units[uom][3] / units[unit][3], 15))
            else:
                values.append(num(value * (units[uom][3] if kind == "scale" else 1), 15))
        assert not given, (code, given)
        lines[code] = "\t".join(["P", str(code), name, note("projected_crs", code, deprecated), str(base), str(method), " ".join(values), str(unit),
                                 ",".join(ax[1][:2] + ax[2][:2])])

    # Names are unique: a deprecated system with the name of another one gets its SRID.
    fields = {k: v.split("\t") for k, v in lines.items()}
    same = collections.Counter(f[2].lower() for f in fields.values())
    for k, f in fields.items():
        if same[f[2].lower()] > 1 and f[3]:
            f[2] += " (%d deprecated)" % k
            lines[k] = "\t".join(f)
    same = collections.Counter(f[2].lower() for f in fields.values())
    assert max(same.values()) == 1, [f[1:4] for f in fields.values() if same[f[2].lower()] > 1]

    text = "\n".join(lines[k] for k in sorted(lines)) + "\n"
    with open(out + "/systems.txt.gz", "wb") as f:
        with gzip.GzipFile(fileobj=f, mode="wb", compresslevel=9, mtime=0, filename="") as z:
            z.write(text.encode())

    go = io.StringIO()
    go.write("// Code generated by gen/srsgen.py from the EPSG dataset %s; DO NOT EDIT.\n\npackage srs\n\n" % version["EPSG.VERSION"])
    go.write("// DatasetVersion is the version of the EPSG dataset that the built-in systems come from.\n")
    go.write("const DatasetVersion = \"%s\"\n\n" % version["EPSG.VERSION"])

    go.write("// units are the linear units of the EPSG dataset, in the order of their codes.\nvar units = []Unit{\n")
    n = 0
    for code, (_, name, kind, factor, deprecated) in sorted(units.items()):
        if kind == "length" and not deprecated and " per " not in name:
            go.write("\t{%d, \"%s\", %s},\n" % (code, name, num(factor)))
            n += 1
    go.write("}\n")
    with open(out + "/units_gen.go", "w") as f:
        f.write(go.getvalue())
    print(len(geographic), "geographic,", len(lines) - len(geographic), "projected,", len(text), "bytes;", n, "units; skipped methods", dict(skipped))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
