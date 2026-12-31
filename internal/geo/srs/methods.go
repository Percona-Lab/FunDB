package srs

// parameter is a projection parameter: its name in definitions and the name that MySQL uses in
// messages, which definitions may use too (without an authority).
type parameter struct {
	name, alias string
	kind        paramKind
}

type paramKind uint8

const (
	plain paramKind = iota
	latitude
	longitude
	scale
	height
	zoneWidth
	length
	angle
)

// parameters are the projection parameters by their EPSG codes.
var parameters = map[int]parameter{
	1026: {"C1", "c1", plain},
	1027: {"C2", "c2", plain},
	1028: {"C3", "c3", plain},
	1029: {"C4", "c4", plain},
	1030: {"C5", "c5", plain},
	1031: {"C6", "c6", plain},
	1032: {"C7", "c7", plain},
	1033: {"C8", "c8", plain},
	1034: {"C9", "c9", plain},
	1035: {"C10", "c10", plain},
	1036: {"Co-latitude of cone axis", "azimuth", angle},
	1038: {"Ellipsoid scaling factor", "ellipsoid_scale_factor", scale},
	1039: {"Projection plane origin height", "projection_plane_height_at_origin", height},
	8617: {"Ordinate 1 of evaluation point", "evaluation_point_ordinate_1", length},
	8618: {"Ordinate 2 of evaluation point", "evaluation_point_ordinate_2", length},
	8801: {"Latitude of natural origin", "latitude_of_origin", latitude},
	8802: {"Longitude of natural origin", "central_meridian", longitude},
	8805: {"Scale factor at natural origin", "scale_factor", scale},
	8806: {"False easting", "false_easting", length},
	8807: {"False northing", "false_northing", length},
	8811: {"Latitude of projection centre", "latitude_of_center", latitude},
	8812: {"Longitude of projection centre", "longitude_of_center", longitude},
	8813: {"Azimuth of initial line", "azimuth", angle},
	8814: {"Angle from Rectified to Skew Grid", "rectified_grid_angle", angle},
	8815: {"Scale factor on initial line", "scale_factor", scale},
	8816: {"Easting at projection centre", "false_easting", length},
	8817: {"Northing at projection centre", "false_northing", length},
	8818: {"Latitude of pseudo standard parallel", "pseudo_standard_parallel_1", angle},
	8819: {"Scale factor on pseudo standard parallel", "scale_factor", scale},
	8821: {"Latitude of false origin", "latitude_of_origin", latitude},
	8822: {"Longitude of false origin", "central_meridian", longitude},
	8823: {"Latitude of 1st standard parallel", "standard_parallel_1", latitude},
	8824: {"Latitude of 2nd standard parallel", "standard_parallel_2", latitude},
	8826: {"Easting at false origin", "false_easting", length},
	8827: {"Northing at false origin", "false_northing", length},
	8830: {"Initial longitude", "initial_longitude", longitude},
	8831: {"Zone width", "zone_width", zoneWidth},
	8832: {"Latitude of standard parallel", "standard_parallel", latitude},
	8833: {"Longitude of origin", "longitude_of_center", longitude},
}

// method is a projection method with its parameters in the order in which MySQL checks them.
type method struct {
	name   string
	params []int
	kernel func(e ellipsoid, v []float64) (setup, bool)
}

var (
	natural     = []int{8801, 8802, 8805, 8806, 8807}
	unscaled    = []int{8801, 8802, 8806, 8807}
	falseOrigin = []int{8821, 8822, 8823, 8824, 8826, 8827}
	parallel    = []int{8823, 8802, 8806, 8807}
	krovak      = []int{8811, 8833, 1036, 8818, 8819, 8806, 8807}
	krovakMod   = append(krovak[:7:7], 8617, 8618, 1026, 1027, 1028, 1029, 1030, 1031, 1032, 1033, 1034, 1035)
)

// krovakModification has the parameters of the methods 1042 and 1043 that the dataset in PROJ leaves
// out. They are the same for all systems (IOGP publication 373-7-2).
var krovakModification = []string{"1089000", "654000", "0.02946529277", "0.02515965696", "1.193845912e-07", "-4.668270147e-07",
	"9.233980362e-12", "1.523735715e-12", "1.696780024e-18", "4.408314235e-18", "-8.331083518e-24", "-3.689471323e-24"}

