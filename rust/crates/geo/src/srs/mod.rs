//! The spatial reference systems of the EPSG dataset, definitions of systems in the WKT 1 form
//! that MySQL uses, and transformations of coordinates between systems.
//!
//! In a geographic system x is the longitude and y the latitude, in the angular unit of the
//! system, counted from its prime meridian and in the direction of its axes; the order of the axes
//! matters only for text and WKB. In a projected system x and y are the easting and the northing
//! (or westing and southing, where the projection method says so) in its linear unit.
//!
//! The built-in systems are in systems.txt.gz, which internal/geo/srs/gen/srsgen.py makes from the
//! EPSG dataset, see NOTICE. They are unpacked and parsed when they are needed first.

mod common;
mod methods;
mod national;
mod transform;
mod units;
mod wkt;

use std::fmt::{self, Write};
use std::io::Read;
use std::sync::{LazyLock, OnceLock};

pub use transform::Transform;

/// The direction of an axis.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Direction {
    /// The definition has no axes.
    #[default]
    None,
    North,
    South,
    East,
    West,
    Other,
}

impl Direction {
    pub fn name(self) -> &'static str {
        ["", "NORTH", "SOUTH", "EAST", "WEST", "OTHER"][self as usize]
    }
}

/// An error with the number, the SQLSTATE and the text that MySQL gives.
#[derive(Clone, PartialEq, Debug)]
pub struct Error {
    pub number: u16,
    pub state: &'static str,
    pub text: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Error {}

/// A spatial reference system.
#[derive(Default)]
pub struct System {
    pub id: u32,
    pub name: String,
    /// Empty if there is none.
    pub organization: String,
    pub organization_id: u32,
    pub definition: String,
    /// Empty if there is none.
    pub description: String,
    /// Not set for projected systems and for SRID 0.
    pub geographic: bool,

    // The geographic system, which is the base system of a projected one.
    /// Semi-major axis in metres.
    pub a: f64,
    /// Inverse flattening, 0 for a sphere.
    pub inverse_flattening: f64,
    /// Radians in a unit.
    pub angular_unit: f64,
    /// Longitude from Greenwich in units.
    pub prime_meridian: f64,
    /// In the order of the definition.
    pub axes: [Direction; 2],
    /// The first axis is the latitude.
    pub lat_long: bool,
    /// Metres, arc seconds (position vector), parts per million.
    pub to_wgs84: Option<[f64; 7]>,

    // The projected system.
    /// Metres in a unit.
    pub linear_unit: f64,
    pub linear_unit_name: String,
    /// EPSG code of the projection method, 0 if it is not known.
    pub method: u32,
    /// In the order of the table of methods, in the units of the system.
    pub parameters: Vec<f64>,
    pub projected_axes: [Direction; 2],

    /// The geographic system is EPSG 4326.
    wgs84: bool,
    projection: OnceLock<transform::Projection>,
}

impl System {
    /// Whether the system is a projected one (and not SRID 0).
    pub fn projected(&self) -> bool {
        !self.geographic && self.a != 0.0
    }

    /// Whether both systems mean the same coordinates. The definition of a system that columns use
    /// may be replaced only by an equivalent one: names may change, numbers and axes may not.
    pub fn equivalent(&self, o: &System) -> bool {
        self.geographic == o.geographic
            && self.a == o.a
            && self.inverse_flattening == o.inverse_flattening
            && self.angular_unit == o.angular_unit
            && self.prime_meridian == o.prime_meridian
            && self.axes == o.axes
            && self.to_wgs84 == o.to_wgs84
            && self.wgs84 == o.wgs84
            && self.linear_unit == o.linear_unit
            && self.method == o.method
            && self.projected_axes == o.projected_axes
            && self.parameters == o.parameters
    }
}

/// A built-in system as information_schema.ST_SPATIAL_REFERENCE_SYSTEMS shows it.
#[derive(Default, Debug, PartialEq)]
pub struct Entry {
    pub id: u32,
    pub name: &'static str,
    pub organization: &'static str,
    pub organization_id: u32,
    pub definition: String,
    pub description: &'static str,
}

/// The unpacked list of the built-in systems, sorted by SRID. SRID 0 is not in it.
struct Catalog {
    lines: Vec<(u32, &'static str)>,
    found: Vec<OnceLock<System>>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut text = String::with_capacity(750 << 10);
    flate2::read::GzDecoder::new(&include_bytes!("systems.txt.gz")[..])
        .read_to_string(&mut text)
        .expect("the systems are packed right");
    let text: &'static str = text.leak();
    let id = |line: &str| line.split('\t').nth(1).and_then(|id| id.parse().ok());
    let lines: Vec<_> = text
        .lines()
        .map(|l| (id(l).expect("each line has an id"), l))
        .collect();
    let found = lines.iter().map(|_| OnceLock::new()).collect();
    Catalog { lines, found }
});

static ZERO: LazyLock<System> = LazyLock::new(System::default);

impl Catalog {
    fn index(&self, id: u32) -> Option<usize> {
        self.lines.binary_search_by_key(&id, |l| l.0).ok()
    }

