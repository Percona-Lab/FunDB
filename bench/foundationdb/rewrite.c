// Reads a range over and over whose keys were written again, or cleared and written again, a second ago.
// rewrite CLUSTER_FILE written|cleared PARTS SECONDS
#include "common.h"

int main(int c, char** a) {
	const int rows = 250000;
	if (c != 5)
		return 2;
	FDBDatabase* d = start(a[1]);
	clear(d);
	load(d, rows, 50);
	nap(20); // until the old rows are in the data file
	if (!strcmp(a[2], "cleared"))
		clear(d); // the only difference
	load(d, rows, 50);
	nap(1);
	double first = now(), mark = first;
	long n = 0;
	while (now() - first < atof(a[4])) {
		n += scan(d, rows, atoi(a[3]));
		if (now() - mark >= 2) {
			printf("%3.0f s: %5.0f thousand rows/s, %5.2f us per row\n", now() - first, n / (now() - mark) / 1e3, (now() - mark) * 1e6 / n);
			fflush(stdout);
			mark = now();
			n = 0;
		}
	}
	clear(d);
	return 0;
}
