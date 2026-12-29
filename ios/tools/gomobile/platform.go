package main

import (
	"context"
	"net/netip"
	"os"

	"github.com/sagernet/sing-box/adapter"
	"github.com/sagernet/sing-box/option"
	tun "github.com/sagernet/sing-tun"
	"github.com/sagernet/sing/common/logger"
	"golang.org/x/sys/unix"
)

// NetworkExtension owns the interface, addresses, DNS, and routes. sing-tun
// receives a disposable duplicate of this session's already configured utun.
type platform struct {
	fd        int
	name      string
	addresses []netip.Addr
}

func (p *platform) OpenInterface(options *tun.Options, _ option.TunPlatformOptions) (tun.Tun, error) {
	borrowed, err := duplicate(p.fd)
	if err != nil {
		return nil, err
	}
	options.Name = p.name
	options.FileDescriptor = borrowed
	options.EXP_ExternalConfiguration = true
	options.AutoRoute = false
	iface, err := tun.New(*options)
	if err != nil {
		_ = unix.Close(borrowed)
		return nil, err
	}
	if options.InterfaceMonitor != nil {
		options.InterfaceMonitor.RegisterMyInterface(p.name)
	}
	for _, prefixes := range [][]netip.Prefix{options.Inet4Address, options.Inet6Address} {
		for _, prefix := range prefixes {
			p.addresses = append(p.addresses, prefix.Addr())
		}
	}
	return iface, nil
}

func (p *platform) MyInterfaceAddress() []netip.Addr                                      { return p.addresses }
func (*platform) Initialize(adapter.NetworkManager) error                                 { return nil }
func (*platform) UsePlatformInterface() bool                                              { return true }
func (*platform) ProcessPlatformOptions(option.TunPlatformOptions) error                  { return nil }
func (*platform) UnderNetworkExtension() bool                                             { return true }
func (*platform) UnderAppStore() bool                                                     { return true }
func (*platform) NetworkExtensionIncludeAllNetworks() bool                                { return false }
func (*platform) ClearDNSCache()                                                          {}
func (*platform) UsePlatformAutoDetectInterfaceControl() bool                             { return false }
func (*platform) AutoDetectInterfaceControl(int) error                                    { return os.ErrInvalid }
func (*platform) UsePlatformDefaultInterfaceMonitor() bool                                { return false }
func (*platform) CreateDefaultInterfaceMonitor(logger.Logger) tun.DefaultInterfaceMonitor { return nil }
func (*platform) UsePlatformNetworkInterfaces() bool                                      { return false }
func (*platform) NetworkInterfaces() ([]adapter.NetworkInterface, error)                  { return nil, os.ErrInvalid }
func (*platform) RequestPermissionForWIFIState() error                                    { return os.ErrInvalid }
func (*platform) ReadWIFIState(context.Context) adapter.WIFIState                         { return adapter.WIFIState{} }
func (*platform) UsePlatformConnectionOwnerFinder() bool                                  { return false }
func (*platform) FindConnectionOwner(*adapter.FindConnectionOwnerRequest) (*adapter.ConnectionOwner, error) {
	return nil, os.ErrInvalid
}
func (*platform) UsePlatformWIFIMonitor() bool                              { return false }
func (*platform) UsePlatformNotification() bool                             { return false }
func (*platform) SendNotification(*adapter.Notification) error              { return os.ErrInvalid }
func (*platform) CancelNotification(string, int32) error                    { return os.ErrInvalid }
func (*platform) UsePlatformNeighborResolver() bool                         { return false }
func (*platform) StartNeighborMonitor(adapter.NeighborUpdateListener) error { return os.ErrInvalid }
func (*platform) CloseNeighborMonitor(adapter.NeighborUpdateListener) error { return os.ErrInvalid }
func (*platform) UsePlatformShell() bool                                    { return false }
func (*platform) CheckPlatformShell() error                                 { return os.ErrInvalid }
func (*platform) OpenShellSession(*adapter.PlatformUser, string, []string, string, int32, int32) (adapter.ShellSession, error) {
	return nil, os.ErrInvalid
}
func (*platform) LookupUser(string) (*adapter.PlatformUser, error) { return nil, os.ErrInvalid }
func (*platform) LookupSFTPServer() (string, error)                { return "", os.ErrInvalid }
func (*platform) ReadSystemSSHHostKey() ([]byte, error)            { return nil, os.ErrInvalid }
func (*platform) TailscaleHostname() string                        { return "" }
func (*platform) UsePlatformBridge() bool                          { return false }
func (*platform) CreateBridge(adapter.BridgeOptions) (adapter.BridgeSession, error) {
	return nil, os.ErrInvalid
}
