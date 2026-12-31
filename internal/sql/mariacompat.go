package sql

import (
	"errors"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// erConstraintFailed is MariaDB's error for a violated CHECK.
const erConstraintFailed = 4025

var (
	between = regexp.MustCompile("[`'](?:[^`']|``)*[`']")
	// clauses are the parts of a statement as MySQL's messages and MariaDB's name them.
	clauses = strings.NewReplacer("in 'field list'", "in 'SELECT'", "in 'where clause'", "in 'WHERE'", "in 'on clause'", "in 'ON'", "in 'group statement'", "in 'GROUP BY'",
		"in 'order clause'", "in 'ORDER BY'", "in 'having clause'", "in 'HAVING'")
)

// inMariaDB turns an error that MariaDB does not have, or has with another
// text, into the one that it has instead.
func inMariaDB(err error) error {
	var my *mysql.MyError
	if !errors.As(err, &my) {
		return err
	}
	name := func(i int) string {
		if all := between.FindAllString(my.Message, i+1); len(all) > i {
			return "`" + strings.Trim(all[i], "`'") + "`"
		}
		return "``"
	}
	give := func(code uint16, state, message string) error {
		return &mysql.MyError{Code: code, State: state, Message: message}
	}
	if my.Code >= 4110 && my.Code <= 4171 { // MySQL has others with these numbers
		return give(my.Code, "HY000", my.Message)
	}
	switch my.Code {
	case mysql.ER_PARSE_ERROR:
		return give(my.Code, my.State, strings.Replace(my.Message, "your MySQL server version", "your MariaDB server version", 1))
	case mysql.ER_BAD_FIELD_ERROR, mysql.ER_NON_UNIQ_ERROR:
		return give(my.Code, my.State, clauses.Replace(my.Message))
	case mysql.ER_OPTION_PREVENTS_STATEMENT:
		return give(my.Code, my.State, strings.Replace(my.Message, "The MySQL server", "The MariaDB server", 1))
	case 3948:
		return give(4166, "HY000", "The used command is not allowed because the MariaDB server or client has disabled the local infile capability")
	case 3821, 3940:
		return give(mysql.ER_CANT_DROP_FIELD_OR_KEY, "42000", "Can't DROP CONSTRAINT "+name(0)+"; check that it exists")
	case 3730:
		return give(mysql.ER_ROW_IS_REFERENCED, "23000", "Cannot delete or update a parent row: a foreign key constraint fails")
	case 7001:
		return give(4097, "HY000", "Compressed column "+strings.ReplaceAll(name(0), "`", "'")+" can't be used in key specification")
	case 3763:
		what := my.Message[strings.LastIndex(my.Message, ":")+1:]
		return give(1901, "HY000", "Function or expression '"+strings.Trim(what, " .")+"()' cannot be used in the GENERATED ALWAYS AS clause of "+name(0))
	case 3770:
		what := my.Message[strings.LastIndex(my.Message, ":")+1:]
		return give(1901, "HY000", "Function or expression '"+strings.Trim(what, " .")+"()' cannot be used in the DEFAULT clause of "+name(0))
	case 3814:
		what := my.Message[strings.LastIndex(my.Message, ":")+1:]
		return give(1901, "HY000", "Function or expression '"+strings.Trim(what, " .")+"()' cannot be used in the CHECK clause of "+name(0))
	case 3815, 3816:
		return give(1901, "HY000", "Function or expression cannot be used in the CHECK clause of "+name(0))
	case 3109, 3818, 3768:
		return give(1901, "HY000", "Function or expression 'AUTO_INCREMENT' cannot be used in the definition of "+name(0))
	case 3108, 3959, 3837:
		return give(mysql.ER_BAD_FIELD_ERROR, "42S22", "Unknown column "+name(0)+" in 'the definition of the table'")
	case 3024:
		return give(1969, "70100", "Query execution was interrupted (max_statement_time exceeded)")
	case erLockNowait:
		return give(mysql.ER_LOCK_WAIT_TIMEOUT, "HY000", "Lock wait timeout exceeded; try restarting transaction")
	}
	return err
}

// malformedKey is MariaDB's error for all that can be wrong with a foreign key.
func malformedKey(schema, table string, err error) error {
	var my *mysql.MyError
	if !errors.As(err, &my) || !slices.Contains([]uint16{1215, 1822, 1824, 1826, 3104, 3733, 3734, 3780, 6125}, my.Code) {
		return err
	}
	return mysql.NewError(mysql.ER_CANT_CREATE_TABLE, "Can't create table "+quoteName(schema)+"."+quoteName(table)+" (errno: 150 \"Foreign key constraint is incorrectly formed\")")
}

// versionNumbers are the versions as in /*!80000 */.
var versionNumbers = [...]int{store.MySQL97: 90704, store.MySQL80: 80046, store.MariaDB: 130102}

// versioned blanks the comments whose text is for other versions, and the marks
// of those for this one. The rest stays at its place.
func (s *Session) versioned(query string) string {
	var out []byte
	blank := func(from, to int) {
		if out == nil {
			out = []byte(query)
		}
		for i := from; i < to; i++ {
			out[i] = ' '
		}
	}
	maria := s.maria()
	depth := 0 // comments whose text counts
	for i := 0; i < len(query); i++ {
		rest := query[i:]
		switch c := query[i]; {
		case c == '\'' || c == '"' || c == '`':
			l := &lexer{text: query, at: i, mode: s.modes.parser}
			l.quoted(c)
			i = l.at - 1
		case c == '#' || strings.HasPrefix(rest, "--") && (len(rest) == 2 || rest[2] <= ' '):
			end := strings.IndexByte(rest, '\n')
			if end < 0 {
				end = len(rest)
			}
			i += end
		case strings.HasPrefix(rest, "*/") && depth > 0:
			blank(i, i+2)
			depth--
			i++
		case strings.HasPrefix(rest, "/*!") || maria && strings.HasPrefix(rest, "/*M!"):
			start := i + strings.IndexByte(rest, '!') + 1
			end := start
			for end < len(query) && end < start+6 && query[end] >= '0' && query[end] <= '9' {
				end++
			}
			n, _ := strconv.Atoi(query[start:end])
			if known := end-start == 0 || end-start >= 5 && n <= versionNumbers[s.compat] && !(maria && query[i+2] == '!' && n >= 50700 && n <= 99999); known {
				blank(i, end)
				depth++
				i = end - 1
				continue
			}
			i = endOfComment(query, i) // with those inside
		case strings.HasPrefix(rest, "/*"):
			end := strings.Index(rest[2:], "*/")
			if end < 0 {
				return query
			}
			i += end + 3
		}
	}
	if out == nil {
		return query
	}
	return string(out)
}

// endOfComment returns the position of the last character of the comment at i,
// which may have others in it.
func endOfComment(query string, i int) int {
	depth := 0
	for ; i < len(query)-1; i++ {
		switch query[i : i+2] {
		case "/*":
			depth++
			i++
		case "*/":
			i++
			if depth--; depth == 0 {
				return i
			}
		}
	}
	return len(query)
}

// freeWords are reserved in MySQL but not in MariaDB.
var freeWords = map[string]bool{}

func init() {
	for _, w := range strings.Fields("cube cume_dist dense_rank empty first_value function grouping groups lag last_value lateral lead library nth_value ntile of parallel " +
		"percent_rank qualify rank row_number stored system tablesample virtual window get optimizer_costs manual") {
		freeWords[w] = true
	}
}

// quoteNames puts such words in quotes where they cannot be a function.
func quoteNames(query string, mode pmysql.SQLMode) string {
	l := &lexer{text: query, mode: mode}
	var b strings.Builder
	at := 0
	var before token
	for t := l.next(); t.kind != 0; {
		next := l.next()
		if t.kind == 'w' && freeWords[strings.ToLower(t.text)] && next.text != "(" && !before.is("update") && !before.is("share") && !before.is("with") {
			b.WriteString(query[at:t.at] + "`" + t.text + "`")
			at = t.at + len(t.text)
		}
		before, t = t, next
	}
	if at == 0 {
		return query
	}
	return b.String() + query[at:]
}

// mariaVariables adds the variables that only MariaDB has and that clients read
// or set. Like those about memory and the optimizer they mostly change nothing.
func mariaVariables() {
	add := func(name string, v sysVar) {
		if sysVars[name] == nil {
			v.in = []store.Compat{store.MariaDB}
			sysVars[name] = &v
		}
	}
	for name, value := range map[string]string{"old_mode": "", "note_verbosity": "basic,explain", "character_set_collations": "utf8mb4=utf8mb4_uca1400_ai_ci",
		"histogram_type": "JSON_HB", "use_stat_tables": "PREFERABLY_FOR_QUERIES", "alter_algorithm": "DEFAULT", "log_slow_verbosity": "", "default_regex_flags": "", "query_cache_type": "OFF", defaultDistance: "euclidean"} {
		add(name, sysVar{value: store.StringValue(value)})
	}
	for name, value := range map[string]uint64{"histogram_size": 254, "optimizer_use_condition_selectivity": 4, "optimizer_selectivity_sampling_limit": 100, "optimizer_max_sel_args": 16000,
		"in_predicate_conversion_threshold": 1000, "expensive_subquery_limit": 100, "join_cache_level": 2, "join_buffer_space_limit": 2097152, "max_rowid_filter_size": 131072,
		"max_recursive_iterations": 1000, "analyze_max_length": math.MaxUint32, "column_compression_threshold": 100, "log_slow_rate_limit": 1, "progress_report_time": 5, "query_cache_size": 0,
		"query_cache_limit": 1048576, "query_cache_min_res_unit": 4096, "rowid_merge_buff_size": 8388608, "tmp_memory_table_size": 16777216, "tmp_disk_table_size": math.MaxUint64,
		"mrr_buffer_size": 262144, "max_session_mem_used": math.MaxInt64, "max_open_cursors": 50, "innodb_stats_persistent_sample_pages": 20, "myisam_sort_buffer_size": 134216704, "myisam_repair_threads": 1,
		"idle_transaction_timeout": 0, "idle_readonly_transaction_timeout": 0, "idle_write_transaction_timeout": 0, "gtid_domain_id": 0, "max_password_errors": math.MaxUint32, "max_delayed_threads": 20, "binlog_commit_wait_count": 0, "binlog_commit_wait_usec": 100000,
		"mhnsw_default_m": 6, "mhnsw_ef_search": 20, "mhnsw_max_cache_size": 16777216} {
		add(name, sysVar{value: plainNumber(value), kind: 'n', high: math.MaxUint64})
	}
	for name, on := range map[string]uint64{"check_constraint_checks": 1, "query_cache_wlock_invalidate": 0, "binlog_annotate_row_events": 1, "log_slow_query": 0, "innodb_stats_persistent": 1, "old_passwords": 0} {
		add(name, sysVar{value: plainNumber(on), kind: 'b'})
	}
	for name, value := range map[string]string{"analyze_sample_percentage": "100.000000", "log_slow_query_time": "10.000000"} {
		d, _ := store.ParseDecimal(value)
		add(name, sysVar{value: d, kind: 'f'})
	}
	add("wsrep_on", sysVar{value: store.IntValue(0), kind: 'b', fixed: true})
	add("standard_compliant_cte", sysVar{value: store.IntValue(1), kind: 'b', fixed: true})
	for name, value := range map[string]string{"have_query_cache": "NO", "have_openssl": "YES", "have_compress": "YES", "have_crypt": "NO", "have_geometry": "YES", "have_profiling": "NO",
		"have_dynamic_loading": "NO", "have_rtree_keys": "YES", "have_symlink": "DISABLED"} {
		add(name, sysVar{value: store.StringValue(value), fixed: true, scope: 'g'})
	}
}

// unnamed begins the names given to columns of expressions that have none of
// their own.
func (s *Session) unnamed() string {
	if s.maria() {
		return "My_exp_"
	}
	return "Name_exp_"
}

// valueName is the name of a column of VALUES in MariaDB: the first row's text.
func (s *Session) valueName(e ast.ExprNode) string {
	if v, isValue := e.(*driver.ValueExpr); isValue {
		if x, err := literal(v); err == nil {
			if x.IsNull() {
				return "NULL"
			}
			return x.String()
		}
	}
	return s.expression(expressionText(e))
}
