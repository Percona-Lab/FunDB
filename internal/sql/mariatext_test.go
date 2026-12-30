package sql

import "testing"

func TestFewerParentheses(t *testing.T) {
	for in, want := range map[string]string{
		"((`a` in (1,2,3)) or (`a` is null) or (`a` not between 5 and 6))":                       "`a` in (1,2,3) or `a` is null or `a` not between 5 and 6",
		"((`b` like 'x%') and (((length(`b`) + (1 * 2)) - 3) > ((4 - 5) * 6)) and (`b` <> 'z'))": "`b` like 'x%' and octet_length(`b`) + 1 * 2 - 3 > (4 - 5) * 6 and `b` <> 'z'",
		"(case when (`a` > 1) then 2 else 3 end)":                                                "case when `a` > 1 then 2 else 3 end",
		"if(((`a` > 1) and (`a` < 5)),-(`a`),abs(`a`))":                                          "if(`a` > 1 and `a` < 5,-`a`,abs(`a`))",
		"((`a` & 1) | ((2 ^ 3) << 1))":                                                           "`a` & 1 | 2 ^ 3 << 1",
		"((`a` = 1) + 2)":                                                                        "(`a` = 1) + 2",
		"-((`a` + 1))":                                                                           "-(`a` + 1)",
		"(`a` - (`b` - `c`))":                                                                    "`a` - (`b` - `c`)",
		"((`a` - `b`) - `c`)":                                                                    "`a` - `b` - `c`",
		"(`a` % 3)":                                                                              "`a` MOD 3",
		"((`a` or `b`) and `c`)":                                                                 "(`a` or `b`) and `c`",
		"((`a` between 1 and 2) and `c`)":                                                        "`a` between 1 and 2 and `c`",
		"concat('a(b)',(`a` <=> 1))":                                                             "concat('a(b)',`a` <=> 1)",
		"select (`t`.`a` + 1) AS `x` from `t` where ((`t`.`a` > 1) and exists(select 1 from `u`)) order by `t`.`a` limit 5": "select `t`.`a` + 1 AS `x` from `t` where `t`.`a` > 1 and exists(select 1 from `u`) order by `t`.`a` limit 5",
		"select 1 from (`a` join `b` on((`a`.`x` = `b`.`x`)))":                                                              "select 1 from (`a` join `b` on(`a`.`x` = `b`.`x`))",
		"(1,2)": "(1,2)",
	} {
		if got := fewerParentheses(in); got != want {
			t.Errorf("%s\n got %s\nwant %s", in, got, want)
		}
	}
}
