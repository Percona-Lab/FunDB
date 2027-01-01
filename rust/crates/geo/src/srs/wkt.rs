//! Reading definitions.

use std::f64::consts::{FRAC_PI_2, PI};

use super::methods::{self, Kind, Method};
use super::transform::DEGREE;
use super::{Direction, Error, System};

pub(super) const PARSE: u16 = 3517;
pub(super) const MISSING_PARAMETER: u16 = 3518;
pub(super) const AXES: u16 = 3736;
pub(super) const SEMI_MAJOR_AXIS: u16 = 3737;
pub(super) const INVERSE_FLATTENING: u16 = 3738;
pub(super) const ANGULAR_UNIT: u16 = 3739;
pub(super) const PRIME_MERIDIAN: u16 = 3740;
pub(super) const SOURCE_NOT_SUPPORTED: u16 = 3741;
pub(super) const TARGET_NOT_SUPPORTED: u16 = 3742;
pub(super) const SOURCE_WITHOUT_WGS84: u16 = 3743;
pub(super) const TARGET_WITHOUT_WGS84: u16 = 3744;
pub(super) const LATITUDE: u16 = 4105;
pub(super) const LONGITUDE: u16 = 4106;
pub(super) const UNUSED_PARAMETER: u16 = 4107;
pub(super) const HEIGHT: u16 = 4124;
pub(super) const SCALE: u16 = 4125;
pub(super) const ZONE_WIDTH: u16 = 4126;
pub(super) const POLAR_LATITUDE: u16 = 4127;

pub(super) fn invalid<T>(number: u16, text: impl Into<String>) -> Result<T, Error> {
    let state = match number {
        MISSING_PARAMETER => "SR003",
        SOURCE_NOT_SUPPORTED..=TARGET_WITHOUT_WGS84 => "22S00",
        _ => "SR002",
    };
    let text = text.into();
    Err(Error { number, state, text })
}

/// Reads a definition. Nothing is the first mistake.
struct Reader<'a> {
    text: &'a str,
    /// The brackets that are open.
    closing: Vec<char>,
}

/// The name of an organization and the number that it has given.
#[derive(Default)]
struct Authority<'a> {
    name: &'a str,
    code: &'a str,
}

impl Authority<'_> {
    /// The number if it is one of EPSG.
    fn epsg(&self) -> Option<u32> {
        self.name
            .eq_ignore_ascii_case("EPSG")
            .then(|| self.code.parse().unwrap_or(0))
    }
}

struct Given<'a> {
    name: &'a str,
    value: f64,
    authority: Authority<'a>,
}

impl<'a> Reader<'a> {
    fn skip(&mut self) {
        let space = [' ', '\t', '\r', '\n', '\x0b', '\x0c'];
        self.text = self.text.trim_start_matches(space);
    }

    /// Reads a character if it is the next one.
    fn is(&mut self, c: char) -> bool {
        self.skip();
        let rest = self.text.strip_prefix(c);
        self.text = rest.unwrap_or(self.text);
        rest.is_some()
    }

    fn comma(&mut self) -> Option<()> {
        self.is(',').then_some(())
    }

