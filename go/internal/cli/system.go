package cli

import (
	"bufio"
	"fmt"
	"os"
	"os/exec"
	"regexp"
	"runtime"
	"strings"
	"time"
	"unicode"

	"pswitch/internal/config"
	"pswitch/internal/launchd"
	"pswitch/internal/server"
)

func cmdInstall(args []string) int {
	if code, ok := requireNoArgs(args, "install"); !ok {
		return code
	}
	cfg := config.Load()
	if cfg.Mode != config.ModeDirect {
		if !requireUpstreams(cfg, "安装开机自启") {
			return 1
		}
		if !requireEnabledUpstreams(cfg, "安装开机自启") {
			return 1
		}
	}
	if runtime.GOOS != "darwin" {
		fmt.Println("仅支持 macOS 的 launchd")
		return 1
	}
	exe, err := os.Executable()
	if err != nil {
		fmt.Printf("找不到可执行文件: %v\n", err)
		return 1
	}
	if err := launchd.WritePlist(exe); err != nil {
		fmt.Printf("写入 plist 失败: %v\n", err)
		return 1
	}
	_, _ = launchd.Bootout()
	out, err := launchd.Bootstrap()
	if err != nil && !strings.Contains(out, "already bootstrapped") {
		fmt.Printf("launchctl 失败: %s\n", strings.TrimSpace(out))
		return 1
	}

	host, port, splitErr := config.SplitHostPort(cfg.Listen)
	if splitErr != nil {
		fmt.Println(splitErr)
		return 1
	}
	for i := 0; i < 100; i++ {
		if pid := server.DaemonRunning(); pid != 0 &&
			server.PortOpen(host, port, 400*time.Millisecond) {
			fmt.Printf("已安装开机自启并启动 (pid %d)，监听 %s:%d\n", pid, host, port)
			fmt.Printf("plist: %s\n", launchd.PlistPath())
			fmt.Println("停止并禁用: pswitch uninstall")
			return 0
		}
		time.Sleep(100 * time.Millisecond)
	}
	fmt.Printf("已安装开机自启: %s（进程尚未就绪，看日志 %s）\n",
		launchd.PlistPath(), config.LogPath())
	fmt.Println("停止并禁用: pswitch uninstall")
	return 0
}

func cmdUninstall(args []string) int {
	_, _ = launchd.Bootout()
	launchd.RemovePlist()
	cmdStop(nil)
	fmt.Println("已卸载开机自启")
	return 0
}

var reService = regexp.MustCompile(`^\((?:\*)?\d+\)\s+(.+)$`)

// activeNetworkService 按默认路由找到当前活动的网络服务名。
func activeNetworkService() string {
	out, err := exec.Command("route", "-n", "get", "default").Output()
	if err != nil {
		return ""
	}
	iface := ""
	for _, line := range strings.Split(string(out), "\n") {
		if i := strings.Index(line, "interface:"); i >= 0 {
			iface = strings.TrimSpace(line[i+len("interface:"):])
			break
		}
	}
	if iface == "" {
		return ""
	}

	order, err := exec.Command("networksetup", "-listnetworkserviceorder").Output()
	if err != nil {
		return ""
	}
	svc := ""
	for _, line := range strings.Split(string(order), "\n") {
		if m := reService.FindStringSubmatch(strings.TrimSpace(line)); m != nil {
			svc = strings.TrimSpace(m[1])
			continue
		}
		if svc != "" && strings.Contains(line, "Device:") {
			dev := strings.SplitN(line, "Device:", 2)[1]
			dev = strings.TrimSpace(strings.SplitN(dev, ")", 2)[0])
			if dev == iface {
				return svc
			}
		}
	}
	return ""
}

// bypassArgs 生成 -setproxybypassdomains 参数；空列表必须显式传 Empty。
func bypassArgs(svc string, noProxy []string) []string {
	list := noProxy
	if len(list) == 0 {
		list = []string{"Empty"}
	}
	return append([]string{"-setproxybypassdomains", svc}, list...)
}

func setSystemProxy(svc, host string, port int, noProxy []string) error {
	portStr := fmt.Sprintf("%d", port)
	for _, args := range [][]string{
		{"-setwebproxy", svc, host, portStr},
		{"-setsecurewebproxy", svc, host, portStr},
		{"-setsocksfirewallproxy", svc, host, portStr},
		bypassArgs(svc, noProxy),
	} {
		out, err := exec.Command("networksetup", args...).CombinedOutput()
		if err != nil {
			detail := strings.TrimSpace(string(out))
			if detail != "" {
				return fmt.Errorf("networksetup %s 失败: %s", strings.Join(args, " "), detail)
			}
			return fmt.Errorf("networksetup %s 失败: %v", strings.Join(args, " "), err)
		}
	}
	return nil
}

