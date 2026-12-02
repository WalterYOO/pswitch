//go:build darwin

package cli

import (
	"os"
	"syscall"
	"unsafe"
)

// stdinIsTTY 用 ioctl 判断 stdin 是否连着终端。
// 只检查 ModeCharDevice 会把 /dev/null 误判成终端。
func stdinIsTTY() bool {
	var termios syscall.Termios
	_, _, errno := syscall.Syscall6(
		syscall.SYS_IOCTL,
		os.Stdin.Fd(),
		uintptr(syscall.TIOCGETA),
		uintptr(unsafe.Pointer(&termios)),
		0, 0, 0,
	)
	return errno == 0
}
