package config

import (
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"testing"
)

func TestSplitHostPort(t *testing.T) {
	host, port, err := SplitHostPort("127.0.0.1:17890")
	if err != nil || host != "127.0.0.1" || port != 17890 {
		t.Fatalf("got %q %d %v", host, port, err)
	}
	for _, bad := range []string{"", "host", ":80", "host:x", "host:99999"} {
		if _, _, err := SplitHostPort(bad); err == nil {
			t.Fatalf("%q should be rejected", bad)
		}
	}
}

func TestSplitHostPortDefault(t *testing.T) {
	host, port, err := SplitHostPortDefault("[::1]:8080", nil)
	if err != nil || host != "::1" || port != 8080 {
		t.Fatalf("ipv6: got %q %d %v", host, port, err)
	}
	def := 80
	host, port, err = SplitHostPortDefault("example.com", &def)
	if err != nil || host != "example.com" || port != 80 {
		t.Fatalf("default: got %q %d %v", host, port, err)
	}
	if _, _, err := SplitHostPortDefault("example.com", nil); err == nil {
		t.Fatal("missing port should be rejected without default")
	}
}

func TestConfigDefaultsAndExtra(t *testing.T) {
	home := t.TempDir()
	t.Setenv("PSWITCH_HOME", home)
	payload := `{
	  "mode": "manual",
	  "active": "a",
	  "custom_key": 123,
	  "upstreams": [
	    {"name": "a", "addr": "127.0.0.1:1"},
	    {"name": "b", "addr": "127.0.0.1:2", "enabled": false},
	    {"name": "", "addr": "127.0.0.1:3"}
	  ]
	}`
	path := filepath.Join(home, "config.json")
	if err := os.WriteFile(path, []byte(payload), 0o644); err != nil {
		t.Fatal(err)
	}

	c := Load()
	if c.Listen != "127.0.0.1:17000" || c.Mode != ModeManual {
		t.Fatalf("defaults not applied: %+v", c)
	}
	if len(c.Upstreams) != 2 {
		t.Fatalf("empty-name upstream should be filtered, got %d", len(c.Upstreams))
	}
	if !c.Upstreams[0].Enabled {
		t.Fatal("missing enabled should default to true")
	}
	if c.Upstreams[1].Enabled {
		t.Fatal("explicit enabled=false should be kept")
	}
	if got := len(Enabled(&c)); got != 1 {
		t.Fatalf("enabled count = %d", got)
	}

	if err := Save(c); err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	if m["custom_key"] != float64(123) {
		t.Fatalf("unknown key not preserved: %v", m["custom_key"])
	}
}

func TestNormalizeCIDR(t *testing.T) {
	ok := map[string]string{
		"192.168.3.40":    "192.168.3.40/32",
		"192.168.3.40/24": "192.168.3.0/24",
		"10.0.0.0/8":      "10.0.0.0/8",
		"::1":             "::1/128",
		"2001:db8::/32":   "2001:db8::/32",
	}
	for in, want := range ok {
		got, err := NormalizeCIDR(in)
		if err != nil || got != want {
			t.Errorf("NormalizeCIDR(%q) = %q, %v；期望 %q", in, got, err, want)
		}
	}
	for _, bad := range []string{"", "300.1.1.1", "10.0.0.0/33", "abc"} {
		if _, err := NormalizeCIDR(bad); err == nil {
			t.Errorf("NormalizeCIDR(%q) 应该报错", bad)
		}
	}
}

func TestPeerAllowed(t *testing.T) {
	allow := ParseCIDRs([]string{"192.168.3.0/24", "bad-entry"})
	for _, ip := range []string{"127.0.0.1", "::1", "192.168.3.9"} {
		if !PeerAllowed(allow, nil, net.ParseIP(ip)) {
			t.Errorf("%s 应该被允许", ip)
		}
	}
	for _, ip := range []string{"192.168.4.9", "10.0.0.1"} {
		if PeerAllowed(allow, nil, net.ParseIP(ip)) {
			t.Errorf("%s 应该被拒绝", ip)
		}
	}
	if PeerAllowed(nil, nil, net.ParseIP("192.168.3.9")) {
		t.Error("空允许列表只应放行回环地址")
	}

	deny := ParseCIDRs([]string{"192.168.3.40/32"})
	if PeerAllowed(allow, deny, net.ParseIP("192.168.3.40")) {
		t.Error("deny 应优先于 allow")
	}
	if !PeerAllowed(allow, deny, net.ParseIP("192.168.3.41")) {
		t.Error("未被 deny 的地址应继续按 allow 放行")
	}
	if !PeerAllowed(nil, ParseCIDRs([]string{"127.0.0.1/32"}), net.ParseIP("127.0.0.1")) {
		t.Error("回环地址不应被 deny 拒绝")
	}
}

