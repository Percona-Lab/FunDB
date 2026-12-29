# Run by hammerdb.sh, which describes the settings.
set d $::env(DRIVER)
dbset db $d
set c [string match "*-c" $::env(WHAT)]
dbset bm [expr {$c ? "TPC-C" : "TPC-H"}]
diset connection ${d}_host $::env(HOST)
diset connection ${d}_port $::env(PORT)
diset connection ${d}_socket null
if {$c} {
	diset tpcc ${d}_user $::env(USER_NAME)
	diset tpcc ${d}_pass $::env(PASSWORD)
	diset tpcc ${d}_dbase hammerdb_c
	diset tpcc ${d}_count_ware $::env(WAREHOUSES)
	diset tpcc ${d}_num_vu $::env(BUILDERS)
	diset tpcc ${d}_no_stored_procs $::env(NOPROCS)
	diset tpcc ${d}_driver timed
	diset tpcc ${d}_rampup $::env(RAMPUP)
	diset tpcc ${d}_duration $::env(MINUTES)
} else {
	diset tpch ${d}_tpch_user $::env(USER_NAME)
	diset tpch ${d}_tpch_pass $::env(PASSWORD)
	diset tpch ${d}_tpch_dbase hammerdb_h
	diset tpch ${d}_scale_fact 1
	diset tpch ${d}_num_tpch_threads $::env(BUILDERS)
	diset tpch ${d}_total_querysets 1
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
