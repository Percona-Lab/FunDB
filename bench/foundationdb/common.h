// What the programs here share. They use FoundationDB's C library directly, to tell its time from FunDB's.
#define FDB_API_VERSION 900
#include <foundationdb/fdb_c.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef const uint8_t* B;

static inline double now() {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec + t.tv_nsec / 1e9;
}

static inline void nap(double s) {
	struct timespec t = { (time_t)s, (long)((s - (time_t)s) * 1e9) };
	nanosleep(&t, 0);
}

static inline void check(fdb_error_t e) {
	if (e) {
		printf("error: %s\n", fdb_get_error(e));
		exit(1);
	}
}

static inline void ready(FDBFuture* f) {
	check(fdb_future_block_until_ready(f));
	check(fdb_future_get_error(f));
}

static inline void finish(FDBFuture* f) {
	ready(f);
	fdb_future_destroy(f);
}

static inline void* network(void* a) {
	check(fdb_run_network());
	return 0;
}

static inline FDBDatabase* start(const char* cluster) {
	pthread_t t;
	FDBDatabase* d;
	check(fdb_select_api_version(FDB_API_VERSION));
	check(fdb_setup_network());
	pthread_create(&t, 0, network, 0);
	check(fdb_create_database(cluster, &d));
	return d;
}

static inline FDBTransaction* begin(FDBDatabase* d) {
	FDBTransaction* t;
	check(fdb_database_create_transaction(d, &t));
	return t;
}

static inline void commit(FDBTransaction* t) {
	finish(fdb_transaction_commit(t));
	fdb_transaction_destroy(t);
}

static inline void clear(FDBDatabase* d) {
	FDBTransaction* t = begin(d);
	fdb_transaction_clear_range(t, (B) "test/", 5, (B) "test0", 5);
	commit(t);
}

// load writes test/00000000 and so on.
static inline void load(FDBDatabase* d, int rows, int size) {
	char k[32], *v = malloc(size);
	memset(v, 'x', size);
	for (int i = 0; i < rows;) {
		FDBTransaction* t = begin(d);
		for (int n = 0; n < 1000000 && i < rows; n += size + 13, i++) {
			sprintf(k, "test/%08d", i);
			fdb_transaction_set(t, (B)k, 13, (B)v, size);
		}
		commit(t);
	}
	free(v);
}

static inline FDBFuture* ask(FDBTransaction* t, const char* from, int n, const char* to, int iteration) {
	return fdb_transaction_get_range(t, (B)from, n, 0, 1, (B)to, 13, 0, 1, 0, 0, FDB_STREAMING_MODE_WANT_ALL, iteration, 1, 0);
}

// scan reads all rows once, in as many parts at once as told, and returns how many there were.
static inline long scan(FDBDatabase* d, int rows, int parts) {
	FDBTransaction* t = begin(d);
	FDBFuture* f[64];
	char from[64][32], to[64][32];
	long all = 0;
	check(fdb_transaction_set_option(t, FDB_TR_OPTION_READ_YOUR_WRITES_DISABLE, 0, 0));
	for (int p = 0; p < parts; p++) {
		sprintf(from[p], "test/%08ld", (long)rows * p / parts);
		sprintf(to[p], "test/%08ld", (long)rows * (p + 1) / parts);
		f[p] = ask(t, from[p], 13, to[p], 1);
	}
	for (int left = parts; left;)
		for (int p = 0; p < parts; p++) {
			const FDBKeyValue* kv;
			int n;
			fdb_bool_t more;
			FDBFuture* old = f[p];
			if (!old)
				continue;
			ready(old);
			check(fdb_future_get_keyvalue_array(old, &kv, &n, &more));
			all += n;
			if (more) {
				memcpy(from[p], kv[n - 1].key, 13);
				from[p][13] = 0;
				f[p] = ask(t, from[p], 14, to[p], 2);
			} else {
				f[p] = 0;
				left--;
			}
			fdb_future_destroy(old);
		}
	fdb_transaction_destroy(t);
	return all;
}
