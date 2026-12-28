package main

/*
#include <stdlib.h>
*/
import "C"

import (
	"syscall"
	"unsafe"
)

// WheelExec replaces this process with the program at path. On macOS a signal being delivered on
// another thread during an exec kills the new program with SIGILL, and Go preempts its own threads
// with SIGURG: syscall.Exec holds further preemptions off and waits for the ones already sent
// (golang/go issue 41702). Returns the error number, and only when the exec failed.
//
//export WheelExec
func WheelExec(path *C.char, argv, envp **C.char) C.int {
	list := func(at **C.char) []string {
		var out []string
		for ; *at != nil; at = (**C.char)(unsafe.Add(unsafe.Pointer(at), unsafe.Sizeof(*at))) {
			out = append(out, C.GoString(*at))
		}
		return out
	}
	err := syscall.Exec(C.GoString(path), list(argv), list(envp))
	if errno, ok := err.(syscall.Errno); ok {
		return C.int(errno)
	}
	return C.int(syscall.EINVAL)
}
