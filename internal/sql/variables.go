package sql

import (
	"cmp"
	"math"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/binlog"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Settings are shared by all sessions of a server.
type Settings struct {
	// BulkLoad is the initial value of fundb_bulk_load in new sessions.
	BulkLoad atomic.Bool
	// values are what SET GLOBAL has changed since the server started. New
	// sessions start with them.
	values sync.Map // string to store.Value
	locks  tableLocks
	// Memory is how much the process may use before statements that need more fail, and
	// TransactionMemory what the changes of one transaction may need, see
	// TransactionLimit. 0 is for any amount.
	Memory, TransactionMemory int64
	// LoadDirectory has the files for LOAD DATA without LOCAL and of INTO OUTFILE, "" if
	// there are none.
	LoadDirectory string
	// Spool is where files are made that DuckDB writes, "" for the usual directory, and
	// DuckDB the path of its library, "" for the usual places.
	Spool, DuckDB string
	// StorageHosts are the patterns for hosts to which tenants can export.
	StorageHosts []string

	xids        sync.Map     // XID.Key to *Session, of XA transactions that are not prepared yet
	short, full atomic.Bool  // there is not much memory left, or none
	looks       atomic.Int64 // how often the guard has looked

	sessions   sessions
	held       atomic.Int64  // bytes of results that wait, see delivery
	streams    atomic.Int64  // statements that pass their rows on as they come
	compat     atomic.Uint32 // store.Compat, see Compat
	counters   *status       // see status
	statusOnce sync.Once
	shapes     shapes
	// AuthPlugin is how new accounts log in unless they say it, "" for what is
	// usual in the compatibility mode.
	AuthPlugin string
	// Secret is the key for passwords of other servers, nil if there is none.
	Secret []byte

	// Meter counts and limits what a tenant uses, nil if the server is not for one.
	Meter *store.Meter
	// Accounts do so for the accounts of the instance.
	Accounts *store.AccountMeters

	log      *binlog.Log  // see binlog
	replicas sync.Map     // *Session to replicaHost
	dumps    sync.Map     // *Session to *binlog.Progress, for those that get the binary log
	working  sync.Map     // channels that this server replicates, name to *replicaWorker
	eventsAt atomic.Int64 // when events were last executed, in microseconds
}

// Sessions returns the sessions with a connection.
func (g *Settings) Sessions() []*Session { return g.sessions.list() }

// Connections returns their number.
func (g *Settings) Connections() int { return g.sessions.size() }

// sysVar describes a system variable.
type sysVar struct {
	value store.Value    // default
	scope byte           // 's': only of a session, 'g': only global, 0: both
	kind  byte           // 'b': ON or OFF, 'n': number, 'f': number with a fraction, 0: text
	fixed bool           // cannot be changed in FunDB
	in    []store.Compat // the modes that have it, all if nil
	// low and high are the limits of a number, which is set to the nearest.
	low, high uint64
	one       []string // the only values, which numbers from 0 on stand for as well
	step      uint64   // of which it is a multiple, if not 0
}

func plainNumber(n uint64) store.Value {
	if n > math.MaxInt64 {
		return store.UintValue(n)
	}
	return store.IntValue(int64(n))
}

// bulkLoad is the setting that lets FunDB commit a transaction in parts when it
// gets near FoundationDB's limits, for loading data with programs that use few
// large transactions. ROLLBACK then undoes only the last part.
const bulkLoad = "fundb_bulk_load"

// lockMode is the setting for what happens to transactions that change the same
// rows; see store.LockMode.
const lockMode = "fundb_lock_mode"

var lockModes = map[string]store.LockMode{"LOCAL": store.LockLocal, "OPTIMISTIC": store.LockOptimistic, "PESSIMISTIC": store.LockPessimistic}

// terminology tells whether SHOW CREATE EVENT uses words that older servers understand.
const terminology = "terminology_use_previous"

// eventScheduler turns the execution of events on, for all servers of the keyspace.
const eventScheduler = "event_scheduler"

// MaxAllowedPacket is the largest statement a client may send.
const MaxAllowedPacket = 64 << 20

// sysVars are the system variables. Those about memory and the optimizer keep
// what is set, but change nothing here: FunDB has no use for them.
var sysVars = map[string]*sysVar{}

func init() {
	str := store.StringValue
	fixed := func(name string, v store.Value) { sysVars[name] = &sysVar{value: v, fixed: true} }
	flag := func(on uint64, names string) {
		for _, n := range strings.Fields(names) {
			sysVars[n] = &sysVar{value: plainNumber(on), kind: 'b'}
		}
	}
	count := func(name string, v, low, high uint64) {
		sysVars[name] = &sysVar{value: plainNumber(v), kind: 'n', low: low, high: high}
	}
	text := func(name, v string) { sysVars[name] = &sysVar{value: str(v)} }

	fixed("version", str(VersionOf(store.MySQL97)))
	fixed("version_comment", str("FunDB, a MySQL-compatible layer on FoundationDB"))
	fixed("version_compile_os", str("Linux"))
	fixed("version_compile_machine", str("x86_64"))
	fixed("protocol_version", store.IntValue(10))
	fixed("max_allowed_packet", store.IntValue(MaxAllowedPacket))
	fixed("lower_case_table_names", store.IntValue(0))
	fixed("system_time_zone", str("UTC"))
	fixed("init_connect", str(""))
	fixed("license", str("Apache-2.0"))
	fixed("character_set_system", str("utf8mb3"))
	text("character_set_server", "utf8mb4")
	fixed("character_set_database", str("utf8mb4"))
	text("collation_server", collationName)
	fixed("auto_increment_increment", store.IntValue(1))
	fixed("auto_increment_offset", store.IntValue(1))
	fixed("lc_time_names", str("en_US"))
	sysVars["block_encryption_mode"] = &sysVar{value: str("aes-128-ecb")}
	fixed("have_ssl", str("DISABLED"))
	for _, n := range []string{"version", "version_comment", "version_compile_os", "version_compile_machine", "protocol_version",
		"lower_case_table_names", "system_time_zone", "license", "character_set_system", "have_ssl"} {
		sysVars[n].scope = 'g'
	}

	flag(1, `autocommit foreign_key_checks unique_checks sql_notes sql_quote_show_create sql_big_selects
		windowing_use_high_precision explicit_defaults_for_timestamp sql_log_bin restrict_fk_on_non_standard_key`)
	flag(0, `transaction_read_only tx_read_only big_tables sql_buffer_result sql_warnings end_markers_in_json old_alter_table
		keep_files_on_create sql_auto_is_null low_priority_updates sql_safe_updates new print_identified_with_as_hex
		show_create_table_skip_secondary_engine show_create_table_verbosity sql_require_primary_key sql_generate_invisible_primary_key profiling`)
	count("sort_buffer_size", 262144, 32768, math.MaxUint64)
	count("join_buffer_size", 262144, 128, math.MaxUint64)
	count("read_buffer_size", 131072, 8192, 2147479552)
	count("read_rnd_buffer_size", 262144, 1, 2147483647)
	count("max_heap_table_size", 16777216, 16384, 18446744073709550592)
	count("tmp_table_size", 16777216, 1024, math.MaxUint64)
	count("bulk_insert_buffer_size", 8388608, 0, math.MaxUint64)
	count("set_operations_buffer_size", 262144, 16384, 1073741824)
	count("group_concat_max_len", 1024, 4, math.MaxUint64)
	count("sql_select_limit", math.MaxUint64, 0, math.MaxUint64)
	count("div_precision_increment", 4, 0, 30)
	count("cte_max_recursion_depth", maxRecursion, 0, math.MaxUint32)
	count("max_sp_recursion_depth", 0, 0, 255)
	count("max_sort_length", 1024, 4, 8388608)
	count("max_points_in_geometry", defaultMostPoints, 3, 1048576)
	count("max_length_for_sort_data", 4096, 4, 8388608)
	count("max_join_size", math.MaxUint64, 1, math.MaxUint64)
	count("max_seeks_for_key", math.MaxUint64, 1, math.MaxUint64)
	count("eq_range_index_dive_limit", 200, 0, math.MaxUint32)
	count("range_optimizer_max_mem_size", 8388608, 0, math.MaxUint64)
	count("optimizer_search_depth", 62, 0, 62)
	count("optimizer_prune_level", 1, 0, 1)
	count("optimizer_max_subgraph_pairs", 100000, 1, math.MaxInt32)
	flag(0, "innodb_snapshot_isolation") // MariaDB's, and there it is on
	flag(1, detachXA)
	sysVars[detachXA].in = []store.Compat{store.MySQL97, store.MySQL80}
	count(maxPrepared, 10000, 0, math.MaxInt64)
	sysVars[maxPrepared].scope = 'g'
	count("lock_wait_timeout", 31536000, 1, 31536000)
	count("innodb_lock_wait_timeout", 50, 1, 1073741824)
	count("max_execution_time", 0, 0, math.MaxUint32)
	count("wait_timeout", 28800, 1, 31536000)
	count("interactive_timeout", 28800, 1, 31536000)
	count("net_write_timeout", 60, 1, 31536000)
	count("net_read_timeout", 30, 1, 31536000)
	count("net_buffer_length", 16384, 1024, 1048576)
	count("information_schema_stats_expiry", 0, 0, 31536000)
	count("profiling_history_size", 15, 0, 100)
	count("preload_buffer_size", 32768, 1024, 1073741824)
	count("explain_json_format_version", 2, 1, 2)
	sysVars["explain_json_format_version"].in = []store.Compat{store.MySQL97}
	count("min_examined_row_limit", 0, 0, math.MaxUint64)
	count("table_open_cache", 4000, 1, 524288)
	count("connect_timeout", 10, 2, 31536000)
	count(parallelWorkers, 0, 0, 1024)
	for _, n := range []string{"table_open_cache", "connect_timeout", parallelWorkers} {
		sysVars[n].scope = 'g'
	}
	sysVars["long_query_time"] = &sysVar{value: store.FloatValue(10), kind: 'f', high: 31536000}
	sysVars["max_statement_time"] = &sysVar{value: store.FloatValue(0), kind: 'f', high: 31536000} // from MariaDB
	sysVars["timestamp"] = &sysVar{scope: 's', kind: 'f', high: math.MaxUint32}
	for _, n := range []string{"last_insert_id", "identity"} {
		sysVars[n] = &sysVar{value: store.IntValue(0), scope: 's', kind: 'n', high: math.MaxUint64}
	}
	for _, n := range []string{"warning_count", "error_count"} {
		sysVars[n] = &sysVar{scope: 's', kind: 'n', fixed: true}
	}
	text(lockMode, "PESSIMISTIC")
	flag(0, "local_infile") // on in MariaDB
	sysVars["local_infile"].scope = 'g'
	fixed("port", store.IntValue(0))
	fixed("socket", str(""))
	fixed("bind_address", str(""))
	fixed("skip_networking", store.IntValue(0))
	sysVars["skip_networking"].kind = 'b'
	fixed("hostname", str(""))
	flag(0, "require_secure_transport")
	for _, n := range []string{"port", "socket", "bind_address", "skip_networking", "hostname", "require_secure_transport"} {
		sysVars[n].scope = 'g'
	}
	fixed("secure_file_priv", store.Value{})
	sysVars["secure_file_priv"].scope = 'g'
	text(loadCommit, "OFF")
	sysVars[bulkLoad] = &sysVar{value: store.IntValue(0), kind: 'b'}

	flag(0, `session_track_state_change global_connection_memory_tracking
		general_log slow_query_log log_bin_trust_function_creators innodb_strict_mode offline_mode read_only super_read_only`)
	flag(1, "session_track_schema show_gipk_in_create_table_and_information_schema innodb_table_locks")
	text("session_track_system_variables", "time_zone,autocommit,character_set_client,character_set_results,character_set_connection")
	text("session_track_transaction_info", "OFF")
	count("default_week_format", 0, 0, 7)
	count("max_prepared_stmt_count", 16382, 0, 4194304)
	count("host_cache_size", 279, 0, 65536)
	count("server_id", 0, 0, math.MaxUint32) // 0: that of the keyspace
	count("sql_replica_skip_counter", 0, 0, math.MaxUint32)
	count("sql_slave_skip_counter", 0, 0, math.MaxUint32)
	text("gtid_purged", "")
	text("gtid_slave_pos", "")
	fixed("gtid_executed", str(""))
	fixed("server_uuid", str(""))
	for _, n := range []string{memoryLimit, transactionMemory} {
		fixed(n, store.IntValue(0))
		sysVars[n].scope, sysVars[n].kind = 'g', 'n'
	}
	text("gtid_next", "AUTOMATIC")
	sysVars["gtid_next"].scope = 's'
	fixed("gtid_mode", str("ON"))
	fixed("enforce_gtid_consistency", str("ON"))
	count(scriptMemory, 8<<20, 3<<20, 1<<30)
	count(scriptLog, 1<<20, 10<<10, 1<<30)
	fixed("js_lang.max_mem_size_hard_limit_factor", store.IntValue(0))
	flag(0, logScripts)
	sysVars[scriptMemory].step = 1024
	for _, name := range []string{scriptMemory, scriptLog, logScripts} {
		sysVars[name].scope = 'g'
	}
	flag(1, "sql_log_bin innodb_ft_enable_stopword")
	text(binlogMode, "OFF")
	sysVars[terminology] = &sysVar{value: store.StringValue("NONE"), one: []string{"NONE", "BEFORE_8_0_26", "BEFORE_8_2_0"}, in: []store.Compat{store.MySQL97, store.MySQL80}}
	sysVars[eventScheduler] = &sysVar{value: store.StringValue("ON"), scope: 'g', one: []string{"OFF", "ON"}}
	text(compatMode, store.MySQL97.String())
	count(zipLevel, 6, 0, 9)
	count(zipThreshold, 96, 1, math.MaxUint64)
	count(zstdLevel, 3, 1, 22)
	for _, n := range []string{zipLevel, zipThreshold, zstdLevel} {
		sysVars[n].scope = 'g'
	}
	count(mariaZipLevel, 6, 1, 9)
	count(mariaThreshold, 100, 0, math.MaxUint32)
	for _, n := range []string{mariaZipLevel, mariaThreshold} {
		sysVars[n].in = []store.Compat{store.MariaDB}
	}
	flag(1, fastLoading)
	flag(1, indexTexts)
	flag(0, longTransactions)
	count(longHistory, store.DefaultMaxHistory, 1<<20, math.MaxInt64)
	flag(0, largeTransactions)
	count(largeSize, 0, 0, math.MaxInt64)
	for _, n := range []string{longTransactions, longHistory, largeTransactions, largeSize} {
		sysVars[n].scope = 'g'
	}
	count("binlog_expire_logs_seconds", store.DefaultLogExpire, 0, math.MaxUint32)
	fixed("log_bin", store.IntValue(0))
	fixed("binlog_checksum", str("CRC32"))
	fixed("binlog_row_metadata", str("FULL"))
	text("binlog_row_image", "FULL")
	fixed("binlog_row_value_options", str(""))
	fixed("binlog_transaction_compression", store.IntValue(0))
	fixed("log_bin_basename", str("binlog"))
	fixed("max_binlog_size", store.IntValue(binlog.FileSize))
	fixed("log_replica_updates", store.IntValue(1))
	fixed("log_slave_updates", store.IntValue(1))
	for _, n := range []string{"log_bin", "binlog_transaction_compression", "log_replica_updates", "log_slave_updates"} {
		sysVars[n].kind = 'b'
	}
	sysVars["sql_log_bin"].scope = 's'
	count("thread_cache_size", 9, 0, 16384)
	count("max_connections", 151, 1, 100000)
	count("connection_memory_limit", math.MaxUint64, 2097152, math.MaxUint64)
	count("connection_memory_chunk_size", 8192, 0, 536870912)
	count("parser_max_mem_size", math.MaxUint64, 10000000, math.MaxUint64)
	fixed("thread_handling", str("one-thread-per-connection"))
	fixed("tmpdir", str("/tmp"))
	fixed("disabled_storage_engines", str(""))
	fixed("innodb_page_size", store.IntValue(16384))
	fixed("innodb_version", str(strings.SplitN(VersionOf(store.MySQL97), "-", 2)[0]))
	fixed("innodb_read_only", store.IntValue(0))
	sysVars["innodb_read_only"].kind = 'b'
	for _, n := range strings.Fields(`thread_handling tmpdir disabled_storage_engines innodb_page_size innodb_version innodb_read_only max_prepared_stmt_count host_cache_size server_id
		sql_replica_skip_counter sql_slave_skip_counter gtid_purged gtid_slave_pos gtid_executed server_uuid gtid_mode enforce_gtid_consistency
		fundb_binlog fundb_compatibility binlog_expire_logs_seconds binlog_row_image log_bin binlog_checksum binlog_row_metadata log_bin_basename max_binlog_size log_replica_updates log_slave_updates
		thread_cache_size max_connections general_log slow_query_log log_bin_trust_function_creators offline_mode read_only super_read_only global_connection_memory_tracking`) {
		sysVars[n].scope = 'g'
	}
	text("updatable_views_with_limit", "YES")
	sysVars["pseudo_thread_id"] = &sysVar{value: store.IntValue(0), scope: 's', kind: 'n', high: math.MaxUint32}
	sysVars["insert_id"] = &sysVar{value: store.IntValue(0), scope: 's', kind: 'n', high: math.MaxUint64}

	text("sql_mode", DefaultMode)
	text("transaction_isolation", "REPEATABLE-READ")
	text("tx_isolation", "REPEATABLE-READ")
	text("time_zone", "SYSTEM")
	text("completion_type", "NO_CHAIN")
	count("max_error_count", 1024, 0, 65535)
	text("collation_connection", collationName)
	text("collation_database", collationName)
	text("default_collation_for_utf8mb4", collationName)
	for _, n := range []string{"character_set_client", "character_set_connection", "character_set_results"} {
		text(n, "utf8mb4")
	}
	text("default_storage_engine", engineName)
	text("default_tmp_storage_engine", engineName)
	text("internal_tmp_mem_storage_engine", "TempTable")
	text("explain_format", "TREE")
	sysVars["explain_format"].one = []string{"TRADITIONAL", "TRADITIONAL_STRICT", "TREE", "JSON"}
	sysVars["explain_format"].in = []store.Compat{store.MySQL97, store.MySQL80}
	text("binlog_format", "ROW")
	text("optimizer_switch", "")
	text("optimizer_trace", "enabled=off,one_line=off")
	text("character_set_filesystem", binaryName)
	flag(0, "sql_log_off log_queries_not_using_indexes")
	sysVars["log_queries_not_using_indexes"].scope = 'g'
	for _, n := range []string{"rand_seed1", "rand_seed2"} {
		sysVars[n] = &sysVar{value: store.IntValue(0), scope: 's', kind: 'n', high: math.MaxUint64}
	}
	text("log_output", "FILE")
	count("table_definition_cache", 2000, 400, 524288)
	count("innodb_parallel_read_threads", 4, 1, 256) // MySQL Shell sets it
	count("innodb_ddl_threads", 4, 1, 64)
	count("innodb_ddl_buffer_size", 1048576, 65536, math.MaxUint32)
	fixed("lc_messages", str("en_US"))
	fixed("partial_revokes", store.IntValue(0))
	fixed("authentication_policy", str("*,,"))
	fixed("ft_boolean_syntax", str("+ -><()~*:\"\"&|"))
	fixed("innodb_ft_min_token_size", store.IntValue(store.MinWord))
	fixed("innodb_ft_max_token_size", store.IntValue(store.MaxWord))
	for _, n := range []string{"innodb_ft_server_stopword_table", "innodb_ft_user_stopword_table"} {
		fixed(n, store.Value{})
	}
	fixed("ngram_token_size", store.IntValue(store.NgramSize))
	recall, _ := store.ParseDecimal("0.95")
	sysVars[vectorRecall] = &sysVar{value: recall, kind: 'f'}
	fixed("enable_cascade_triggers", store.IntValue(0))
	sysVars["enable_cascade_triggers"].in = []store.Compat{store.MySQL97}
	fixed("default_authentication_plugin", str(mysql.AUTH_CACHING_SHA2_PASSWORD))
	sysVars["default_authentication_plugin"].in = []store.Compat{store.MySQL80}
	for _, n := range []string{"partial_revokes", "enable_cascade_triggers"} {
		sysVars[n].kind = 'b'
	}
	for _, n := range []string{"partial_revokes", "authentication_policy", "ft_boolean_syntax", "default_authentication_plugin"} {
		sysVars[n].scope = 'g'
	}
	mariaVariables()
}

func globalOnly(name string) error {
	return mysql.NewError(mysql.ER_INCORRECT_GLOBAL_LOCAL_VAR, "Variable '"+name+"' is a GLOBAL variable")
}

// systemVar reads a variable, of the server if global is set.
func (s *Session) systemVar(name string, global bool) (store.Value, error) {
	v := sysVars[name]
	if v == nil || v.in != nil && !slices.Contains(v.in, s.compat) {
		return store.Value{}, mysql.NewDefaultError(mysql.ER_UNKNOWN_SYSTEM_VARIABLE, name)
	}
	switch name {
	case "secure_file_priv":
		if s.global.LoadDirectory != "" {
			return store.StringValue(s.global.LoadDirectory), nil
		}
		return store.Value{}, nil
	case "gtid_executed":
		text, err := s.executedGTIDs()
		return store.StringValue(text), err
	case "gtid_purged":
		text, err := s.purgedGTIDs()
		return store.StringValue(text), err
	case eventScheduler:
		on, err := s.db.EventsOn()
		if on {
			return store.StringValue("ON"), toMySQL(err)
		}
		return store.StringValue("OFF"), toMySQL(err)
	case binlogMode, "log_bin", "binlog_expire_logs_seconds", "binlog_row_image":
		return s.binlogSetting(name)
	case longTransactions, longHistory, largeTransactions, largeSize:
		return s.longSetting(name)
	case compatMode:
		c, err := s.db.Compat()
		return store.StringValue(c.String()), toMySQL(err)
	case "version":
		return store.StringValue(VersionOf(s.compat)), nil
	case "gtid_slave_pos":
		text, err := s.mariaPosition()
		return store.StringValue(text), err
	case memoryLimit:
		return store.IntValue(s.global.Memory), nil
	case transactionMemory:
		return store.IntValue(s.global.TransactionLimit()), nil
	case "server_uuid", "server_id":
		id, number, err := s.db.Identity()
		if name == "server_uuid" || err != nil {
			return store.StringValue(id), toMySQL(err)
		}
		if n := s.global.value(name); n.N != 0 {
			return n, nil
		}
		return store.IntValue(int64(number)), nil
	case "gtid_next":
		return store.StringValue(cmp.Or(s.gtidNext, "AUTOMATIC")), nil
	}
	if global {
		if v.scope == 's' {
			return store.Value{}, mysql.NewError(mysql.ER_INCORRECT_GLOBAL_LOCAL_VAR, "Variable '"+name+"' is a SESSION variable")
		}
		if name == bulkLoad {
			return boolean(s.global.BulkLoad.Load()), nil
		}
		return s.global.value(name), nil
	}
	switch name {
	case "autocommit":
		return boolean(s.autocommit), nil
	case "transaction_isolation", "tx_isolation":
		return store.StringValue(s.isolation), nil
	case "transaction_read_only", "tx_read_only":
		return boolean(s.readOnly), nil
	case "collation_connection":
		return store.StringValue(s.collation), nil
	case "sql_mode":
		return store.StringValue(s.modes.text), nil
	case bulkLoad:
		return boolean(s.bulkLoad), nil
	case "timestamp":
		now := s.now()
		d, _ := store.ParseDecimal(strconv.FormatInt(now.Unix(), 10) + now.Format(".000000"))
		return d, nil
	case "last_insert_id", "identity":
		return store.UintValue(s.lastInsertID), nil
	case "warning_count":
		return store.IntValue(s.last[0]), nil
	case "error_count":
		return store.IntValue(s.last[1]), nil
	}
	if set, changed := s.settings[name]; changed {
		return set, nil
	}
	return s.global.value(name), nil
}

func (g *Settings) value(name string) store.Value {
	if v, changed := g.values.Load(name); changed {
		return v.(store.Value)
	}
	return g.dflt(name)
}

// Reachable says how clients reach the server: the port and the address of the network, 0
// and "" if there are none, and the path of the Unix socket, or "".
func (g *Settings) Reachable(port int, bind, socket string) {
	host, _ := os.Hostname()
	g.values.Store("hostname", store.StringValue(host))
	g.values.Store("port", store.IntValue(int64(port)))
	g.values.Store("bind_address", store.StringValue(bind))
	g.values.Store("skip_networking", boolean(port == 0))
	g.values.Store("socket", store.StringValue(socket))
}

// RequireSecureTransport sets require_secure_transport.
func (g *Settings) RequireSecureTransport() {
	g.values.Store("require_secure_transport", boolean(true))
}

// SecureTransportRequired tells whether clients need TLS or a Unix socket.
func (g *Settings) SecureTransportRequired() bool { return g.value("require_secure_transport").N != 0 }

func (s *Session) number(name string) (int64, error) {
	v, err := s.systemVar(name, false)
	return int64(min(v.N, math.MaxInt64)), err
}

func (s *Session) isOn(name string) bool {
	n, _ := s.number(name)
	return n != 0
}

func (s *Session) concatLimit() int {
	n, _ := s.number("group_concat_max_len")
	return int(min(n, MaxAllowedPacket))
}

// now is the time of a statement that starts now.
func (s *Session) now() time.Time {
	if s.clock.IsZero() {
		return time.Now().UTC()
	}
	return s.clock
}

// variables lists all variables, for SHOW.
func (s *Session) variables(global bool) map[string]store.Value {
	vars := map[string]store.Value{}
	for name, d := range sysVars {
		if global && d.scope == 's' {
			continue
		}
		if v, err := s.systemVar(name, global); err == nil {
			if d.kind == 'b' {
				v = store.StringValue(map[bool]string{true: "ON", false: "OFF"}[v.N != 0])
			}
			vars[name] = v
		}
	}
	return vars
}

// evaluate computes an expression outside a DML statement.
func (s *Session) evaluate(n ast.ExprNode) (store.Value, error) {
	var out store.Value
	err := s.compute([]ast.ExprNode{n}, func(vals []store.Value) { out = vals[0] })
	return out, err
}

// binaryName is the character set and collation that makes literals byte strings.
const binaryName = "binary"

func (s *Session) set(x *ast.SetStmt) error {
	before := s.mayStore
	s.mayStore = true
	defer func() { s.mayStore = before }()
	for _, v := range x.Variables {
		name := strings.ToLower(v.Name)
		if v.Name == ast.SetNames || v.Name == ast.SetCharset {
			charset := ""
			if c, isValue := v.Value.(*driver.ValueExpr); isValue {
				charset = strings.ToLower(c.GetString())
			}
			if charset == binaryName && (v.ExtendValue == nil || strings.EqualFold(v.ExtendValue.GetString(), binaryName)) {
				s.collation, s.text = binaryName, s.defaultCollation()
				continue
			}
			if !accepted(charset) && charset != "default" && charset != "" {
				return unsupported("the character set " + charset)
			}
			name := s.defaultCollation().String()
			if v.ExtendValue != nil {
				name = strings.ToLower(v.ExtendValue.GetString())
			}
			c, known := s.collationFor(name)
			if !known {
				return unsupported("the collation " + name)
			}
			s.collation, s.text = name, c
			continue
		}
		if !v.IsSystem {
			val, err := s.evaluate(v.Value)
			if err != nil {
				return err
			}
			s.setUserVar(name, val)
			continue
		}
		val, dflt, err := s.setting(v.Value)
		if err != nil {
			return err
		}
		if err := s.setSystem(name, val, dflt, v.IsGlobal || v.IsInstance); err != nil {
			return err
		}
	}
	return nil
}

// setting evaluates the right side of SET, where words like ON are text.
func (s *Session) setting(e ast.ExprNode) (v store.Value, dflt bool, err error) {
	switch x := e.(type) {
	case *ast.ColumnNameExpr:
		return store.StringValue(x.Name.Name.O), strings.EqualFold(x.Name.Name.O, "DEFAULT"), nil
	case *ast.DefaultExpr:
		return store.Value{}, true, nil
	}
	v, err = s.evaluate(e)
	return v, false, err
}

func (v *sysVar) convert(s *Session, name string, val store.Value) (store.Value, error) {
	bad := func() error {
		text := val.String()
		if val.IsNull() {
			text = "NULL"
		}
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, text)
	}
	wrongType := mysql.NewDefaultError(mysql.ER_WRONG_TYPE_FOR_VAR, name)
	switch v.kind {
	case 'b':
		switch strings.ToUpper(val.String()) {
		case "1", "ON", "TRUE":
			return store.IntValue(1), nil
		case "0", "OFF", "FALSE":
			return store.IntValue(0), nil
		}
		return val, bad()
	case 'n':
		if !val.IsInteger() {
			return val, wrongType
		}
		n := val.N
		if val.K == store.Int && val.Int() < 0 {
			n = 0
		}
		if fit := min(max(n-n%max(v.step, 1), v.low), v.high); fit != n || val.K == store.Int && val.Int() < 0 {
			s.note("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect "+name+" value: '"+val.String()+"'")
			n = fit
		}
		return plainNumber(n), nil
	case 'f':
		if val.IsNull() || val.IsText() {
			return val, wrongType
		}
		return toNumber(val), nil
	}
	if val.IsNull() {
		return val, bad()
	}
	if v.one != nil {
		i := slices.IndexFunc(v.one, func(o string) bool { return strings.EqualFold(o, val.String()) })
		if val.IsInteger() && val.N < uint64(len(v.one)) {
			i = int(val.N)
		}
		if i < 0 {
			return val, bad()
		}
		return store.StringValue(v.one[i]), nil
	}
	return val, nil
}