// getSystemBypass 读取系统 bypass 列表；第二个返回值表示读取是否成功。
func getSystemBypass(svc string) ([]string, bool) {
	var stdout, stderr strings.Builder
	cmd := exec.Command("networksetup", "-getproxybypassdomains", svc)
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return nil, false
	}
	// 无授权 / 非 GUI 会话时可能把错误写到 stderr，退出码仍为 0。
	if strings.TrimSpace(stderr.String()) != "" {
		return nil, false
	}
	return parseSystemBypass(stdout.String())
}

func validBypassEntry(entry string) bool {
	if entry == "" || strings.ContainsFunc(entry, unicode.IsSpace) {
		return false
	}
	if strings.ContainsAny(entry, "()\"',;") {
		return false
	}
	switch strings.ToLower(entry) {
	case "error", "failed", "null", "none":
		return false
	}
	return true
}

func parseSystemBypass(out string) ([]string, bool) {
	entries := []string{}
	for _, line := range strings.Split(out, "\n") {
		entry := strings.TrimSpace(line)
		if entry == "" {
			continue
		}
		low := strings.ToLower(entry)
		// 空列表时输出 "There aren't any bypass domains set on ..."
		if strings.HasPrefix(low, "there ") && strings.Contains(low, "bypass") {
			continue
		}
		if !validBypassEntry(entry) {
			return nil, false
		}
		entries = append(entries, entry)
	}
	return config.NormalizeNoProxy(entries), true
}

// resolveBypass 对系统 bypass 与 pswitch 配置做差异处理，返回要写入的列表。
// mode 为空时交互询问；第二个返回值 false 表示取消或无法继续。
func resolveBypass(cfg *config.Config, svc, mode string) ([]string, bool) {
	configured := append([]string{}, cfg.NoProxy...)
	systemList, ok := getSystemBypass(svc)
	if !ok {
		if mode == "overwrite" {
			fmt.Println("无法读取系统 bypass 列表，按 --bypass overwrite 用 pswitch 配置写入")
			return configured, true
		}
		fmt.Println("无法读取系统 bypass 列表，已中止（不会覆盖系统列表）；确认要覆盖可改用 --bypass overwrite")
		return nil, false
	}
	extras := config.NoProxyMissing(systemList, configured)
	if len(extras) == 0 {
		return configured, true
	}

	fmt.Printf("系统 bypass 有 pswitch 未包含的项: %s\n", strings.Join(extras, ", "))
	applyMerge := func() ([]string, bool) {
		merged := config.NoProxyUnion(configured, systemList)
		cfg.NoProxy = merged
		if err := config.Save(*cfg); err != nil {
			fmt.Printf("保存配置失败: %v\n", err)
			return nil, false
		}
		fmt.Printf("已并入 pswitch 配置: %s\n", joinOrEmpty(merged))
		return merged, true
	}
	switch mode {
	case "merge":
		return applyMerge()
	case "overwrite":
		fmt.Println("按 pswitch 配置写入，系统独有项将被丢弃")
		return configured, true
	}
	if !stdinIsTTY() {
		fmt.Println("非交互环境：请用 --bypass merge（并入配置）或 --bypass overwrite（丢弃系统项）")
		return nil, false
	}

	fmt.Println("  [m] 并入 pswitch 配置并应用")
	fmt.Println("  [o] 用 pswitch 配置覆盖系统（丢弃上述项）")
	fmt.Println("  [c] 取消")
	reader := bufio.NewReader(os.Stdin)
	for {
		fmt.Print("选择 [m/o/c]: ")
		line, err := reader.ReadString('\n')
		if err != nil && line == "" {
			fmt.Println()
			return nil, false
		}
		switch strings.ToLower(strings.TrimSpace(line)) {
		case "m", "merge":
			return applyMerge()
		case "o", "overwrite":
			fmt.Println("按 pswitch 配置写入，系统独有项将被丢弃")
			return configured, true
		case "c", "cancel", "":
			fmt.Println("已取消")
			return nil, false
		default:
			fmt.Println("请输入 m、o 或 c")
		}
	}
}

func joinOrEmpty(items []string) string {
	if len(items) == 0 {
		return "（空）"
	}
	return strings.Join(items, ", ")
}

