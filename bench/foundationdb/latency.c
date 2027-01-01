// Latencies of one client that waits for each answer.
// latency CLUSTER_FILE [N]
#include "common.h"

static int compare(const void* a, const void* b) {
	double x = *(double*)a, y = *(double*)b;
	return x < y ? -1 : x > y;
}

static void show(const char* what, double* v, int n) {
	qsort(v, n, sizeof *v, compare);
	printf("%-34s p10 %5.0f  p50 %5.0f  p90 %5.0f  p99 %5.0f us\n", what, v[n / 10] * 1e6, v[n / 2] * 1e6, v[n * 9 / 10] * 1e6, v[n * 99 / 100] * 1e6);
}

int main(int c, char** a) {
	if (c < 2)
		return 2;
	int n = c > 2 ? atoi(a[2]) : 2000;
	double* v = malloc(n * sizeof *v);
	char k[32];
	FDBDatabase* d = start(a[1]);
	clear(d);
	load(d, 1000, 100);
	for (int i = 0; i < n; i++) {
		FDBTransaction* t = begin(d);
		double b = now();
		finish(fdb_transaction_get_read_version(t));
		v[i] = now() - b;
		fdb_transaction_destroy(t);
	}
	show("read version", v, n);
	for (int i = 0; i < n; i++) {
		FDBTransaction* t = begin(d);
		finish(fdb_transaction_get_read_version(t));
		sprintf(k, "test/%08d", i * 7919 % 1000);
		double b = now();
		finish(fdb_transaction_get(t, (B)k, 13, 1));
		v[i] = now() - b;
		fdb_transaction_destroy(t);
	}
	show("row, version known", v, n);
	for (int i = 0; i < n; i++) {
		FDBTransaction* t = begin(d);
		sprintf(k, "test/%08d", i * 7919 % 1000);
		double b = now();
		finish(fdb_transaction_get(t, (B)k, 13, 1));
		v[i] = now() - b;
		fdb_transaction_destroy(t);
	}
	show("read version and row", v, n);
	for (int i = 0; i < n / 2; i++) {
		FDBTransaction* t = begin(d);
		sprintf(k, "test/%08d", i * 7919 % 1000);
		fdb_transaction_set(t, (B)k, 13, (B)k, 13);
		double b = now();
		finish(fdb_transaction_commit(t));
		v[i] = now() - b;
		fdb_transaction_destroy(t);
	}
	show("commit without reads", v, n / 2);
	clear(d);
	return 0;
}