// mayConfigure reports whether the session can change global variables.
func (s *Session) mayConfigure() bool {
	a, err := s.rights()
	return err == nil && a.needGlobal("", store.Super, "SYSTEM_VARIABLES_ADMIN") == nil
}

func (s *Session) setSystem(name string, val store.Value, dflt, global bool) error {
	v := sysVars[name]
	switch {
	case name == "tx_isolation_one_shot":
		if s.txn != nil {
			return mysql.NewDefaultError(mysql.ER_CANT_CHANGE_TX_CHARACTERISTICS)
		}
		s.next = strings.ToUpper(val.String())
		return nil
	case !global && (name == "tx_read_only" || name == "transaction_read_only") && s.once:
		if s.txn != nil {
			return mysql.NewDefaultError(mysql.ER_CANT_CHANGE_TX_CHARACTERISTICS)
		}
		s.nextReadOnly = val.String() == "1" || strings.EqualFold(val.String(), "ON")
		return nil
	case v == nil || v.in != nil && !slices.Contains(v.in, s.compat):
		return mysql.NewDefaultError(mysql.ER_UNKNOWN_SYSTEM_VARIABLE, name)
	case global && !s.mayConfigure():
		return mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, "SUPER or SYSTEM_VARIABLES_ADMIN")
	case global && v.scope == 's':
		return mysql.NewError(mysql.ER_LOCAL_VARIABLE, "Variable '"+name+"' is a SESSION variable and can't be used with SET GLOBAL")
	case !global && v.scope == 'g' && !v.fixed:
		return mysql.NewError(mysql.ER_GLOBAL_VARIABLE, "Variable '"+name+"' is a GLOBAL variable and should be set with SET GLOBAL")
	case v.scope != 0 && v.fixed:
		return mysql.NewError(mysql.ER_INCORRECT_GLOBAL_LOCAL_VAR, "Variable '"+name+"' is a read only variable")
	}
	if dflt {
		val = s.global.dflt(name)
		if !global {
			val = s.global.value(name)
		}
	} else {
		var err error
		if val, err = v.convert(s, name, val); err != nil && !(name == "character_set_results" && val.IsNull()) {
			return err
		}
	}
	if name == "completion_type" {
		i := slices.Index(completionTypes, strings.ToUpper(val.String()))
		if val.IsInteger() && val.N < 3 {
			i = int(val.N)
		}
		if i < 0 {
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
		}
		val = store.StringValue(completionTypes[i])
	}
	if name == "block_encryption_mode" {
		i := slices.Index(blockModes, strings.ToLower(val.String()))
		if val.IsInteger() && val.N < uint64(len(blockModes)) {
			i = int(val.N)
		}
		if i < 0 {
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
		}
		val = store.StringValue(blockModes[i])
	}
	if x := val.Float(); name == vectorRecall && (x <= 0 || x > 1) ||
		name == defaultDistance && !strings.EqualFold(val.String(), "euclidean") && !strings.EqualFold(val.String(), "cosine") {
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
	}
	if name == alterHistory || name == asOfSetting {
		var err error
		if val, err = s.versioningSetting(name, val); err != nil {
			return err
		}
	}
	if name == loadCommit {
		if _, err := s.loadPartsOf(val.String()); err != nil {
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
		}
	}
	switch name {
	case "gtid_purged":
		return s.purge(val.String())
	case "gtid_slave_pos":
		return s.setMariaPosition(val.String())
	case "sql_replica_skip_counter", "sql_slave_skip_counter":
		return s.skipNext(int(min(val.N, 1<<30)))
	case "gtid_next":
		return s.setGTIDNext(val.String())
	}
	if name == "collation_server" || name == "character_set_server" {
		c, known := s.storedAs(val.String())
		if !known {
			return unsupported("the character set or collation " + val.String())
		}
		if name = "collation_server"; global {
			s.global.values.Store(name, store.StringValue(c.String()))
		} else {
			s.settings[name] = store.StringValue(c.String())
		}
		return nil
	}
	if v.fixed {
		if strings.EqualFold(v.value.String(), val.String()) {
			return nil // clients often set what is already the case
		}
		return unsupported("changing the variable " + name)
	}
	if global {
		return s.setGlobal(name, val)
	}
	if name == "tx_isolation" {
		name = "transaction_isolation"
	}
	return s.setSession(name, val, dflt)
}