func TestNormalizeNoProxy(t *testing.T) {
	got := NormalizeNoProxy([]string{" 127.0.0.1 ", "", "localhost", "LOCALHOST", "*.local"})
	want := []string{"127.0.0.1", "localhost", "*.local"}
	if len(got) != len(want) {
		t.Fatalf("got %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("got %v, want %v", got, want)
		}
	}

	missing := NoProxyMissing([]string{"localhost", "*.local", "169.254/16"}, []string{"127.0.0.1", "LocalHost"})
	if len(missing) != 2 || missing[0] != "*.local" || missing[1] != "169.254/16" {
		t.Fatalf("missing = %v", missing)
	}
	union := NoProxyUnion([]string{"127.0.0.1", "localhost"}, []string{"localhost", "*.local"})
	if NoProxyJoin(union) != "127.0.0.1,localhost,*.local" {
		t.Fatalf("union = %v", union)
	}
}

func TestLoadNoProxy(t *testing.T) {
	home := t.TempDir()
	t.Setenv("PSWITCH_HOME", home)
	path := filepath.Join(home, "config.json")

	// 缺省值
	if err := os.WriteFile(path, []byte(`{}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := NoProxyJoin(Load().NoProxy); got != "127.0.0.1,localhost" {
		t.Fatalf("default no_proxy = %q", got)
	}

	// 逗号分隔字符串 + 去重
	if err := os.WriteFile(path, []byte(`{"no_proxy": " 127.0.0.1, localhost ,LOCALHOST"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := NoProxyJoin(Load().NoProxy); got != "127.0.0.1,localhost" {
		t.Fatalf("string no_proxy = %q", got)
	}

	// 显式空数组保持为空，不回落到默认值
	if err := os.WriteFile(path, []byte(`{"no_proxy": []}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := Load().NoProxy; len(got) != 0 {
		t.Fatalf("empty no_proxy = %v", got)
	}

	// null / 非法类型回落到默认值，且不影响其它字段
	for _, payload := range []string{
		`{"no_proxy": null, "listen": "127.0.0.1:18000"}`,
		`{"no_proxy": 123, "listen": "127.0.0.1:18000"}`,
	} {
		if err := os.WriteFile(path, []byte(payload), 0o644); err != nil {
			t.Fatal(err)
		}
		c := Load()
		if got := NoProxyJoin(c.NoProxy); got != "127.0.0.1,localhost" {
			t.Fatalf("%s: no_proxy = %q", payload, got)
		}
		if c.Listen != "127.0.0.1:18000" {
			t.Fatalf("%s: listen = %q", payload, c.Listen)
		}
	}

	// 数组里混有非字符串：过滤掉，而不是让整份配置回退默认值。
	for _, tt := range []struct{ payload, want string }{
		{`{"no_proxy": [1, 2]}`, ""},
		{`{"no_proxy": ["a", 1, "b"]}`, "a,b"},
	} {
		if err := os.WriteFile(path, []byte(tt.payload), 0o644); err != nil {
			t.Fatal(err)
		}
		if got := NoProxyJoin(Load().NoProxy); got != tt.want {
			t.Fatalf("%s: no_proxy = %q, want %q", tt.payload, got, tt.want)
		}
	}
}

func TestIsLoopbackHost(t *testing.T) {
	for _, host := range []string{"127.0.0.1", "::1", "localhost", ""} {
		if !IsLoopbackHost(host) {
			t.Errorf("%q 应该视为本机", host)
		}
	}
	for _, host := range []string{"0.0.0.0", "192.168.3.40", "::"} {
		if IsLoopbackHost(host) {
			t.Errorf("%q 不应视为本机", host)
		}
	}
}
