// Speed of range reads of rows that are in the storage server's cache.
// ranges CLUSTER_FILE VALUE_SIZE PARTS SECONDS
#include "common.h"

int main(int c, char** a) {
	if (c != 5)
		return 2;
	int size = atoi(a[2]), parts = atoi(a[3]), rows = 20000000 / (size + 30);
	FDBDatabase* d = start(a[1]);
	clear(d);
	nap(8); // see rewrite.c
	load(d, rows, size);
	nap(8);
	double first = now();
	long n = 0;
	while (now() - first < atof(a[4]))
		n += scan(d, rows, parts);
	double took = now() - first;
	printf("%5d bytes, %d at once: %4.0f MB/s, %5.2f us per row\n", size, parts, n * (size + 13.0) / took / 1e6, took * 1e6 / n);
	clear(d);
	return 0;
}
