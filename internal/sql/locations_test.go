package sql

import "testing"

func TestWithoutKeys(t *testing.T) {
	for in, want := range map[string]string{
		"CREATE SERVER s FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h', USER 'u', PASSWORD 'p')": "CREATE SERVER s FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h', USER 'u', PASSWORD <secret>)",
		"alter /* x */ server 's' options(session_token\n'p')":                               "alter /* x */ server 's' options(session_token\n<secret>)",
		"CREATE OR REPLACE SERVER `s` FOREIGN DATA WRAPPER 's3' OPTIONS (PASSWROD 'p'":       "CREATE OR REPLACE SERVER `s` FOREIGN DATA WRAPPER 's3' OPTIONS (PASSWROD <secret>",
		"CREATE SERVER s OPTIONS (PASSWORD \"p\"); SELECT 'x'":                               "CREATE SERVER s OPTIONS (PASSWORD <secret>); SELECT 'x'",
		"CREATE SERVER s OPTIONS (PASSWORD 'p":                                               "CREATE SERVER s OPTIONS (PASSWORD <secret>",
		"PREPARE p FROM 'ALTER SERVER s OPTIONS (PASSWORD ''p'')'":                           "PREPARE p FROM <secret>",
		"SELECT 'server options'":                                                            "SELECT 'server options'",
	} {
		if got := withoutKeys(in); got != want {
			t.Errorf("%s:\n got %s\nwant %s", in, got, want)
		}
	}
	for host, want := range map[string]bool{"s3.eu-west-1.amazonaws.com": true, "s3.amazonaws.com": false, "x.s3.amazonaws.com.evil": false, "minio": true, "a.minio": false} {
		if got := hostAllowed([]string{"s3.*.amazonaws.com", " MINIO"}, host); got != want {
			t.Error(host, got)
		}
	}
}