    /// The next word, which is not read.
    fn word(&mut self) -> &'a str {
        self.skip();
        let end = |c: char| !(c.is_ascii_alphanumeric() || c == '_');
        &self.text[..self.text.find(end).unwrap_or(self.text.len())]
    }

    /// Reads a keyword with its bracket.
    fn open(&mut self, word: &str) -> Option<()> {
        if !self.word().eq_ignore_ascii_case(word) {
            return None;
        }
        self.text = &self.text[word.len()..];
        let close = if self.is('[') {
            ']'
        } else if self.is('(') {
            ')'
        } else {
            return None;
        };
        self.closing.push(close);
        Some(())
    }

    /// Reads a comma if the word follows it.
    fn next(&mut self, word: &str) -> bool {
        let rest = self.text;
        if self.is(',') && self.word().eq_ignore_ascii_case(word) {
            return true;
        }
        self.text = rest;
        false
    }

    fn close(&mut self) -> Option<()> {
        let c = self.closing.pop()?;
        self.is(c).then_some(())
    }

    fn quoted(&mut self) -> Option<&'a str> {
        if !self.is('"') {
            return None;
        }
        let (s, rest) = self.text.split_once('"')?;
        self.text = rest;
        (!s.is_empty()).then_some(s)
    }

    fn number(&mut self) -> Option<f64> {
        self.skip();
        let b = self.text.as_bytes();
        let mut n = 0;
        let mut digits = |n: &mut usize| {
            let from = *n;
            while b.get(*n).is_some_and(u8::is_ascii_digit) {
                *n += 1;
            }
            *n - from
        };
        let sign = |n: usize| matches!(b.get(n), Some(b'+' | b'-')) as usize;
        n += sign(n);
        let mut count = digits(&mut n);
        if b.get(n) == Some(&b'.') {
            n += 1;
            count += digits(&mut n);
        }
        if count == 0 {
            return None;
        }
        if matches!(b.get(n), Some(b'e' | b'E')) {
            n += 1;
            n += sign(n);
            if digits(&mut n) == 0 {
                return None;
            }
        }
        let (number, rest) = self.text.split_at(n);
        self.text = rest;
        number.parse().ok().filter(|v: &f64| v.is_finite())
    }

    /// Reads an optional AUTHORITY clause.
    fn authority(&mut self) -> Option<Authority<'a>> {
        if !self.next("AUTHORITY") {
            return Some(Authority::default());
        }
        self.open("AUTHORITY")?;
        let name = self.quoted()?;
        self.comma()?;
        let code = self.quoted()?;
        self.close()?;
        Some(Authority { name, code })
    }

    /// Reads a clause that has a name, a number and an authority.
    fn given(&mut self, word: &str) -> Option<Given<'a>> {
        self.open(word)?;
        let name = self.quoted()?;
        self.comma()?;
        let value = self.number()?;
        let authority = self.authority()?;
        self.close()?;
        Some(Given { name, value, authority })
    }

    fn axes(&mut self) -> Option<[Direction; 2]> {
        let mut axis = || {
            self.comma()?;
            self.open("AXIS")?;
            self.quoted()?;
            self.comma()?;
            let w = self.word();
            use Direction::*;
            let d = [North, South, East, West, Other]
                .into_iter()
                .find(|d| d.name().eq_ignore_ascii_case(w))?;
            self.text = &self.text[w.len()..];
            self.close()?;
            Some(d)
        };
        Some([axis()?, axis()?])
    }

    fn geographic(&mut self, s: &mut System) -> Option<()> {
        self.open("GEOGCS")?;
        self.quoted()?;
        self.comma()?;
        self.open("DATUM")?;
        self.quoted()?;
        self.comma()?;
        self.open("SPHEROID")?;
        self.quoted()?;
        self.comma()?;
        s.a = self.number()?;
        self.comma()?;
        s.inverse_flattening = self.number()?;
        self.authority()?;
        self.close()?;
        if self.next("TOWGS84") {
            self.open("TOWGS84")?;
            let mut shift = [0.0; 7];
            for (i, v) in shift.iter_mut().enumerate() {
                if i > 0 {
                    self.comma()?;
                }
                *v = self.number()?;
            }
            self.close()?;
            s.to_wgs84 = Some(shift);
        }
        self.authority()?;
        self.close()?;
        self.comma()?;
        s.prime_meridian = self.given("PRIMEM")?.value;
        self.comma()?;
        s.angular_unit = self.given("UNIT")?.value;
        s.axes = self.axes()?;
        let code = self.authority()?.epsg();
        self.close()?;
        s.lat_long = matches!(s.axes[0], Direction::North | Direction::South);
        s.wgs84 = code == Some(4326)
            && s.a == 6378137.0
            && s.inverse_flattening == 298.257223563
            && s.prime_meridian == 0.0
            && s.angular_unit == DEGREE
            && s.axes == [Direction::North, Direction::East];
        Some(())
    }

    /// Reads a whole definition. What the projection is made of comes back.
    fn system(&mut self, s: &mut System) -> Option<Option<(Authority<'a>, Vec<Given<'a>>)>> {
        let mut made = None;
        if self.word().eq_ignore_ascii_case("PROJCS") {
            self.open("PROJCS")?;
            self.quoted()?;
            self.comma()?;
            self.geographic(s)?;
            self.comma()?;
            self.open("PROJECTION")?;
            self.quoted()?;
            let projection = self.authority()?;
            self.close()?;
            let mut values = Vec::new();
            while self.next("PARAMETER") {
                values.push(self.given("PARAMETER")?);
            }
            self.comma()?;
            let unit = self.given("UNIT")?;
            s.linear_unit_name = unit.name.into();
            s.linear_unit = unit.value;
            let rest = self.text;
            if self.next("AXIS") {
                self.text = rest;
                s.projected_axes = self.axes()?;
            }
            self.authority()?;
            self.close()?;
            made = Some((projection, values));
        } else {
            self.geographic(s)?;
            s.geographic = true;
        }
        self.skip();
        self.text.is_empty().then_some(made)
    }
}

impl System {
    /// Reads the definition of a system in the form of CREATE SPATIAL REFERENCE SYSTEM and checks
    /// it as MySQL does. The SRID is for the messages. The name and the organization are left to the
    /// caller.
    pub fn parse(id: u32, definition: &str) -> Result<System, Error> {
        let mut s = System {
            id,
            definition: definition.into(),
            ..System::default()
        };
        let mut r = Reader {
            text: definition,
            closing: Vec::new(),
        };
        let Some(made) = r.system(&mut s) else {
            let text = "Can't parse the spatial reference system definition of SRID";
            return invalid(PARSE, format!("{text} {id}."));
        };
        s.check()?;
        if let Some((projection, values)) = made {
            s.set_method(projection, &values)?;
        }
        Ok(s)
    }

