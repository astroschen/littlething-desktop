/* MSVC-CRT compatibility shim for statically linking WebView2LoaderStatic.lib
   (built with MSVC) into a MinGW/GNU Rust binary. */
#include <stdlib.h>

/* ---- MSVC /GS stack cookie ---- */
void *__security_cookie = (void *)0;
void __security_check_cookie(void *cookie) {
  if (cookie != __security_cookie) { abort(); }
}

/* ---- MSVC thread_local dynamic init protocol ----
   msvcrt keeps a global epoch: 0 = uninit, 2 = in progress, 3 = initialized. */
volatile long long _Init_thread_epoch = 0;

unsigned long __cdecl _Init_thread_header(unsigned long *tid, unsigned long init_flags) {
  (void)tid; (void)init_flags;
  return 0;
}

void __cdecl _Init_thread_footer(unsigned long *tid) {
  (void)tid;
  _Init_thread_epoch = 3;
}
