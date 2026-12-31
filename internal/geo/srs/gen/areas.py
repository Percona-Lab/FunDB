#!/usr/bin/env python3
"""Prints the area of use of every system from PROJ's proj.db: SRID, west, south, east, north.
Used to record new answers of a server, see TestServer."""
import sqlite3, sys

db = sqlite3.connect(sys.argv[1])
seen = set()
for r in db.execute("SELECT u.object_code, e.west_lon, e.south_lat, e.east_lon, e.north_lat FROM usage u JOIN extent e"
                    " ON e.auth_name=u.extent_auth_name AND e.code=u.extent_code WHERE u.object_auth_name='EPSG'"
                    " AND u.object_table_name IN ('geodetic_crs', 'projected_crs') ORDER BY u.object_code, e.code"):
    if r[0] not in seen and None not in r:
        seen.add(r[0])
        print(*r)