    fn check(&self) -> Result<(), Error> {
        let f = self.inverse_flattening;
        if self.a <= 0.0 {
            let text = "The length of the semi-major axis must be a positive number.";
            return invalid(SEMI_MAJOR_AXIS, text);
        } else if f != 0.0 && f <= 1.0 {
            let text = "The inverse flattening must be larger than 1.0, or 0.0 if the ellipsoid is a sphere.";
            return invalid(INVERSE_FLATTENING, text);
        } else if self.angular_unit <= 0.0 {
            let text = "The angular unit conversion factor must be a positive number.";
            return invalid(ANGULAR_UNIT, text);
        } else if !self.within(self.prime_meridian, PI) {
            let text = "The prime meridian must be within (-180, 180] degrees, specified in the SRS angular unit.";
            return invalid(PRIME_MERIDIAN, text);
        }
        use Direction::*;
        match self.axes {
            [North | South, East | West] | [East | West, North | South] => Ok(()),
            [a, b] => invalid(
                AXES,
                format!(
                    "The spatial reference system definition for SRID {} specifies invalid geographic axes '{}' and '{}'. One axis must be NORTH or SOUTH and the other must be EAST or WEST.",
                    self.id,
                    a.name(),
                    b.name()
                ),
            ),
        }
    }

    /// Whether an angle in the unit of the system is in [-limit, limit] radians.
    fn within(&self, v: f64, limit: f64) -> bool {
        (v * self.angular_unit).abs() <= limit * (1.0 + 1e-15)
    }

    fn set_method(&mut self, projection: Authority, values: &[Given]) -> Result<(), Error> {
        // MySQL accepts any method, but does not transform with those that it does not know.
        let Some(m) = projection.epsg().and_then(methods::method) else {
            return Ok(());
        };
        let parameters = self.parameters(m, values);
        if parameters.is_err() && matches!(m.code, 1078 | 9827) {
            return Ok(()); // it does not check them either
        }
        (self.method, self.parameters) = (m.code, parameters?);
        Ok(())
    }

    fn parameters(&self, m: &Method, values: &[Given]) -> Result<Vec<f64>, Error> {
        let mut found = vec![None; m.parameters.len()];
        let of = format!("The spatial reference system definition for SRID {}", self.id);
        for v in values {
            let mut used = false;
            let code = v.authority.epsg();
            for (slot, &p) in found.iter_mut().zip(m.parameters) {
                // A later value replaces an earlier one.
                let named = || v.name.eq_ignore_ascii_case(methods::parameter(p).alias);
                if code == Some(p) || code.is_none() && named() {
                    (*slot, used) = (Some(v.value), true);
                }
            }
            if !used {
                let text = format!(r#"{of} contains unused projection parameter "{}"."#, v.name);
                return invalid(UNUSED_PARAMETER, text);
            }
        }
        let each = found.into_iter().zip(m.parameters);
        each.map(|(v, &code)| {
            let p = methods::parameter(code);
            let Some(v) = v else {
                let text = format!("{of} does not specify the mandatory {} (EPSG {code}) projection parameter.", p.alias);
                return invalid(MISSING_PARAMETER, text);
            };
            self.check_parameter(m.code, p.kind, v)?;
            Ok(v)
        })
        .collect()
    }

    fn check_parameter(&self, method: u32, kind: Kind, v: f64) -> Result<(), Error> {
        let pole = FRAC_PI_2 / self.angular_unit;
        let (number, text) = match kind {
            Kind::Latitude if !self.within(v, FRAC_PI_2) => {
                let text = "Latitude of origin must be within [-90, 90] degrees, specified in the SRS angular unit.";
                (LATITUDE, text)
            }
            Kind::Latitude if method == 9810 && !self.within(pole - v.abs(), 1e-12) => {
                let text = "Latitude of origin must be +-90 degrees, specified in the SRS angular unit, in Polar Stereographic (variant A) projection method (EPSG:9810).";
                (POLAR_LATITUDE, text)
            }
            Kind::Longitude if !self.within(v, PI) => {
                let text = "Longitude of origin must be within (-180, 180] degrees, specified in the SRS angular unit.";
                (LONGITUDE, text)
            }
            Kind::Scale if v < 0.0 => (SCALE, "Scaling parameter must be non negative."),
            Kind::Height if v < 0.0 => (HEIGHT, "Height parameter must be non negative."),
            Kind::ZoneWidth => {
                let degrees = (v * self.angular_unit * 180.0 / PI * 1e9).round() / 1e9;
                if (1.0..=60.0).contains(&degrees) && degrees.fract() == 0.0 {
                    return Ok(());
                }
                (ZONE_WIDTH, "Zone width parameter must be an integer between 1-60.")
            }
            _ => return Ok(()),
        };
        invalid(number, text)
    }
}
