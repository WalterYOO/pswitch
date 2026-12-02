package cli

import (
	"reflect"
	"testing"
)

func TestParseNoProxyEntries(t *testing.T) {
	got, err := parseNoProxyEntries([]string{"*.corp.example,10.0.0.0/8", " localhost ", "LOCALHOST"})
	if err != nil {
		t.Fatal(err)
	}
	want := []string{"*.corp.example", "10.0.0.0/8", "localhost"}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func TestParseNoProxyEntriesRejectsWhitespace(t *testing.T) {
	if _, err := parseNoProxyEntries([]string{"bad entry"}); err == nil {
		t.Fatal("expected error for whitespace entry")
	}
}

func TestParseNoProxyEntriesRejectsLeadingDash(t *testing.T) {
	if _, err := parseNoProxyEntries([]string{"--help"}); err == nil {
		t.Fatal("expected error for leading dash")
	}
}

func TestParseNoProxyEntriesSkipsEmptyParts(t *testing.T) {
	got, err := parseNoProxyEntries([]string{",,a,,", " , "})
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got, []string{"a"}) {
		t.Fatalf("got %v", got)
	}
}

func TestParseNoProxyEntriesSkipsSeparator(t *testing.T) {
	got, err := parseNoProxyEntries([]string{"--", "a"})
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got, []string{"a"}) {
		t.Fatalf("got %v", got)
	}
}

func TestRemoveNoProxyCaseInsensitive(t *testing.T) {
	kept, removed := removeNoProxy(
		[]string{"127.0.0.1", "localhost", "*.corp.example"},
		[]string{"LOCALHOST", "missing"},
	)
	if !reflect.DeepEqual(kept, []string{"127.0.0.1", "*.corp.example"}) {
		t.Fatalf("kept = %v", kept)
	}
	if !reflect.DeepEqual(removed, []string{"localhost"}) {
		t.Fatalf("removed = %v", removed)
	}
}
