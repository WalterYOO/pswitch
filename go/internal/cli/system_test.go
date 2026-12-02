package cli

import (
	"strings"
	"testing"

	"pswitch/internal/config"
)

func TestParseSystemBypass(t *testing.T) {
	empty, ok := parseSystemBypass("There aren't any bypass domains set on Wi-Fi.\n")
	if !ok || len(empty) != 0 {
		t.Fatalf("empty bypass = %v, ok=%v", empty, ok)
	}
	got, ok := parseSystemBypass("127.0.0.1\n\nlocalhost\n*.local\nLOCALHOST\n")
	want := []string{"127.0.0.1", "localhost", "*.local"}
	if !ok {
		t.Fatal("valid output should parse")
	}
	if len(got) != len(want) {
		t.Fatalf("got %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("got %v, want %v", got, want)
		}
	}

	// 无授权时 networksetup 退出码为 0 但 stdout 是错误文本。
	if _, ok := parseSystemBypass("AuthorizationCreate() failed: -60008\n"); ok {
		t.Fatal("error text must not parse as a bypass entry")
	}
}

func TestBypassArgsEmpty(t *testing.T) {
	got := strings.Join(bypassArgs("Wi-Fi", nil), " ")
	if got != "-setproxybypassdomains Wi-Fi Empty" {
		t.Fatalf("empty bypass args = %q", got)
	}
	got = strings.Join(bypassArgs("Wi-Fi", []string{"127.0.0.1", "localhost"}), " ")
	if got != "-setproxybypassdomains Wi-Fi 127.0.0.1 localhost" {
		t.Fatalf("bypass args = %q", got)
	}
}

func TestTakeBypassFlag(t *testing.T) {
	rest, mode, err := takeBypassFlag([]string{"--bypass", "merge", "target"})
	if err != nil || mode != "merge" || len(rest) != 1 || rest[0] != "target" {
		t.Fatalf("rest=%v mode=%q err=%v", rest, mode, err)
	}
	for _, args := range [][]string{
		{"--bypass"},
		{"--bypass="},
		{"--bypass", "bad"},
		{"--bypass=bad"},
	} {
		if _, _, err := takeBypassFlag(args); err == nil {
			t.Fatalf("%v should be rejected", args)
		}
	}
}

func TestResolveSystemTarget(t *testing.T) {
	cfg := config.Config{Upstreams: []config.Upstream{
		{Name: "office", Addr: "10.0.0.8:8080", Enabled: true},
		{Name: "off", Addr: "10.0.0.9:9090", Enabled: false},
	}}

	tests := []struct {
		name   string
		target string
		wantH  string
		wantP  int
		wantOK bool
	}{
		{"by name", "office", "10.0.0.8", 8080, true},
		{"by configured addr", "10.0.0.8:8080", "10.0.0.8", 8080, true},
		{"raw addr", "192.168.1.2:3128", "192.168.1.2", 3128, true},
		{"disabled upstream", "off", "", 0, false},
		{"unknown name", "nope", "", 0, false},
		{"bad addr", "nope:port", "", 0, false},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			h, p, ok := resolveSystemTarget(cfg, tt.target)
			if ok != tt.wantOK || h != tt.wantH || p != tt.wantP {
				t.Fatalf("resolveSystemTarget(%q) = (%q, %d, %v), want (%q, %d, %v)",
					tt.target, h, p, ok, tt.wantH, tt.wantP, tt.wantOK)
			}
		})
	}
}
