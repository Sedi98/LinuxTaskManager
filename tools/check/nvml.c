// Stands in for NVIDIA's library: one card at 0000:99:00.0, used by the process FAKE_NVML_PID.
// Every reading is noted in FAKE_NVML_LOG. With -DREAL_HEADER it is compared with NVIDIA's `nvml.h`.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#ifdef REAL_HEADER
#include "nvml.h"
#else
typedef int nvmlReturn_t; typedef void *nvmlDevice_t;
typedef int nvmlTemperatureSensors_t; typedef int nvmlClockType_t;
typedef struct { unsigned gpu, memory; } nvmlUtilization_t;
typedef struct { unsigned long long total, free, used; } nvmlMemory_t;
typedef struct { unsigned pid; unsigned long long usedGpuMemory; unsigned gpuInstanceId, computeInstanceId; } nvmlProcessInfo_t;
typedef struct { unsigned pid; unsigned long long timeStamp; unsigned smUtil, memUtil, encUtil, decUtil; } nvmlProcessUtilizationSample_t;
#endif
static void note(const char *what) {
  FILE *f = getenv("FAKE_NVML_LOG") ? fopen(getenv("FAKE_NVML_LOG"), "a") : NULL;
  if (f) { fprintf(f, "%s\n", what); fclose(f); }
}
static unsigned user(void) { const char *p = getenv("FAKE_NVML_PID"); return p ? atoi(p) : 0; }
nvmlReturn_t nvmlInit_v2(void) { note("init"); return getenv("FAKE_NVML_FAILS") ? 18 : 0; }
nvmlReturn_t nvmlShutdown(void) { note("shutdown"); return 0; }
nvmlReturn_t nvmlDeviceGetHandleByPciBusId_v2(const char *slot, nvmlDevice_t *d) {
  static int card; note("read"); *d = (nvmlDevice_t)&card; return strcmp(slot, "0000:99:00.0") ? 6 : 0;
}
nvmlReturn_t nvmlDeviceGetUtilizationRates(nvmlDevice_t d, nvmlUtilization_t *u) { u->gpu = 37; u->memory = 5; return 0; }
nvmlReturn_t nvmlDeviceGetMemoryInfo(nvmlDevice_t d, nvmlMemory_t *m) { m->total = 8ull << 30; m->used = 2ull << 30; m->free = 6ull << 30; return 0; }
nvmlReturn_t nvmlDeviceGetTemperature(nvmlDevice_t d, nvmlTemperatureSensors_t s, unsigned *t) { *t = 54; return s; }
nvmlReturn_t nvmlDeviceGetClockInfo(nvmlDevice_t d, nvmlClockType_t c, unsigned *mhz) { *mhz = 1815; return c; }
nvmlReturn_t nvmlDeviceGetEncoderUtilization(nvmlDevice_t d, unsigned *u, unsigned *p) { *u = 12; *p = 1000; return 0; }
nvmlReturn_t nvmlDeviceGetDecoderUtilization(nvmlDevice_t d, unsigned *u, unsigned *p) { *u = 0; *p = 1000; return 0; }
static nvmlReturn_t users(unsigned *n, nvmlProcessInfo_t *list) {
  if (!list || *n < 1) { *n = 1; return 7; }
  memset(list, 0, sizeof *list); list->pid = user(); list->usedGpuMemory = 512ull << 20; *n = 1; return 0;
}
nvmlReturn_t nvmlDeviceGetGraphicsRunningProcesses_v3(nvmlDevice_t d, unsigned *n, nvmlProcessInfo_t *l) { return users(n, l); }
nvmlReturn_t nvmlDeviceGetComputeRunningProcesses_v3(nvmlDevice_t d, unsigned *n, nvmlProcessInfo_t *l) { return users(n, l); }
nvmlReturn_t nvmlDeviceGetProcessUtilization(nvmlDevice_t d, nvmlProcessUtilizationSample_t *s, unsigned *n, unsigned long long since) {
  struct timeval now; gettimeofday(&now, NULL);
  if (!s || *n < 1) { *n = 1; return 7; }
  memset(s, 0, sizeof *s); s->pid = user(); s->timeStamp = now.tv_sec * 1000000ull + now.tv_usec; s->smUtil = 30; s->encUtil = 12; *n = 1; return 0;
}
