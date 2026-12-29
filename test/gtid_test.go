package test

import "testing"

func TestGTIDFunctions(t *testing.T) {
	db := open(t, false)
	const a, b = "3e11fa47-71ca-11e1-9e33-c80aa9429562", "4e11fa47-71ca-11e1-9e33-c80aa9429562"
	for _, c := range [][3]string{
		{"GTID_SUBSET", a + ":23", "1"},
		{"GTID_SUBSET", a + ":23-24:60", "0"},
		{"GTID_SUBSET", b + ":1", "0"},
		{"GTID_SUBTRACT", a + ":10-60:70", a + ":10-20:58-60:70"},
		{"GTID_SUBTRACT", a + ":21-57", ""},
		{"GTID_SUBTRACT", b + ":1-3," + a + ":57-58", a + ":58,\n" + b + ":1-3"},
	} {
		var got string
		if err := db.QueryRow("SELECT "+c[0]+"(?, ?)", c[1], a+":21-57").Scan(&got); err != nil || got != c[2] {
			t.Errorf("%s(%s) = %q, %v; want %q", c[0], c[1], got, err, c[2])
		}
	}
	var late int
	if err := db.QueryRow("SELECT WAIT_FOR_EXECUTED_GTID_SET(?, 0.1)", b+":1").Scan(&late); err != nil || late != 1 {
		t.Errorf("late = %d, %v", late, err)
	}
}
