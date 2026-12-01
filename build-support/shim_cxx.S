/* MSVC-mangled C++ symbols required by WebView2LoaderStatic.lib.
   Hand-written because the GNU assembler needs these names quoted.
   Note: operator delete(void*) already exists in MinGW's libmsvcrt.a - do not redefine it. */
    .text

    .globl "??2@YAPEAX_KAEBUnothrow_t@std@@@Z"
"??2@YAPEAX_KAEBUnothrow_t@std@@@Z":
    subq   $40, %rsp
    call   malloc
    addq   $40, %rsp
    ret

    .globl "??3@YAXPEAX_K@Z"
"??3@YAXPEAX_K@Z":
    subq   $40, %rsp
    call   free
    addq   $40, %rsp
    ret

    .data
    .globl "?nothrow@std@@3Unothrow_t@1@B"
"?nothrow@std@@3Unothrow_t@1@B":
    .byte 0
