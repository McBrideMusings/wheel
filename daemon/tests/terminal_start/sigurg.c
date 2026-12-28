// Injected into the terminal helper only: a thread that sends SIGURG, the signal Go's runtime
// preempts its threads with, to every thread but the main one, then lets the main thread go on to
// its exec. Without Go's handler for SIGURG the kernel discards it, as these threads find.
#include <crt_externs.h>
#include <mach/mach.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static pthread_t first;

static void *send_sigurg(void *unused) {
  for (;;) {
    thread_act_array_t threads;
    mach_msg_type_number_t count;
    if (task_threads(mach_task_self(), &threads, &count)) continue;
    for (unsigned i = 0; i < count; i++) {
      pthread_t thread = pthread_from_mach_thread_np(threads[i]);
      if (thread && thread != first && thread != pthread_self()) pthread_kill(thread, SIGURG);
      mach_port_deallocate(mach_task_self(), threads[i]);
    }
    vm_deallocate(mach_task_self(), (vm_address_t)threads, count * sizeof *threads);
  }
  return unused;
}

__attribute__((constructor)) static void start(void) {
  int argc = *_NSGetArgc();
  char **argv = *_NSGetArgv();
  const char *name = strrchr(argv[0], '/');
  if (strcmp(name ? name + 1 : argv[0], "wheeld-tty") && (argc < 2 || strcmp(argv[1], "--take-terminal"))) return;
  // The test reads this, so a helper this never reached cannot pass it.
  const char *reached = getenv("SIGURG_REACHED");
  FILE *file = reached ? fopen(reached, "a") : 0;
  if (file) fclose(file);
  first = pthread_self();
  // Several senders, so one is nearly always delivering when the main thread execs.
  for (int i = 0; i < 4; i++) {
    pthread_t thread;
    pthread_create(&thread, 0, send_sigurg, 0);
  }
  usleep(200);
}