// resolveSystemTarget 把 system use 的参数解析成 host:port：
// 上游名字优先，否则按 host:port 直接使用。
func resolveSystemTarget(cfg config.Config, target string) (string, int, bool) {
	for _, u := range cfg.Upstreams {
		if u.Name == target {
			if !u.Enabled {
				fmt.Printf("%s 已被禁用，先 pswitch enable %s\n", u.Name, u.Name)
				return "", 0, false
			}
			host, port, err := config.SplitHostPort(u.Addr)
			if err != nil {
				fmt.Println(err)
				return "", 0, false
			}
			return host, port, true
		}
	}
	if host, port, err := config.SplitHostPort(target); err == nil {
		return host, port, true
	}
	fmt.Printf("没有这个上游也不是合法地址: %s\n", target)
	fmt.Printf("可选: %s，或直接给 host:port\n", allNames(cfg))
	return "", 0, false
}

func cmdSystemUse(cfg config.Config, target, mode string) int {
	host, port, ok := resolveSystemTarget(cfg, target)
	if !ok {
		return 1
	}
	svc := activeNetworkService()
	if svc == "" {
		fmt.Println("找不到当前活动的网络服务")
		return 1
	}
	noProxy, ok := resolveBypass(&cfg, svc, mode)
	if !ok {
		return 1
	}
	if err := setSystemProxy(svc, host, port, noProxy); err != nil {
		fmt.Println(err)
		return 1
	}
	named := false
	for _, u := range cfg.Upstreams {
		if u.Name == target {
			named = true
			break
		}
	}
	if named {
		fmt.Printf("系统代理（%s）已直接指向上游 %s (%s:%d)\n", svc, target, host, port)
	} else {
		fmt.Printf("系统代理（%s）已直接指向 %s:%d\n", svc, host, port)
	}
	fmt.Println("注意：这不经过 pswitch，use / 故障转移都不生效；恢复本地端口: pswitch system on")
	return 0
}

const systemUsage = `用法: pswitch system on [--bypass merge|overwrite]
       pswitch system off|status
       pswitch system use <上游名字|host:port> [--bypass merge|overwrite]
       pswitch system bypass [--merge|--overwrite]`

// takeBypassFlag 从参数中取出 --bypass merge|overwrite，返回剩余参数与模式。
func takeBypassFlag(args []string) ([]string, string, error) {
	rest := make([]string, 0, len(args))
	mode := ""
	seen := false
	for i := 0; i < len(args); i++ {
		arg := args[i]
		switch {
		case arg == "--bypass":
			seen = true
			if i+1 >= len(args) {
				return nil, "", fmt.Errorf("--bypass 需要一个值: merge 或 overwrite")
			}
			i++
			mode = args[i]
		case strings.HasPrefix(arg, "--bypass="):
			seen = true
			mode = strings.TrimPrefix(arg, "--bypass=")
		default:
			rest = append(rest, arg)
		}
	}
	if seen && mode == "" {
		return nil, "", fmt.Errorf("--bypass 需要一个值: merge 或 overwrite")
	}
	if mode != "" && mode != "merge" && mode != "overwrite" {
		return nil, "", fmt.Errorf("--bypass 只接受 merge 或 overwrite")
	}
	return rest, mode, nil
}

func cmdSystemBypass(args []string) int {
	merge, overwrite := false, false
	for _, arg := range args {
		switch arg {
		case "--merge":
			merge = true
		case "--overwrite":
			overwrite = true
		default:
			fmt.Fprintf(os.Stderr, "未知参数: %s\n%s\n", arg, systemUsage)
			return 2
		}
	}
	if merge && overwrite {
		fmt.Println("--merge 与 --overwrite 只能选一个")
		return 2
	}
	svc := activeNetworkService()
	if svc == "" {
		fmt.Println("找不到当前活动的网络服务")
		return 1
	}
	cfg := config.Load()
	configured := append([]string{}, cfg.NoProxy...)
	systemList, ok := getSystemBypass(svc)
	if !ok {
		fmt.Println("无法读取系统 bypass 列表")
		return 1
	}
	if merge {
		merged := config.NoProxyUnion(configured, systemList)
		cfg.NoProxy = merged
		if err := config.Save(cfg); err != nil {
			fmt.Printf("保存配置失败: %v\n", err)
			return 1
		}
		fmt.Printf("pswitch no_proxy 已并入系统项: %s\n", joinOrEmpty(merged))
		fmt.Println("执行 pswitch system on 让系统代理生效")
		return 0
	}
	if overwrite {
		cfg.NoProxy = systemList
		if err := config.Save(cfg); err != nil {
			fmt.Printf("保存配置失败: %v\n", err)
			return 1
		}
		fmt.Printf("pswitch no_proxy 已被系统列表覆盖: %s\n", joinOrEmpty(systemList))
		fmt.Println("执行 pswitch system on 让系统代理生效")
		return 0
	}
	fmt.Printf("pswitch no_proxy: %s\n", joinOrEmpty(configured))
	fmt.Printf("系统 bypass（%s）: %s\n", svc, joinOrEmpty(systemList))
	fmt.Printf("系统独有: %s\n", joinOr(systemList, configured, "无"))
	fmt.Printf("pswitch 独有: %s\n", joinOr(configured, systemList, "无"))
	return 0
}

