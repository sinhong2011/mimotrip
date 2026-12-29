// One c-archive for all three engines. A Packet Tunnel must not contain
// multiple Go runtimes. Only pass configs built by the host's allowlists.
package main

import "C"

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"runtime/debug"
	"strconv"
	"strings"
	"sync"
	"unsafe"

	"github.com/metacubex/mihomo/hub/executor"
	"github.com/metacubex/mihomo/listener"
	"github.com/metacubex/mihomo/listener/sing_tun"
	"github.com/metacubex/mihomo/log"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
	box "github.com/sagernet/sing-box"
	"github.com/sagernet/sing-box/adapter"
	"github.com/sagernet/sing-box/include"
	"github.com/sagernet/sing-box/option"
	sjson "github.com/sagernet/sing/common/json"
	"github.com/sagernet/sing/service"
	xray "github.com/xtls/xray-core/core"
	"golang.org/x/sys/unix"
)

var (
	lock     sync.Mutex
	shutdown func()
	invalid  = errors.New("invalid local configuration")
)

func main() {}

// Return an integer status only. Keep Go errors and node metadata out of Swift.
//
//export MimoGoStart
func MimoGoStart(kind C.int, data unsafe.Pointer, length C.int, descriptor C.int) (result C.int) {
	lock.Lock()
	defer lock.Unlock()
	defer func() {
		if recover() != nil {
			result = -1
		}
	}()
	if shutdown != nil || data == nil || length < 2 || length > 2<<20 {
		return -1
	}
	fd := int(descriptor)
	name := ""
	if fd != -1 {
		var err error
		name, err = unix.GetsockoptString(fd, 2, 2)
		if err != nil || fd < 3 || !strings.HasPrefix(name, "utun") {
			return -1
		}
	}
	config := C.GoBytes(data, length)
	defer clear(config)
	// A soft GC target, not a limit on packet buffers or total resident size.
	debug.SetMemoryLimit(25 << 20)
	debug.SetGCPercent(40)
	var closeEngine func()
	var err error
	switch kind {
	case 1:
		closeEngine, err = startXray(config, fd)
	case 2:
		closeEngine, err = startBox(config, fd, name)
	case 3:
		closeEngine, err = startMihomo(config, fd, name)
	default:
		return -1
	}
	if err != nil || closeEngine == nil {
		return -1
	}
	shutdown = closeEngine
	return 0
}

//export MimoGoStop
func MimoGoStop() {
	lock.Lock()
	defer lock.Unlock()
	defer func() { _ = recover() }()
	if closeEngine := shutdown; closeEngine != nil {
		shutdown = nil
		closeEngine()
		debug.FreeOSMemory()
	}
}

func startXray(raw []byte, fd int) (func(), error) {
	if fd >= 0 {
		// Xray duplicates the borrowed fd during startup.
		const key = "xray.tun.fd"
		prior, had := os.LookupEnv(key)
		if err := os.Setenv(key, strconv.Itoa(fd)); err != nil {
			return nil, err
		}
		defer func() {
			if had {
				_ = os.Setenv(key, prior)
			} else {
				_ = os.Unsetenv(key)
			}
		}()
	}
	cfg, err := xray.LoadConfig("json", bytes.NewReader(raw))
	if err != nil {
		return nil, err
	}
	instance, err := xray.New(cfg)
	if err != nil {
		return nil, err
	}
	if err = instance.Start(); err != nil {
		_ = instance.Close()
		return nil, err
	}
	return func() { _ = instance.Close() }, nil
}

func startBox(raw []byte, fd int, name string) (func(), error) {
	ctx := include.Context(context.Background())
	if fd >= 0 {
		ctx = service.ContextWith[adapter.PlatformInterface](ctx, &platform{fd: fd, name: name})
	}
	opts, err := sjson.UnmarshalExtendedContext[option.Options](ctx, raw)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(ctx)
	instance, err := box.New(box.Options{Context: ctx, Options: opts})
	if err != nil {
		cancel()
		return nil, err
	}
	if err = instance.Start(); err != nil {
		cancel()
		return nil, err
	}
	return func() { cancel(); _ = instance.Close() }, nil
}

func startMihomo(raw []byte, fd int, name string) (func(), error) {
	if !json.Valid(raw) {
		return nil, invalid
	}
	log.SetLevel(log.SILENT)
	cfg, err := executor.ParseWithBytes(raw)
	if err != nil {
		return nil, err
	}
	device := cfg.General.Tun
	// The generic listener stores errors in logs. Create the TUN ourselves
	// so startup failures propagate and stop/start works with a reused fd.
	cfg.General.Tun.Enable = false
	var active *sing_tun.Listener
	stop := func() {
		tunnel.OnSuspend()
		if active != nil {
			_ = active.Close()
		}
		listener.ReCreateMixed(0, tunnel.Tunnel)
		statistic.DefaultManager.Range(func(c statistic.Tracker) bool { _ = c.Close(); return true })
		executor.Shutdown()
	}
	ok := false
	defer func() {
		if !ok {
			stop()
		}
	}()
	executor.ApplyConfig(cfg, true)
	if fd >= 0 {
		device.Device = name
		device.Enable, device.AutoRoute, device.AutoRedirect, device.AutoDetectInterface = true, false, false, false
		device.FileDescriptor, err = duplicate(fd)
		if err != nil {
			return nil, err
		}
		active, err = sing_tun.New(device, tunnel.Tunnel)
		if err != nil {
			// An unsuccessful constructor may already have closed the duplicate.
			if current, e := unix.GetsockoptString(device.FileDescriptor, 2, 2); e == nil && current == name {
				_ = unix.Close(device.FileDescriptor)
			}
			return nil, err
		}
	} else if listener.GetPorts().MixedPort != cfg.General.MixedPort || cfg.General.MixedPort == 0 {
		return nil, invalid
	}
	ok = true
	return stop, nil
}

func duplicate(fd int) (int, error) {
	return unix.FcntlInt(uintptr(fd), unix.F_DUPFD_CLOEXEC, 3)
}