    /// The entry of a line, which has the fields separated by tabs:
    ///
    /// ```text
    /// G id name description datum id spheroid id a 1/f towgs84 meridian id longitude unit axes
    /// P id name description base method parameters unit axes
    /// ```
    fn entry(&self, i: usize) -> Entry {
        let (id, line) = self.lines[i];
        let f: Vec<&str> = line.split('\t').collect();
        let mut b = String::with_capacity(1200);
        if f[0] == "G" {
            write_geographic(&mut b, &f);
        } else {
            self.write_projected(&mut b, &f);
        }
        Entry {
            id,
            name: f[2],
            organization: "EPSG",
            organization_id: id,
            definition: b,
            description: f[3],
        }
    }

    fn write_projected(&self, b: &mut String, f: &[&str]) {
        let number = |s: &str| s.parse().expect("a number");
        let _ = write!(b, r#"PROJCS["{}","#, f[2]);
        let base = self.index(number(f[4])).expect("base systems are there");
        write_geographic(b, &self.lines[base].1.split('\t').collect::<Vec<_>>());
        let m = methods::method(number(f[5])).expect("methods are known");
        let _ = write!(b, r#",PROJECTION["{}",AUTHORITY["EPSG","{}"]]"#, m.name, f[5]);
        let values = f[6].split(' ').chain(methods::KROVAK_MODIFICATION);
        for (&p, value) in m.parameters.iter().zip(values) {
            let name = methods::parameter(p).name;
            let _ = write!(b, r#",PARAMETER["{name}",{value},AUTHORITY["EPSG","{p}"]]"#);
        }
        let unit: u32 = number(f[7]);
        for u in units().iter().filter(|u| u.code == unit) {
            let _ = write!(b, r#",UNIT["{}",{},AUTHORITY["EPSG","{unit}"]]"#, u.name, u.metres);
        }
        write_end(b, f[8], f[1]);
    }
}

fn write_geographic(b: &mut String, f: &[&str]) {
    let _ = write!(
        b,
        r#"GEOGCS["{}",DATUM["{}",SPHEROID["{}",{},{},AUTHORITY["EPSG","{}"]]"#,
        f[2], f[4], f[6], f[8], f[9], f[7]
    );
    if !f[10].is_empty() {
        let _ = write!(b, ",TOWGS84[{}]", f[10].replace(' ', ","));
    }
    let _ = write!(
        b,
        r#",AUTHORITY["EPSG","{}"]],PRIMEM["{}",{},AUTHORITY["EPSG","{}"]]"#,
        f[5], f[11], f[13], f[12]
    );
    b.push_str(match f[14] {
        "9105" => r#",UNIT["grad",0.01570796326794895,AUTHORITY["EPSG","9105"]]"#,
        _ => r#",UNIT["degree",0.017453292519943278,AUTHORITY["EPSG","9122"]]"#,
    });
    write_end(b, f[15], f[1]);
}

/// Writes the axes and the authority.
fn write_end(b: &mut String, axes: &str, id: &str) {
    let f: Vec<&str> = axes.split(',').collect();
    let _ = write!(
        b,
        r#",AXIS["{}",{}],AXIS["{}",{}],AUTHORITY["EPSG","{id}"]]"#,
        f[0], f[1], f[2], f[3]
    );
}

/// The built-in system with an SRID. SRID 0 is a system without name and definition.
pub fn find(id: u32) -> Option<&'static System> {
    if id == 0 {
        return Some(&ZERO);
    }
    let c = &*CATALOG;
    let i = c.index(id)?;
    Some(c.found[i].get_or_init(|| {
        let e = c.entry(i);
        let mut s = System::parse(id, &e.definition).expect("built-in systems are right");
        s.name = e.name.into();
        s.organization = e.organization.into();
        s.organization_id = id;
        s.description = e.description.into();
        s
    }))
}

/// Whether there is a built-in system with an SRID.
pub fn exists(id: u32) -> bool {
    id == 0 || CATALOG.index(id).is_some()
}

/// The built-in systems in the order of their SRIDs, with SRID 0.
pub fn all() -> impl Iterator<Item = Entry> {
    let rest = (0..CATALOG.lines.len()).map(|i| CATALOG.entry(i));
    std::iter::once(Entry::default()).chain(rest)
}

/// A unit of length.
pub struct Unit {
    /// Its EPSG code.
    pub code: u32,
    pub name: &'static str,
    pub metres: f64,
}

/// The units of length for information_schema.ST_UNITS_OF_MEASURE and the functions that take a
/// unit.
pub fn units() -> &'static [Unit] {
    units::UNITS
}

/// A unit of length by its name without regard to upper and lower case.
pub fn unit(name: &str) -> Option<&'static Unit> {
    units().iter().find(|u| u.name.eq_ignore_ascii_case(name))
}