// completionTypes are the values of completion_type.
var completionTypes = []string{"NO_CHAIN", "CHAIN", "RELEASE"}

func (s *Session) setGlobal(name string, val store.Value) error {
	switch name {
	case compatMode:
		return s.setCompat(val.String())
	case longTransactions, longHistory, largeTransactions, largeSize:
		return s.setLong(name, val)
	case eventScheduler:
		return toMySQL(s.db.SwitchEvents(val.String() == "ON", nextRun))
	case binlogMode:
		return s.switchBinlog(strings.ToUpper(val.String()))
	case "binlog_expire_logs_seconds":
		return toMySQL(s.db.ChangeBinlog(func(b *store.Binlog) (*store.LogMark, bool, error) {
			b.Expire = int64(val.N)
			return nil, b.Copying, nil
		}))
	case "binlog_row_image":
		image := strings.ToUpper(val.String())
		switch image {
		case "NOBLOB", "2":
			return unsupported("binlog_row_image=NOBLOB")
		case "FULL", "MINIMAL", "0", "1":
		default:
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
		}
		return toMySQL(s.db.ChangeBinlog(func(b *store.Binlog) (*store.LogMark, bool, error) {
			b.Minimal = image == "MINIMAL" || image == "0"
			return nil, b.Copying, nil
		}))
	case bulkLoad:
		s.global.BulkLoad.Store(val.N != 0)
		return nil
	case "sql_mode":
		m, err := parseModes(modeText(val), s.maria())
		if err != nil {
			return err
		}
		val = store.StringValue(m.text)
	case "transaction_isolation", "tx_isolation":
		switch strings.ToUpper(val.String()) {
		case "REPEATABLE-READ", "SERIALIZABLE", "READ-COMMITTED", "READ-UNCOMMITTED":
			s.global.values.Store("transaction_isolation", store.StringValue(strings.ToUpper(val.String())))
			return nil
		}
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
	case lockMode:
		mode := strings.ToUpper(val.String())
		if _, known := lockModes[mode]; !known {
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val.String())
		}
		val = store.StringValue(mode)
	case "time_zone":
		if _, known := zoneNamed(val.String()); !known {
			return mysql.NewDefaultError(mysql.ER_UNKNOWN_TIME_ZONE, val.String())
		}
	case "autocommit", "collation_connection", "collation_database",
		"character_set_client", "character_set_connection", "character_set_results", "default_collation_for_utf8mb4":
		if strings.EqualFold(val.String(), s.global.value(name).String()) {
			return nil
		}
		return unsupported("changing the global variable " + name)
	}
	s.global.values.Store(name, val)
	switch name {
	case zipLevel, zipThreshold, zstdLevel:
		s.setPacking()
	}
	return nil
}

