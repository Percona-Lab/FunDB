//! Projection methods with their parameters, by their numbers in the EPSG dataset.

use super::common::*;
use super::national::*;
use super::transform::{Ellipsoid, Setup};

/// A parameter: its name in definitions, and the one that MySQL uses in messages, which
/// definitions may use too (without an authority).
pub(super) struct Parameter {
    code: u32,
    pub name: &'static str,
    pub alias: &'static str,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Plain,
    Latitude,
    Longitude,
    Scale,
    Height,
    ZoneWidth,
    Length,
    Angle,
}
use Kind::*;

const fn p(code: u32, name: &'static str, alias: &'static str, kind: Kind) -> Parameter {
    Parameter { code, name, alias, kind }
}

/// Sorted by their codes.
#[rustfmt::skip]
static PARAMETERS: &[Parameter] = &[
    p(1026, "C1", "c1", Plain),
    p(1027, "C2", "c2", Plain),
    p(1028, "C3", "c3", Plain),
    p(1029, "C4", "c4", Plain),
    p(1030, "C5", "c5", Plain),
    p(1031, "C6", "c6", Plain),
    p(1032, "C7", "c7", Plain),
    p(1033, "C8", "c8", Plain),
    p(1034, "C9", "c9", Plain),
    p(1035, "C10", "c10", Plain),
    p(1036, "Co-latitude of cone axis", "azimuth", Angle),
    p(1038, "Ellipsoid scaling factor", "ellipsoid_scale_factor", Scale),
    p(1039, "Projection plane origin height", "projection_plane_height_at_origin", Height),
    p(8617, "Ordinate 1 of evaluation point", "evaluation_point_ordinate_1", Length),
    p(8618, "Ordinate 2 of evaluation point", "evaluation_point_ordinate_2", Length),
    p(8801, "Latitude of natural origin", "latitude_of_origin", Latitude),
    p(8802, "Longitude of natural origin", "central_meridian", Longitude),
    p(8805, "Scale factor at natural origin", "scale_factor", Scale),
    p(8806, "False easting", "false_easting", Length),
    p(8807, "False northing", "false_northing", Length),
    p(8811, "Latitude of projection centre", "latitude_of_center", Latitude),
    p(8812, "Longitude of projection centre", "longitude_of_center", Longitude),
    p(8813, "Azimuth of initial line", "azimuth", Angle),
    p(8814, "Angle from Rectified to Skew Grid", "rectified_grid_angle", Angle),
    p(8815, "Scale factor on initial line", "scale_factor", Scale),
    p(8816, "Easting at projection centre", "false_easting", Length),
    p(8817, "Northing at projection centre", "false_northing", Length),
    p(8818, "Latitude of pseudo standard parallel", "pseudo_standard_parallel_1", Angle),
    p(8819, "Scale factor on pseudo standard parallel", "scale_factor", Scale),
    p(8821, "Latitude of false origin", "latitude_of_origin", Latitude),
    p(8822, "Longitude of false origin", "central_meridian", Longitude),
    p(8823, "Latitude of 1st standard parallel", "standard_parallel_1", Latitude),
    p(8824, "Latitude of 2nd standard parallel", "standard_parallel_2", Latitude),
    p(8826, "Easting at false origin", "false_easting", Length),
    p(8827, "Northing at false origin", "false_northing", Length),
    p(8830, "Initial longitude", "initial_longitude", Longitude),
    p(8831, "Zone width", "zone_width", ZoneWidth),
    p(8832, "Latitude of standard parallel", "standard_parallel", Latitude),
    p(8833, "Longitude of origin", "longitude_of_center", Longitude),
];

pub(super) fn parameter(code: u32) -> &'static Parameter {
    let i = PARAMETERS.binary_search_by_key(&code, |p| p.code);
    &PARAMETERS[i.expect("methods have only parameters of the table")]
}

/// A projection method with its parameters in the order in which MySQL checks them.
pub(super) struct Method {
    pub code: u32,
    pub name: &'static str,
    pub parameters: &'static [u32],
    pub make: fn(&Ellipsoid, &[f64]) -> (Setup, bool),
}

const NATURAL: &[u32] = &[8801, 8802, 8805, 8806, 8807];
const UNSCALED: &[u32] = &[8801, 8802, 8806, 8807];
const FALSE_ORIGIN: &[u32] = &[8821, 8822, 8823, 8824, 8826, 8827];
const MICHIGAN: &[u32] = &[8821, 8822, 8823, 8824, 8826, 8827, 1038];
const PARALLEL: &[u32] = &[8823, 8802, 8806, 8807];
const KROVAK: &[u32] = &[8811, 8833, 1036, 8818, 8819, 8806, 8807];
#[rustfmt::skip]
const KROVAK_MODIFIED: &[u32] = &[
    8811, 8833, 1036, 8818, 8819, 8806, 8807, 8617, 8618, 1026, 1027, 1028, 1029, 1030, 1031, 1032, 1033, 1034, 1035,
];

