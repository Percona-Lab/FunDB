# Run by hammerdb.sh, which describes the settings.
dbset db mysql
set c [string match "*-c" $::env(WHAT)]
dbset bm [expr {$c ? "TPC-C" : "TPC-H"}]
diset connection mysql_host $::env(HOST)
diset connection mysql_port $::env(PORT)
diset connection mysql_socket null
if {$c} {
	diset tpcc mysql_user $::env(USER_NAME)
	diset tpcc mysql_pass $::env(PASSWORD)
	diset tpcc mysql_dbase hammerdb_c
	diset tpcc mysql_count_ware $::env(WAREHOUSES)
	diset tpcc mysql_num_vu $::env(BUILDERS)
	diset tpcc mysql_no_stored_procs $::env(NOPROCS)
	diset tpcc mysql_driver timed
	diset tpcc mysql_rampup $::env(RAMPUP)
	diset tpcc mysql_duration $::env(MINUTES)
} else {
	diset tpch mysql_tpch_user $::env(USER_NAME)
	diset tpch mysql_tpch_pass $::env(PASSWORD)
	diset tpch mysql_tpch_dbase hammerdb_h
	diset tpch mysql_scale_fact 1
	diset tpch mysql_num_tpch_threads $::env(BUILDERS)
	diset tpch mysql_total_querysets 1
}
if {[string match "build-*" $::env(WHAT)]} {
	buildschema
} else {
	loadscript
	foreach n [expr {$c ? $::env(USERS) : 1}] {
		vuset vu $n
		vucreate
		vurun
		vudestroy
	}
}