func modeText(v store.Value) string {
	if v.IsInteger() {
		return modesOf(v.N)
	}
	return v.String()
}

func (s *Session) setSession(name string, val store.Value, dflt bool) error {
	text := val.String()
	switch name {
	case "sql_mode":
		return s.setModes(modeText(val))
	case detachXA:
		if s.xa != nil {
			return mysql.NewError(erXAVariable, "The system variable "+name+" cannot be set when there is an ongoing transaction.")
		}
	case "autocommit":
		if val.N != 0 && !s.autocommit {
			if s.xa != nil {
				return s.xaWrongState()
			}
			if err := s.endTxn(true); err != nil {
				return err
			}
		}
		if s.autocommit = val.N != 0; s.conn == nil {
			return nil
		}
		if s.autocommit {
			s.conn.SetStatus(mysql.SERVER_STATUS_AUTOCOMMIT)
		} else {
			s.conn.UnsetStatus(mysql.SERVER_STATUS_AUTOCOMMIT)
		}
		return nil
	case "transaction_isolation", "tx_isolation":
		switch text = strings.ToUpper(text); text {
		case "REPEATABLE-READ", "SERIALIZABLE", "READ-COMMITTED", "READ-UNCOMMITTED":
			s.isolation = text
		default:
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, text)
		}
		return nil
	case "timestamp":
		if s.clock = (time.Time{}); !dflt && val.Float() != 0 {
			if f := val.Float(); f < 0 || f > float64(s.lastTimestamp()) {
				return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, text)
			}
			s.clock = time.UnixMicro(int64(math.Round(val.Float() * 1e6))).UTC()
		}
		return nil
	case "last_insert_id", "identity":
		s.lastInsertID = val.N
		return nil
	case bulkLoad:
		s.bulkLoad = val.N != 0
		return nil
	case lockMode:
		mode, known := lockModes[strings.ToUpper(text)]
		if !known {
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, text)
		}
		s.lockMode = mode
		s.settings[name] = store.StringValue(strings.ToUpper(text))
		return nil
	case "sql_log_bin":
		if s.txn != nil {
			return mysql.NewError(1694, "Cannot modify @@session.sql_log_bin inside a transaction")
		}
		if !s.mayConfigure() {
			return mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, "SUPER or SYSTEM_VARIABLES_ADMIN")
		}
		s.unlogged = val.N == 0
		s.settings[name] = val
		return nil
	case "transaction_read_only", "tx_read_only":
		s.readOnly = val.N != 0
		return nil
	case "collation_connection":
		c, known := s.collationFor(text)
		if !known {
			return unsupported("the collation " + text)
		}
		s.collation, s.text = strings.ToLower(text), c
		return nil
	case "collation_database":
		if strings.EqualFold(text, s.defaultCollation().String()) {
			return nil
		}
		return unsupported("changing the variable " + name)
	case "character_set_client", "character_set_connection", "character_set_results":
		// Results are text as it is stored, which is utf8mb4 (mysqldump).
		if val.IsNull() || strings.HasPrefix(strings.ToLower(text), "utf8") || name == "character_set_results" && strings.EqualFold(text, "binary") {
			return nil
		}
		return unsupported("the character set " + text)
	case "default_collation_for_utf8mb4":
		if strings.EqualFold(text, s.defaultCollation().String()) {
			return nil
		}
		return unsupported("changing the variable " + name)
	case "time_zone":
		if err := s.setZone(text); err != nil {
			return err
		}
		s.settings[name] = val
		return nil
	case "default_storage_engine", "default_tmp_storage_engine":
		if !knownEngine(text) {
			return mysql.NewDefaultError(mysql.ER_UNKNOWN_STORAGE_ENGINE, text)
		}
		return nil // there is only one, whatever CREATE TABLE says
	case "sql_quote_show_create", "sql_auto_is_null", "sql_big_selects":
		if val.N != sysVars[name].value.N {
			return unsupported("changing the variable " + name)
		}
		return nil
	}
	if dflt {
		delete(s.settings, name)
		return nil
	}
	s.settings[name] = val
	return nil
}