/// The parameters of the methods 1042 and 1043 that the dataset in PROJ leaves out. They are the
/// same for all systems (IOGP publication 373-7-2).
#[rustfmt::skip]
pub(super) const KROVAK_MODIFICATION: [&str; 12] = [
    "1089000", "654000", "0.02946529277", "0.02515965696", "1.193845912e-07", "-4.668270147e-07",
    "9.233980362e-12", "1.523735715e-12", "1.696780024e-18", "4.408314235e-18", "-8.331083518e-24", "-3.689471323e-24",
];

const fn m(
    code: u32,
    name: &'static str,
    parameters: &'static [u32],
    make: fn(&Ellipsoid, &[f64]) -> (Setup, bool),
) -> Method {
    Method { code, name, parameters, make }
}

/// Sorted by their codes.
#[rustfmt::skip]
static METHODS: &[Method] = &[
    m(1024, "Popular Visualisation Pseudo Mercator", UNSCALED, pseudo_mercator),
    m(1027, "Lambert Azimuthal Equal Area (Spherical)", UNSCALED, lambert_azimuthal_sphere),
    m(1028, "Equidistant Cylindrical", PARALLEL, equidistant_cylindrical),
    m(1029, "Equidistant Cylindrical (Spherical)", PARALLEL, equidistant_cylindrical_sphere),
    m(1041, "Krovak (North Orientated)", KROVAK, krovak_north),
    m(1042, "Krovak Modified", KROVAK_MODIFIED, krovak),
    m(1043, "Krovak Modified (North Orientated)", KROVAK_MODIFIED, krovak_north),
    m(1051, "Lambert Conic Conformal (2SP Michigan)", MICHIGAN, lambert_conic2),
    m(1052, "Colombia Urban", &[8801, 8802, 8806, 8807, 1039], colombia_urban),
    m(1078, "Equal Earth", &[8802, 8806, 8807], equal_earth),
    m(9801, "Lambert Conic Conformal (1SP)", NATURAL, lambert_conic1),
    m(9802, "Lambert Conic Conformal (2SP)", FALSE_ORIGIN, lambert_conic2),
    m(9803, "Lambert Conic Conformal (2SP Belgium)", FALSE_ORIGIN, lambert_conic_belgium),
    m(9804, "Mercator (variant A)", NATURAL, mercator_a),
    m(9805, "Mercator (variant B)", PARALLEL, mercator_b),
    m(9806, "Cassini-Soldner", UNSCALED, cassini),
    m(9807, "Transverse Mercator", NATURAL, transverse_mercator),
    m(9808, "Transverse Mercator (South Orientated)", NATURAL, transverse_mercator_south),
    m(9809, "Oblique Stereographic", NATURAL, oblique_stereographic),
    m(9810, "Polar Stereographic (variant A)", NATURAL, polar_stereographic_a),
    m(9811, "New Zealand Map Grid", UNSCALED, new_zealand_map_grid),
    m(9812, "Hotine Oblique Mercator (variant A)", &[8811, 8812, 8813, 8814, 8815, 8806, 8807], hotine_a),
    m(9813, "Laborde Oblique Mercator", &[8811, 8812, 8813, 8815, 8806, 8807], laborde),
    m(9815, "Hotine Oblique Mercator (variant B)", &[8811, 8812, 8813, 8814, 8815, 8816, 8817], hotine_b),
    m(9816, "Tunisia Mining Grid", &[8821, 8822, 8826, 8827], tunisia_mining_grid),
    m(9817, "Lambert Conic Near-Conformal", NATURAL, lambert_near_conformal),
    m(9818, "American Polyconic", UNSCALED, polyconic),
    m(9819, "Krovak", KROVAK, krovak),
    m(9820, "Lambert Azimuthal Equal Area", UNSCALED, lambert_azimuthal),
    m(9822, "Albers Equal Area", FALSE_ORIGIN, albers),
    m(9824, "Transverse Mercator Zoned Grid System", &[8801, 8830, 8831, 8805, 8806, 8807], zoned_transverse_mercator),
    m(9826, "Lambert Conic Conformal (West Orientated)", NATURAL, lambert_conic_west),
    m(9827, "Bonne", UNSCALED, bonne),
    m(9828, "Bonne (South Orientated)", UNSCALED, bonne_south),
    m(9829, "Polar Stereographic (variant B)", &[8832, 8833, 8806, 8807], polar_stereographic_b),
    m(9830, "Polar Stereographic (variant C)", &[8832, 8833, 8826, 8827], polar_stereographic_c),
    m(9831, "Guam Projection", UNSCALED, guam),
    m(9832, "Modified Azimuthal Equidistant", UNSCALED, modified_azimuthal_equidistant),
    m(9833, "Hyperbolic Cassini-Soldner", UNSCALED, hyperbolic_cassini),
    m(9834, "Lambert Cylindrical Equal Area (Spherical)", PARALLEL, cylindrical_equal_area_sphere),
    m(9835, "Lambert Cylindrical Equal Area", PARALLEL, cylindrical_equal_area),
];

pub(super) fn method(code: u32) -> Option<&'static Method> {
    let i = METHODS.binary_search_by_key(&code, |m| m.code).ok()?;
    Some(&METHODS[i])
}
