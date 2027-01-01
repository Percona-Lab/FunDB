package main

import (
	"fmt"
	"strings"
)

// The arguments of functions by letters: what each is made of.
var arguments = map[byte]func(*generator) string{
	'n': func(g *generator) string { return g.number(g.IntN(2)) },
	't': func(g *generator) string { return g.text(g.IntN(2)) },
	'd': func(g *generator) string { return g.time(g.IntN(2)) },
	'a': func(g *generator) string { return g.any(g.IntN(2)) },
	'c': func(g *generator) string { return g.truth(0) },
	// A small integer.
	'i': func(g *generator) string {
		return g.pick("0", "1", "2", "3", "5", "-1", "-2", "10", "36", "64", "NULL", "'2'", "'1x'", "2.5", "-0.5", "1e0", "ti", "y", "18446744073709551615", "-9223372036854775808")
	},
	// An edge of the numbers.
	'e': func(g *generator) string {
		return g.pick("0", "-0.0", "1e308", "-1e308", "1e-308", "9223372036854775807", "-9223372036854775808", "18446744073709551615", "99999999999999999999.999", "0.000000000000000000001", "b", "bu", "f", "d", "n", "NULL", "''", "'1e5x'")
	},
	// A time of day.
	'h': func(g *generator) string {
		return g.pick("tm", "tm", "'10:11:12'", "'-838:59:59'", "'839:00:00'", "'1 02:03:04.5'", "'10:11:12.9999999'", "'abc'", "101112", "-5", "NULL", "'2026-01-01 10:00:00'", "TIME'23:59:59.999999'", "dm", "''", "1e3", "90")
	},
	// A date as text or number, good or not.
	'D': func(g *generator) string {
		return g.pick("'2026-02-30'", "'0000-00-00'", "'2026-00-10'", "'9999-12-31'", "'26-1-1'", "20260101", "20260101101112", "0", "101", "'1000-01-01'", "'2026-01-01 24:00:00'", "'2026-12-31 23:59:59.9999999'", "'x'", "''", "NULL", "'2026-01-01T10:00:00'", "'2026-1-5 1:2:3'", "'0001-01-01'", "v", "i")
	},
	'f': func(g *generator) string {
		return g.pick("'%Y-%m-%d'", "'%a %b %c %D %d %e %f'", "'%H %h %I %i %j %k %l'", "'%M %m %p %r %S %s %T'", "'%U %u %V %v %W %w'", "'%X %x %Y %y %% %q'", "''", "'%'", "NULL", "'é%Yé'", "v")
	},
	'p': func(g *generator) string {
		return g.pick("'%Y-%m-%d'", "'%H:%i:%s'", "'%d %M %Y'", "'%Y-%m-%d %H:%i:%s.%f'", "'%a %y'", "'%j %Y'", "'%r'", "'%h:%i %p'", "'%X %V %W'", "''", "NULL")
	},
	'P': func(g *generator) string {
		return g.pick("'2026-01-31'", "'10:11:12'", "'31 January 2026'", "'2026-01-31 10:11:12.5'", "'Mon 26'", "'200 2026'", "'10:11:12 PM'", "'13:00 AM'", "'2026 10 Monday'", "'2026-02-31'", "''", "v", "dt", "NULL")
	},
	'u': func(g *generator) string {
		return g.pick("MICROSECOND", "SECOND", "MINUTE", "HOUR", "DAY", "WEEK", "MONTH", "QUARTER", "YEAR")
	},
	'U': func(g *generator) string {
		return g.pick("SECOND_MICROSECOND", "MINUTE_SECOND", "HOUR_SECOND", "DAY_SECOND", "DAY_HOUR", "YEAR_MONTH", "DAY_MICROSECOND", "HOUR_MINUTE", "DAY_MINUTE", "HOUR_MICROSECOND", "MINUTE_MICROSECOND", "MICROSECOND", "SECOND", "MINUTE", "HOUR", "DAY", "WEEK", "MONTH", "QUARTER", "YEAR")
	},
	'v': func(g *generator) string {
		return g.pick("'1:2'", "'1.5'", "'-1 2:3:4.5'", "1", "-1", "1.5", "'1 1'", "'a'", "''", "NULL", "'-5-3'", "100000", "i", "n", "'10:10'", "4294967296", "99999999999999999999")
	},
	'z': func(g *generator) string {
		return g.pick("'+00:00'", "'-05:30'", "'+14:00'", "'+15:00'", "'UTC'", "'Europe/Berlin'", "'America/New_York'", "'x'", "''", "NULL")
	},
	'r': func(g *generator) string {
		return g.pick("'a'", "'^a'", "'[a-c]+'", "'(.)(.)'", "'\\\\d+'", "'b|x'", "'.*'", "'é'", "'\\\\w$'", "'[[:alpha:]]'", "'x*'", "NULL", "'('", "''", "'a{2}'")
	},
	'm': func(g *generator) string {
		return g.pick("'i'", "'c'", "'m'", "'n'", "'u'", "'ic'", "''", "NULL", "'x'")
	},
	's': func(g *generator) string {
		return g.pick("'0123456789abcdef'", "'127.0.0.1'", "'::1'", "'1.2.3'", "'6ccd780c-baba-1026-9564-5b8c656024db'", "'YWJj'", "'YWJ'", "'fe80::1:2'", "'ff'", "'zz'", "x'00ff10'", "'a,b,c'", "'12 monkeys'", "'😀é'", "NULL", "v", "vb", "x", "'1e2'", "'-12'", "'0x1F'")
	},
}

