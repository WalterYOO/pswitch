package cli

import (
	"fmt"
	"os"
	"slices"
	"strings"
	"unicode"

	"pswitch/internal/config"
)

const noProxyUsage = `用法: pswitch no-proxy [list]
      pswitch no-proxy add <项...>
      pswitch no-proxy remove <项...>
      pswitch no-proxy set <项...>
      pswitch no-proxy clear`

// parseNoProxyEntries 把命令行参数拆成 no_proxy 项：支持逗号分隔，拒绝空白。
func parseNoProxyEntries(args []string) ([]string, error) {
	entries := []string{}
	for _, arg := range args {
		if arg == "--" {
			continue
		}
		for _, part := range strings.Split(arg, ",") {
			entry := strings.TrimSpace(part)
			if entry == "" {
				continue
			}
			if strings.ContainsFunc(entry, unicode.IsSpace) {
				return nil, fmt.Errorf("no_proxy 项不能包含空白: %q", entry)
			}
			if strings.HasPrefix(entry, "-") {
				return nil, fmt.Errorf("no_proxy 项不能以 - 开头: %q", entry)
			}
			entries = append(entries, entry)
		}
	}
	return config.NormalizeNoProxy(entries), nil
}

// removeNoProxy 按大小写不敏感删除，返回保留项与被删除项。
func removeNoProxy(current, entries []string) (kept, removed []string) {
	keys := make(map[string]struct{}, len(entries))
	for _, entry := range entries {
		keys[strings.ToLower(entry)] = struct{}{}
	}
	kept = []string{}
	removed = []string{}
	for _, entry := range current {
		if _, ok := keys[strings.ToLower(entry)]; ok {
			removed = append(removed, entry)
		} else {
			kept = append(kept, entry)
		}
	}
	return kept, removed
}

func printNoProxy(items []string) {
	fmt.Printf("pswitch no_proxy: %s\n", joinOrEmpty(items))
}

// cmdNoProxy 查看或修改 pswitch 配置里的 no_proxy 列表。
func cmdNoProxy(args []string) int {
	for _, arg := range args {
		if arg == "--" {
			break
		}
		if arg == "-h" || arg == "--help" {
			fmt.Println(noProxyUsage)
			return 0
		}
	}
	action := "list"
	rest := []string{}
	if len(args) > 0 {
		action, rest = args[0], args[1:]
	}
	switch action {
	case "list", "add", "remove", "set", "clear":
	default:
		fmt.Fprintln(os.Stderr, noProxyUsage)
		return 2
	}
	if (action == "list" || action == "clear") && len(rest) > 0 {
		fmt.Fprintln(os.Stderr, noProxyUsage)
		return 2
	}
	if (action == "add" || action == "remove" || action == "set") && len(rest) == 0 {
		fmt.Fprintln(os.Stderr, noProxyUsage)
		return 2
	}
	entries, err := parseNoProxyEntries(rest)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 2
	}
	if (action == "add" || action == "remove" || action == "set") && len(entries) == 0 {
		fmt.Fprintln(os.Stderr, noProxyUsage)
		return 2
	}

	cfg := config.Load()
	current := append([]string{}, cfg.NoProxy...)
	if action == "list" {
		printNoProxy(current)
		return 0
	}

	currentKeys := make(map[string]struct{}, len(current))
	for _, entry := range current {
		currentKeys[strings.ToLower(entry)] = struct{}{}
	}

	next := current
	switch action {
	case "clear":
		next = []string{}
		fmt.Println("已清空 no_proxy")
	case "set":
		next = entries
		fmt.Printf("已设置: %s\n", strings.Join(entries, ", "))
	case "add":
		added, existing := []string{}, []string{}
		for _, entry := range entries {
			if _, ok := currentKeys[strings.ToLower(entry)]; ok {
				existing = append(existing, entry)
			} else {
				added = append(added, entry)
			}
		}
		next = config.NoProxyUnion(current, entries)
		if len(added) > 0 {
			fmt.Printf("已添加: %s\n", strings.Join(added, ", "))
		}
		if len(existing) > 0 {
			fmt.Printf("已存在: %s\n", strings.Join(existing, ", "))
		}
	case "remove":
		var removed []string
		next, removed = removeNoProxy(current, entries)
		missing := []string{}
		for _, entry := range entries {
			if _, ok := currentKeys[strings.ToLower(entry)]; !ok {
				missing = append(missing, entry)
			}
		}
		if len(removed) > 0 {
			fmt.Printf("已移除: %s\n", strings.Join(removed, ", "))
		}
		if len(missing) > 0 {
			fmt.Printf("未找到: %s\n", strings.Join(missing, ", "))
		}
	}

	changed := !slices.Equal(next, current)
	if changed {
		cfg.NoProxy = next
		if err := config.Save(cfg); err != nil {
			fmt.Fprintf(os.Stderr, "保存配置失败: %v\n", err)
			return 1
		}
	} else {
		fmt.Println("配置未变化")
	}
	printNoProxy(next)
	if changed {
		fmt.Println("提示: 执行 pswitch system on 写入系统代理 bypass（删除项需确认或用 --bypass overwrite）")
	}
	return 0
}
