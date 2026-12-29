package store

import "testing"

func TestHostFits(t *testing.T) {
	for _, c := range []struct {
		pattern, host string
		fits          bool
	}{
		{"%", "10.1.2.3", true}, {"10.1.%", "10.1.2.3", true}, {"10.1.%", "10.2.2.3", false},
		{"10.1.2._", "10.1.2.3", true}, {"10.1.2._", "10.1.2.33", false},
		{"10.1.0.0/255.255.0.0", "10.1.2.3", true}, {"10.1.0.0/255.255.0.0", "10.2.2.3", false},
		{"10.1.0.0/16", "10.1.2.3", true}, {"10.1.0.0/16", "10.2.2.3", false},
		{"localhost", "10.1.2.3", false}, {"LOCALHOST", "localhost", true}, {"", "10.1.2.3", true},
	} {
		if hostFits(c.pattern, []string{c.host}) != c.fits {
			t.Errorf("%q for %s: want %v", c.pattern, c.host, c.fits)
		}
	}
}

func TestLoginOrder(t *testing.T) {
	c := &Catalog{}
	for _, n := range []string{"@%", "u@%", "u@10.%", "u@10.1.2.3", "@10.1.2.4"} {
		c.Accounts = append(c.Accounts, &Account{Name: ParseAccountName(n)})
	}
	sortAccounts(c.Accounts)
	for host, want := range map[string]string{"10.1.2.3": "u@10.1.2.3", "10.1.2.4": "@10.1.2.4", "10.9.9.9": "u@10.%", "1.1.1.1": "u@%"} {
		if a := c.Login("u", []string{host}); a == nil || a.Name.String() != want {
			t.Errorf("u from %s: %v, want %s", host, a, want)
		}
	}
}

func TestOnSchema(t *testing.T) {
	a := &Account{Schemas: map[string]Privilege{"a%": Select, `b\_c`: Insert, "b_c": Update, "abc": Delete}}
	for name, want := range map[string]Privilege{"axx": Select, "b_c": Insert, "bxc": Update, "abc": Delete, "z": 0} {
		if got := a.OnSchema(name); got != want {
			t.Errorf("%s: %v, want %v", name, got, want)
		}
	}
}