// methods are the projection methods by their EPSG codes.
var methods map[int]*method

func init() {
	methods = map[int]*method{
		1024: {"Popular Visualisation Pseudo Mercator", unscaled, newPseudoMercator},
		1027: {"Lambert Azimuthal Equal Area (Spherical)", unscaled, spherical(newLambertAzimuthal)},
		1028: {"Equidistant Cylindrical", parallel, newEquidistantCylindrical},
		1029: {"Equidistant Cylindrical (Spherical)", parallel, newEquidistantCylindricalSphere},
		1041: {"Krovak (North Orientated)", krovak, newKrovakNorth},
		1042: {"Krovak Modified", krovakMod, newKrovak},
		1043: {"Krovak Modified (North Orientated)", krovakMod, newKrovakNorth},
		1051: {"Lambert Conic Conformal (2SP Michigan)", append(falseOrigin[:6:6], 1038), newLambertConic2},
		1052: {"Colombia Urban", append(unscaled[:4:4], 1039), newColombiaUrban},
		1078: {"Equal Earth", []int{8802, 8806, 8807}, newEqualEarth},
		9801: {"Lambert Conic Conformal (1SP)", natural, newLambertConic1},
		9802: {"Lambert Conic Conformal (2SP)", falseOrigin, newLambertConic2},
		9803: {"Lambert Conic Conformal (2SP Belgium)", falseOrigin, newLambertConicBelgium},
		9804: {"Mercator (variant A)", natural, newMercatorA},
		9805: {"Mercator (variant B)", parallel, newMercatorB},
		9806: {"Cassini-Soldner", unscaled, newCassini},
		9807: {"Transverse Mercator", natural, newTransverseMercator},
		9808: {"Transverse Mercator (South Orientated)", natural, newTransverseMercatorSouth},
		9809: {"Oblique Stereographic", natural, newObliqueStereographic},
		9810: {"Polar Stereographic (variant A)", natural, newPolarStereographicA},
		9811: {"New Zealand Map Grid", unscaled, newNewZealandMapGrid},
		9812: {"Hotine Oblique Mercator (variant A)", []int{8811, 8812, 8813, 8814, 8815, 8806, 8807}, newHotineA},
		9813: {"Laborde Oblique Mercator", []int{8811, 8812, 8813, 8815, 8806, 8807}, newLaborde},
		9815: {"Hotine Oblique Mercator (variant B)", []int{8811, 8812, 8813, 8814, 8815, 8816, 8817}, newHotineB},
		9816: {"Tunisia Mining Grid", []int{8821, 8822, 8826, 8827}, newTunisiaMiningGrid},
		9817: {"Lambert Conic Near-Conformal", natural, newLambertNearConformal},
		9818: {"American Polyconic", unscaled, newPolyconic},
		9819: {"Krovak", krovak, newKrovak},
		9820: {"Lambert Azimuthal Equal Area", unscaled, newLambertAzimuthal},
		9822: {"Albers Equal Area", falseOrigin, newAlbers},
		9824: {"Transverse Mercator Zoned Grid System", []int{8801, 8830, 8831, 8805, 8806, 8807}, newZonedTransverseMercator},
		9826: {"Lambert Conic Conformal (West Orientated)", natural, newLambertConicWest},
		9827: {"Bonne", unscaled, newBonne},
		9828: {"Bonne (South Orientated)", unscaled, newBonneSouth},
		9829: {"Polar Stereographic (variant B)", []int{8832, 8833, 8806, 8807}, newPolarStereographicB},
		9830: {"Polar Stereographic (variant C)", []int{8832, 8833, 8826, 8827}, newPolarStereographicC},
		9831: {"Guam Projection", unscaled, newGuam},
		9832: {"Modified Azimuthal Equidistant", unscaled, newModifiedAzimuthalEquidistant},
		9833: {"Hyperbolic Cassini-Soldner", unscaled, newHyperbolicCassini},
		9834: {"Lambert Cylindrical Equal Area (Spherical)", parallel, spherical(newCylindricalEqualArea)},
		9835: {"Lambert Cylindrical Equal Area", parallel, newCylindricalEqualArea},
	}
}