// Calls as MySQL has them. What is between braces is replaced.
var calls = strings.Split(strings.TrimSpace(`
ABS({e})
SIGN({e})
CEILING({e})
FLOOR({e})
ROUND({e}, {i})
TRUNCATE({e}, {i})
ROUND({n}, {i})
SQRT({n})
EXP({n})
LN({n})
LOG({n})
LOG({n}, {n})
LOG2({n})
LOG10({e})
POW({n}, {n})
SIN({n})
COS({n})
TAN({n})
COT({n})
ASIN({n})
ACOS({n})
ATAN({n})
ATAN({n}, {n})
DEGREES({n})
RADIANS({n})
MOD({e}, {n})
({e} DIV {n})
CRC32({a})
CONV({a}, {i}, {i})
BIN({e})
OCT({e})
HEX({a})
HEX({e})
UNHEX({s})
BIT_COUNT({a})
(~{n})
({n} & {n})
({vb} | {vb})
({n} ^ {n})
({n} << {i})
({n} >> {i})
FORMAT({e}, {i})
FORMAT({n}, {i}, 'de_DE')
ELT({i}, {t}, {a})
FIELD({a}, {a}, {a})
FIND_IN_SET({t}, {s})
MAKE_SET({i}, {t}, {a})
EXPORT_SET({i}, {t}, {t}, ',', {i})
INTERVAL({n}, {n}, {n}, {n})
GREATEST({a}, {a})
LEAST({a}, {a}, {a})
IFNULL({a}, {a})
NULLIF({a}, {a})
COALESCE({a}, {a}, {a})
IF({c}, {a}, {a})
ISNULL({a})
ASCII({a})
ORD({a})
CHAR({n}, {i})
CHAR({i} USING utf8mb4)
CHAR_LENGTH({a})
LENGTH({a})
BIT_LENGTH({a})
CONCAT({a}, {a}, {a})
CONCAT_WS({t}, {a}, {a})
INSERT({t}, {i}, {i}, {t})
INSTR({t}, {t})
LOCATE({t}, {t}, {i})
POSITION({t} IN {t})
LEFT({a}, {i})
RIGHT({a}, {i})
SUBSTRING({a}, {i})
SUBSTRING({a}, {i}, {i})
SUBSTRING_INDEX({s}, {t}, {i})
SUBSTRING_INDEX({s}, '.', {i})
LPAD({a}, {i}, {t})
RPAD({a}, {i}, {t})
REPEAT({a}, {i})
SPACE({i})
REPLACE({a}, {t}, {t})
REVERSE({a})
TRIM({a})
TRIM(LEADING {t} FROM {t})
TRIM(TRAILING {t} FROM {t})
TRIM(BOTH {t} FROM {t})
LOWER({a})
UPPER({a})
SOUNDEX({s})
QUOTE({a})
STRCMP({a}, {a})
TO_BASE64({a})
FROM_BASE64({s})
WEIGHT_STRING({t})
HEX(WEIGHT_STRING({t} AS CHAR(3)))
({a} LIKE {t})
({a} LIKE {t} ESCAPE '|')
({a} SOUNDS LIKE {t})
CHARSET({a})
COLLATION({a})
COERCIBILITY({a})
({t} REGEXP {r})
({a} NOT REGEXP {r})
REGEXP_LIKE({t}, {r}, {m})
REGEXP_INSTR({s}, {r})
REGEXP_INSTR({s}, {r}, {i}, {i}, {i}, {m})
REGEXP_SUBSTR({s}, {r})
REGEXP_SUBSTR({s}, {r}, {i}, {i}, {m})
REGEXP_REPLACE({s}, {r}, {t})
REGEXP_REPLACE({s}, {r}, '<$0>', {i}, {i}, {m})
SHA1({a})
SHA2({a}, {i})
SHA2({a}, 256)
COMPRESS({t})
UNCOMPRESS(COMPRESS({a}))
UNCOMPRESSED_LENGTH({s})
HEX(AES_ENCRYPT({a}, {t}))
AES_DECRYPT(AES_ENCRYPT({a}, 'k'), 'k')
INET_ATON({s})
INET_NTOA({n})
INET6_ATON({s})
INET6_NTOA({s})
INET6_NTOA(INET6_ATON({s}))
IS_IPV4({s})
IS_IPV6({s})
IS_IPV4_COMPAT(INET6_ATON({s}))
IS_IPV4_MAPPED(INET6_ATON({s}))
IS_UUID({s})
UUID_TO_BIN({s})
UUID_TO_BIN({s}, {i})
BIN_TO_UUID(UUID_TO_BIN({s}), {i})
FORMAT_BYTES({n})
FORMAT_PICO_TIME({e})
ANY_VALUE({a})
RAND({i})
DATE({D})
TIME({h})
TIME({d})
TIMESTAMP({D})
TIMESTAMP({d}, {h})
YEAR({D})
MONTH({D})
DAYOFMONTH({D})
DAYOFYEAR({D})
DAYOFWEEK({D})
DAYNAME({D})
MONTHNAME({D})
WEEKDAY({D})
QUARTER({D})
WEEK({d}, {i})
WEEK({D})
WEEKOFYEAR({D})
YEARWEEK({d}, {i})
YEARWEEK({D})
LAST_DAY({D})
TO_DAYS({D})
TO_SECONDS({D})
FROM_DAYS({n})
HOUR({h})
MINUTE({h})
SECOND({h})
MICROSECOND({h})
SECOND({d})
DATEDIFF({D}, {D})
DATEDIFF({d}, {D})
TIMEDIFF({h}, {h})
TIMEDIFF({d}, {d})
ADDTIME({h}, {h})
SUBTIME({d}, {h})
ADDTIME({D}, {h})
DATE_ADD({D}, INTERVAL {v} {U})
DATE_SUB({d}, INTERVAL {v} {U})
DATE_ADD({h}, INTERVAL {v} {U})
DATE_SUB(tm, INTERVAL {v} {U})
DATE_ADD({d}, INTERVAL {n} {u})
({d} + INTERVAL {i} {u})
TIMESTAMPADD({u}, {n}, {D})
TIMESTAMPDIFF({u}, {D}, {D})
TIMESTAMPDIFF({u}, {d}, {d})
EXTRACT({U} FROM {D})
EXTRACT({U} FROM {d})
EXTRACT({U} FROM {h})
DATE_FORMAT({D}, {f})
DATE_FORMAT({d}, {f})
TIME_FORMAT({h}, {f})
STR_TO_DATE({P}, {p})
GET_FORMAT(DATE, 'USA')
MAKEDATE({n}, {i})
MAKETIME({n}, {i}, {n})
SEC_TO_TIME({n})
SEC_TO_TIME({e})
TIME_TO_SEC({h})
PERIOD_ADD({n}, {n})
PERIOD_DIFF({n}, {n})
UNIX_TIMESTAMP({D})
UNIX_TIMESTAMP({d})
FROM_UNIXTIME({e})
FROM_UNIXTIME({n})
FROM_UNIXTIME({n}, {f})
CONVERT_TZ({D}, {z}, {z})
CONVERT_TZ({d}, {z}, {z})
CAST({a} AS SIGNED)
CAST({e} AS UNSIGNED)
CAST({e} AS DECIMAL(10,2))
CAST({a} AS DECIMAL(5,0))
CAST({e} AS DECIMAL(65,30))
CAST({a} AS DOUBLE)
CAST({e} AS FLOAT)
CAST({a} AS CHAR)
CAST({a} AS CHAR(3))
CAST({a} AS BINARY)
CAST({a} AS BINARY(3))
CAST({D} AS DATE)
CAST({D} AS DATETIME)
CAST({h} AS TIME)
CAST({h} AS TIME(2))
CAST({d} AS TIME(3))
CAST({n} AS YEAR)
CAST({D} AS YEAR)
CONVERT({t} USING utf8mb4)
({t} COLLATE utf8mb4_bin = {t})
({a} IN ({a}, {a}))
({a} BETWEEN {a} AND {a})
({a} = {a})
({a} < {a})
({h} = tm)
({D} < dt)
({D} = dm)
({n} + {e})
({e} * {n})
({e} / {n})
({a} + {a})
({a} - {a})
`), "\n")

