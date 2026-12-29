package main

import (
	"context"
	"strings"
	"testing"

	"github.com/metacubex/mihomo/hub/executor"
	"github.com/sagernet/sing-box/include"
	"github.com/sagernet/sing-box/option"
	sjson "github.com/sagernet/sing/common/json"
	xray "github.com/xtls/xray-core/core"
)

// Decode the shared planner's tunnel shapes without opening a tunnel, creating
// an interface, installing routes, performing DNS lookups or starting a core.
func TestTunnelFormats(t *testing.T) {
	t.Run("xray", func(t *testing.T) {
		raw := `{"log":{"loglevel":"none"},"inbounds":[{"tag":"tun-in","protocol":"tun",
			"settings":{"mtu":1400},"sniffing":{"enabled":true,"routeOnly":true,
			"destOverride":["http","tls","quic"]}}],
			"outbounds":[{"protocol":"freedom","tag":"direct"}]}`
		if _, err := xray.LoadConfig("json", strings.NewReader(raw)); err != nil {
			t.Fatal(err)
		}
	})
	t.Run("sing-box", func(t *testing.T) {
		raw := `{"log":{"disabled":true},"inbounds":[{"type":"tun","tag":"tun-in",
			"address":["198.18.0.1/30","fd5c:1c55:74c2::1/64"],"mtu":1400,
			"auto_route":false,"stack":"gvisor"}],"outbounds":[{"type":"direct","tag":"direct"}],
			"route":{"rules":[{"action":"sniff","sniffer":["http","tls","quic"]}],"final":"direct"}}`
		ctx := include.Context(context.Background())
		if _, err := sjson.UnmarshalExtendedContext[option.Options](ctx, []byte(raw)); err != nil {
			t.Fatal(err)
		}
	})
	t.Run("mihomo", func(t *testing.T) {
		raw := `{"mode":"rule","bind-address":"127.0.0.1","allow-lan":false,"ipv6":true,
			"log-level":"silent","dns":{"enable":false},"proxies":[],"rules":["MATCH,DIRECT"],
			"tun":{"enable":true,"stack":"gvisor","auto-route":false,"auto-detect-interface":false,
			"mtu":1400,"dns-hijack":[],"inet6-address":["fd5c:1c55:74c2::1/64"]},
			"sniffer":{"enable":true,"override-destination":false,"sniff":{"HTTP":{"ports":["1-65535"]},
			"TLS":{"ports":["1-65535"]},"QUIC":{"ports":["1-65535"]}}}}`
		config, err := executor.ParseWithBytes([]byte(raw))
		if err != nil {
			t.Fatal(err)
		}
		tun := config.General.Tun
		if !tun.Enable || tun.AutoRoute || tun.AutoDetectInterface || tun.MTU != 1400 || len(tun.Inet6Address) != 1 {
			t.Fatal("unexpected tunnel settings")
		}
	})
}