// joinOr 返回 first 里不在 second 中的项，空时返回 empty。
func joinOr(first, second []string, empty string) string {
	missing := config.NoProxyMissing(first, second)
	if len(missing) == 0 {
		return empty
	}
	return strings.Join(missing, ", ")
}

func cmdSystem(args []string) int {
	if len(args) == 0 {
		fmt.Fprintln(os.Stderr, systemUsage)
		return 2
	}
	action := args[0]
	rest, mode, err := takeBypassFlag(args[1:])
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 2
	}
	if action == "bypass" {
		if mode != "" {
			fmt.Fprintln(os.Stderr, systemUsage)
			return 2
		}
		return cmdSystemBypass(rest)
	}
	if action == "use" {
		if len(rest) != 1 || strings.HasPrefix(rest[0], "-") {
			fmt.Fprintln(os.Stderr, systemUsage)
			return 2
		}
		return cmdSystemUse(config.Load(), rest[0], mode)
	}
	if action != "on" && action != "off" && action != "status" {
		fmt.Fprintln(os.Stderr, systemUsage)
		return 2
	}
	if len(rest) != 0 || (mode != "" && action != "on") {
		fmt.Fprintln(os.Stderr, systemUsage)
		return 2
	}
	cfg := config.Load()
	if cfg.Mode != config.ModeDirect && !requireUpstreams(cfg, "修改系统代理") {
		return 1
	}
	if action == "on" && server.DaemonRunning() == 0 {
		fmt.Println("守护进程未运行，先 pswitch start 或 pswitch install")
		return 1
	}
	if action == "on" && cfg.Mode != config.ModeDirect &&
		!requireEnabledUpstreams(cfg, "开启系统代理") {
		return 1
	}
	svc := activeNetworkService()
	if svc == "" {
		fmt.Println("找不到当前活动的网络服务")
		return 1
	}
	host, port, err := config.SplitHostPort(cfg.Listen)
	if err != nil {
		fmt.Println(err)
		return 1
	}
	if host == "0.0.0.0" {
		host = "127.0.0.1"
	}
	portStr := fmt.Sprintf("%d", port)

	if action == "on" {
		noProxy, ok := resolveBypass(&cfg, svc, mode)
		if !ok {
			return 1
		}
		if err := setSystemProxy(svc, host, port, noProxy); err != nil {
			fmt.Println(err)
			return 1
		}
		fmt.Printf("系统代理（%s）已指向 %s:%s\n", svc, host, portStr)
		return 0
	}
	if action == "off" {
		for _, args := range [][]string{
			{"-setwebproxystate", svc, "off"},
			{"-setsecurewebproxystate", svc, "off"},
			{"-setsocksfirewallproxystate", svc, "off"},
		} {
			out, err := exec.Command("networksetup", args...).CombinedOutput()
			if err != nil {
				detail := strings.TrimSpace(string(out))
				if detail != "" {
					fmt.Printf("networksetup %s 失败: %s\n", strings.Join(args, " "), detail)
				} else {
					fmt.Printf("networksetup %s 失败: %v\n", strings.Join(args, " "), err)
				}
				return 1
			}
		}
		fmt.Printf("系统代理（%s）已关闭\n", svc)
		return 0
	}

	for _, item := range []struct{ kind, flag string }{
		{"HTTP", "-getwebproxy"},
		{"HTTPS", "-getsecurewebproxy"},
		{"SOCKS", "-getsocksfirewallproxy"},
	} {
		out, _ := exec.Command("networksetup", item.flag, svc).Output()
		data := map[string]string{}
		for _, line := range strings.Split(string(out), "\n") {
			if k, v, ok := strings.Cut(line, ":"); ok {
				data[strings.TrimSpace(k)] = strings.TrimSpace(v)
			}
		}
		state := "关"
		if data["Enabled"] == "Yes" {
			state = "开"
		}
		fmt.Printf("  %-6s%s  %s:%s\n", item.kind, state, data["Server"], data["Port"])
	}
	return 0
}