// Aggregates that the other kinds of statements do not have.
var totals = strings.Split(strings.TrimSpace(`
GROUP_CONCAT({a} ORDER BY id)
GROUP_CONCAT({a}, {a} ORDER BY id DESC SEPARATOR '|')
GROUP_CONCAT(DISTINCT {n} ORDER BY 1)
GROUP_CONCAT(DISTINCT i, ti ORDER BY i, ti)
BIT_AND({a})
BIT_OR({n})
BIT_XOR({a})
STD({n})
STDDEV_SAMP({n})
VAR_POP({n})
VAR_SAMP({a})
MIN({a})
MAX({a})
SUM({a})
AVG({a})
MIN(tm)
MAX(e)
`), "\n")

// fillIn replaces the letters between braces.
func (g *generator) fillIn(call string) string {
	var b strings.Builder
	for {
		i := strings.IndexByte(call, '{')
		if i < 0 {
			return b.String() + call
		}
		j := i + strings.IndexByte(call[i:], '}')
		b.WriteString(call[:i])
		if f := arguments[call[i+1]]; f != nil && j == i+2 {
			b.WriteString(f(g))
		} else {
			b.WriteString(call[i+1 : j])
		}
		call = call[j+1:]
	}
}

func init() {
	statements = append(statements,
		kind{"functions", func(g *generator) string {
			g.tables = nil
			return "SELECT id, " + g.fillIn(g.pick(calls...)) + " AS x1 FROM a1"
		}, false},
		kind{"aggregates", func(g *generator) string {
			g.tables = nil
			by := g.pick("", " GROUP BY ti", " GROUP BY v")
			return fmt.Sprintf("SELECT %s AS x1, %s AS x2 FROM a1%s%s", g.fillIn(g.pick(totals...)), g.fillIn(g.pick(totals...)), g.where(), by)
		}, false})
}
