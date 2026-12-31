# Spatial data

FunDB has the geometry types, the functions, the spatial reference systems and the `SPATIAL` indexes of MySQL, and in
[MariaDB mode](compatibility.md) those of MariaDB, whose functions have other names and often other results.

```sql
CREATE TABLE shops (id INT PRIMARY KEY, name VARCHAR(50), place POINT NOT NULL SRID 4326, SPATIAL INDEX (place));
INSERT INTO shops VALUES (1, 'Harbour', ST_GeomFromText('POINT(53.54 9.98)', 4326)), (2, 'Airport', ST_GeomFromText('POINT(53.63 10.0)', 4326));

SET @here = ST_GeomFromText('POINT(53.55 9.99)', 4326);
SELECT name FROM shops WHERE ST_Within(place, ST_GeomFromText('POLYGON((53.5 9.9, 53.5 10.1, 53.6 10.1, 53.6 9.9, 53.5 9.9))', 4326));
SELECT name FROM shops WHERE ST_Distance_Sphere(place, @here) < 5000;                     -- metres
SELECT name, ST_Distance(place, @here) d FROM shops ORDER BY d LIMIT 10;                  -- the nearest
```

All of these searches use the index.

* [Spatial indexes](#spatial-indexes)
* [What the mode changes](#what-the-mode-changes)
* [Reference systems](#reference-systems)
* [Moving data](#moving-data)
* [Differences from MySQL and MariaDB](#differences-from-mysql-and-mariadb)
* [Speed](#speed)
* [How it works](architecture.md#spatial-data)

## What there is

* **Types:** `GEOMETRY`, `POINT`, `LINESTRING`, `POLYGON`, `MULTIPOINT`, `MULTILINESTRING`, `MULTIPOLYGON` and `GEOMETRYCOLLECTION`, with `SRID n` as in MySQL
  or `REF_SYSTEM_ID=n` as in MariaDB. A value has the bytes that it has there: 4 bytes with the SRID and the WKB. So `HEX()`, dumps and drivers that
  read these bytes work unchanged.
* **Functions:** all spatial functions of the server that the mode stands for: reading and writing WKT, WKB, GeoJSON and geohashes, distances, areas, buffers, unions,
  intersections, hulls, all relations between shapes and between their boxes, `ST_Transform`, `ST_Collect`. They calculate on a plane, or on the ellipsoid if the system is geographic.
* **Tables** in `information_schema`: `ST_GEOMETRY_COLUMNS`, `ST_SPATIAL_REFERENCE_SYSTEMS` and `ST_UNITS_OF_MEASURE`; in MariaDB mode `GEOMETRY_COLUMNS` and `SPATIAL_REF_SYS`.
* Geometries can be in generated columns, defaults, views, triggers, stored programs, [snapshots and branches](operations.md#snapshots-and-branches), and in the [binary log](replication.md).

## Spatial indexes

`SPATIAL INDEX (g)` or `CREATE SPATIAL INDEX i ON t (g)`, on one column that is `NOT NULL`. Building one does not block reading or writing.

The optimizer can use it for:

| | |
|---|---|
| Relations with a shape | `ST_Contains`, `ST_Within`, `ST_Intersects`, `ST_Touches`, `ST_Crosses`, `ST_Overlaps`, `ST_Equals`, and those of boxes, `MBRContains` and so on, with the column on either side |
| Within a distance | `ST_Distance(g, x) < d`, `ST_Distance_Sphere(g, x) <= d`; MySQL and MariaDB read the whole table for these |
| The nearest rows | `ORDER BY ST_Distance(g, x) LIMIT n`, also with `ST_Distance_Sphere` and with more conditions; MySQL and MariaDB calculate the distance of all rows for this |
| Joins | any of these relations or distances between columns of two tables: `... FROM shops s JOIN districts d ON ST_Contains(d.area, s.place)` |

`EXPLAIN` shows the type `range` with the name of the index, and `Using spatial index` for the nearest rows. The optimizer decides by the expected number of rows; `FORCE INDEX` and `IGNORE INDEX` overrule it.

As in MySQL, the column needs an SRID for this: `place POINT NOT NULL SRID 4326`. An index on a column without one gives a warning. FunDB still uses it in MariaDB mode, and in the MySQL modes if the shape
in the condition is in a system on a plane.

Because the index has the whole value of a `POINT` with an SRID, a search that needs only such a column and the primary key does not read the rows.

## What the mode changes

| | `mysql9.7`, `mysql8.0` | `mariadb` |
|---|---|---|
| Names of functions | with `ST_` | with and without: `GeomFromText`, `AsText`, `X`, `GLength` |
| `Contains`, `Within`, `Intersects` … without `ST_` | are not there | compare the boxes |
| Calculations | on the ellipsoid in geographic systems, otherwise on a plane | always on a plane; the SRID changes nothing |
| Order in WKT for SRID 4326 | latitude first; `'axis-order=long-lat'` changes it | as written: x, y |
| `ST_Distance` for SRID 4326 | metres | degrees |
| Unknown SRID | error when it is given to a function | allowed |
| SRID of a column | checked | not checked |
| Text of a `MULTIPOINT` | `MULTIPOINT((1 1),(2 2))` | `MULTIPOINT(1 1,2 2)` |
| Not simple or wrong input | errors 3037, 3617, 3732 … | often `NULL` |
| Only there | `ST_Transform`, `ST_Latitude`, `ST_SwapXY`, `ST_FrechetDistance`, `ST_HausdorffDistance`, `ST_LineInterpolatePoint`, `ST_MakeEnvelope`, options of `ST_Buffer`, units of `ST_Distance` | `ST_Relate`, `ST_Boundary`, `ST_IsRing`, `ST_PointOnSurface` |
| Keys that are not spatial | are not there: `KEY (p)` is a spatial index | `KEY (p)` on a `POINT`, `KEY (g(30))`, also as `PRIMARY KEY` and `UNIQUE` |
| `ST_Collect` | aggregate function | aggregate function |

`ST_AsGeoJSON` of a system on the globe names the system in `mysql9.7`, but not in `mysql8.0`, as these servers do. A table keeps the rules of the mode in which it was created.

## Reference systems

FunDB knows 6,380 systems of the EPSG dataset by their numbers, among them all 5,238 of MySQL. `CREATE SPATIAL REFERENCE SYSTEM` adds others and needs the privilege `CREATE_SPATIAL_REFERENCE_SYSTEM` or `SUPER`.

`ST_Transform` follows the definitions of EPSG. In MySQL, 1,349 projected systems do not, because its table has wrong parameters or units
for them, among them SRID 2154 (France) and many of the US states. A point in Paris is 1.2 km off there. FunDB gives the coordinates that PROJ gives, which PostGIS uses. Data that was already transformed with MySQL into one of these systems is as wrong in FunDB as it was there: transform it again from its source.

## Moving data

* Dumps of `mysqldump` and `mariadb-dump` load, with or without `--hex-blob`, and so do dumps of FunDB in the others. As in MySQL, the coordinates of loaded values are not checked: a longitude of 1984 is an error only when a function
  calculates with it, and a value with an unknown SRID can be shown, with a warning. FunDB refuses infinite coordinates and `NaN`.
* [Replication](replication.md) has geometries in both directions. For a MariaDB server as the source, use the mode `mariadb`: in the MySQL modes, ordinary keys on geometries stop the
  replica, and geometries with SRID 4326 mean something else. A MySQL server that replicates from FunDB in MariaDB mode gets the functions by their names in MySQL, and ordinary keys on geometries are left out.
* `LOAD DATA` with `SET g = ST_GeomFromText(@text, 4326)`.
* [Exports](operations.md#exporting-data): in Parquet files, geometry columns are WKB with the metadata of [GeoParquet](https://geoparquet.org), which DuckDB, QGIS and others read. DuckDB files have WKB, for `ST_GeomFromWKB`. Text and CSV have the bytes, as in MySQL; use `ST_AsText(g)`.

## Differences from MySQL and MariaDB

* **The order of points.** The results of `ST_Union`, `ST_Intersection`, `ST_Difference`, `ST_SymDifference` and `ST_Buffer` are the same shapes, but a ring can begin at another point, and parts can be in another order. Compare with `ST_Equals`, not as text.
* **The last digits** of calculated numbers can differ, as they do between versions of MySQL.
* **Where the others are wrong**, FunDB gives the right answer:
  * MySQL: `ST_SymDifference` of overlapping polygons, boxes at 180 degrees of longitude, needless points in an `ST_Intersection`, `ST_Overlaps` of a polygon and a collection.
  * MariaDB: `ST_CoveredBy` of equal points, `ST_IsSimple` of lines that cross themselves, `ST_Overlaps` of lines that cross, `ST_Buffer` with a negative distance, garbage for coordinates that are missing in WKT.
* A conversion between a number and a geometry in `IF`, `CASE`, `COALESCE` or `UNION` is not the error 4078 that it is in MariaDB.
* `max_points_in_geometry` limits the points per circle in `ST_Buffer`, as in MySQL.
* No `INSERT IGNORE` of `NULL` into a `NOT NULL` geometry, for which MariaDB stores an empty string.

## Speed

Measured on 2026-12-31 on one machine with 16 cores and 62 GB of memory, which ran the client and one database at a time. One million places as `POINT` with
SRID 4326, close together around 400 cities in Europe, and 10,000 areas with 40 corners. Statements per second, averages of two rounds of 10 seconds:

| | FunDB, 1 client | MySQL 9.7 | MariaDB 12.3 | FunDB, 16 clients | MySQL 9.7 | MariaDB 12.3 |
|---|---:|---:|---:|---:|---:|---:|
| Places in a rectangle of 1 km | 446 | 2,007 | 4,658 | 2,874 | 18,528 | 37,778 |
| Places in an area of 3 km with 40 corners | 496 | 158 | 570 | 4,060 | 2,232 | 5,981 |
| Places within 500 m, with a condition for the rectangle around | 376 | 1,636 | 4,225 | 2,430 | 9,415 | 35,704 |
| Places within 500 m, `ST_Distance_Sphere` alone | 492 | 0.44 | 3.4 | 2,928 | 0.84 | 54 |
| The 10 nearest places | 272 | 0.26 | 2.1 | 1,702 | 0.43 | 30 |
| The 10 nearest of one of 20 kinds | 90 | 2.4 | 4.8 | 441 | 8.4 | 73 |
| Which areas have a point | 114 | 4,562 | 9,042 | 1,322 | 49,472 | 76,521 |
| Join: places in each of 20 areas | 50 | 8.8 | 0.34 | 290 | 118 | 5.3 |
| Read a place by its key | 1,493 | 15,032 | 14,082 | 18,941 | 106,301 | 104,460 |
| Move a place | 342 | 906 | 1,245 | 5,466 | 2,702 | 8,323 |
| Insert a place | 422 | 966 | 1,366 | 6,080 | 2,555 | 8,811 |

| Rows per second | FunDB | MySQL 9.7 | MariaDB 12.3 |
|---|---:|---:|---:|
| Load places with the index, 16 clients, 500 rows per statement | 75,197 | 5,307 | 145,842 |
| Load areas with the index, 50 rows per statement | 23,146 | 5,131 | 43,666 |
| Add the index to the places | 41,131 | 4,282 | 160,948 |

* **Distances and nearest places need no tricks.** FunDB uses the index for them, where MySQL and MariaDB read the whole table unless you add a condition for a rectangle yourself.
* **Searches with a rectangle are 4 to 15 times slower than in MySQL and MariaDB**, as each needs several requests to FoundationDB, while the others find the pages in their own memory.
* **Which areas have a point is the weakest one**: 37 to 80 times slower.
* Why MySQL loads and moves places so slowly with a spatial index was not investigated.

Settings that are not the defaults: MySQL `innodb_buffer_pool_size=16G`, `innodb_redo_log_capacity=8G`, no TLS, no X plugin; MariaDB `innodb_buffer_pool_size=16G`, `innodb_log_file_size=8G`, `log_bin`, `sync_binlog=1`, no TLS. FunDB had 4 client threads for
FoundationDB, which had 9 processes with `ssd-redwood-1` and one copy. All three write each commit safely to disk, MySQL and MariaDB with a binary log, FunDB without one. All data fits in memory.
[`bench/spatial/compare.sh`](../bench/spatial/compare.sh) runs it, and [every result](../bench/results/2026-12-31-spatial.tsv) is there, with latencies.

> The tests, measurements and this text were produced with an AI assistant and only
> spot-checked by a person. They may contain mistakes.
