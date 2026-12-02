# 小叽路线图：参考 KuroCat 的差距分析与借鉴清单

> 这份文档记录一次横向分析：**同类的开源桌面宠物项目 KuroCat
> ([qianyiai/KuroCat](https://github.com/qianyiai/KuroCat)，MIT) 做到了什么，
> 我们做到了什么，哪些值得借鉴、哪些不适合我们。**
>
> 分析时间：2026-12-02，对照版本：KuroCat v5.1.8 / 小叽 v1.0.7。
> 结论会过期，事实不会 —— 下面的每一条都标了对方的代码位置，方便自己复核。

## 一、写在最前面：定位不一样

- **小叽** 是「一只住在桌面上的猫」，核心是**手感**：鼠标跟随、按键、表情、
  皮肤编辑器、拖音符。风格是用户自己定的，**不打算改**。
- **KuroCat** 是「桌面上的输入可视化 + AI 编程伴侣 + 直播工具」，做得非常宽：
  键盘配列、手柄、OBS 源、密码防护、多平台打包、AI Agent 集成……
  它比小叽多出来的东西，大部分来自**输入可视化**和**内容创作**两条线。

所以这份清单的取舍原则是：
> **抄「工程解法」和「别人踩过的坑」，不抄「美术资产」和「产品定位」。**

## 二、规模对比

| | KuroCat v5.1.8 | 小叽 v1.0.7 |
|---|---|---|
| 后端 | Rust 45,534 行（26 个模块） | Rust 4,908 行（6 个模块） |
| 前端 | TypeScript + Vite，30+ 模块 | 原生 JS，无构建步骤 |
| 平台 | Win10/11 · macOS 通用(M1-M4+Intel) · Linux x64/ARM64 · 麒麟 V10 · Win7 · Android | Win x64 · macOS arm64 · Linux x64 (deb) |
| 安装包 | ~3 MB | 1.9–4.6 MB（实测） |
| 常驻内存 | ~76 MB | 未实测 |
| 语言 | 9 种 | 中英 2 种 |
| 签名 | 自签证书（权限跨版本保留）+ SignPath 免费代码签名 | ad-hoc（**v1.0.8 起改为固定证书**） |
| CI | 单个 release.yml（641 行），内含 cargo test 与冒烟 | 独立 ci.yml（cargo test）+ release.yml |

**代码量差 9 倍**，但这不代表他们有 9 倍的价值 —— 相当一部分是他们同时维护
2D/3D 双引擎、6 款猫、Win7、Android、麒麟这些**平台 × 引擎的组合爆炸**。
我们要抄的是其中「一次投入、长期收」的那部分。

## 三、功能差距

### 3.1 他们有、我们没有

| 功能 | 他们的做法 | 对我们的价值 | 成本 |
|---|---|---|---|
| **macOS 固定证书签名** | `scripts/macos-codesign.sh` + rcodesign 直接用 p12 签，requirement 固定成「证书叶子」 | ★★★★★ 消掉「每次升级都要重授权」这个最大的用户摩擦 | 低（已做，见 §5 A1） |
| **全局快捷键** | **不用** `RegisterHotKey`，而是在已有的全局键盘流里判组合键（`input_hook.rs:427` `resolve_expression_hotkey`、`:440` `modifiers_match_expression_hotkey`），规格串走 `config.rs:114` 归一化 | ★★★★★ 补我们公开列的缺口 #1，零新增权限，Win/macOS 通吃 | 中（已做，见 §5 A2） |
| **Linux 全局键鼠** | 手写 FFI：`dlopen` + 十几个自己声明的 X11/XRecord 函数类型 + `XRecordRange` 结构体（`input_hook.rs:4516` `pub mod linux_hook`）；Wayland 退回读 `/dev/input/event*` | ★★★★ 补缺口 #2（Linux 现在没有全局跟随）。但 Wayland 那半截要用户 `usermod -aG input`，建议**只做 X11** | 高（~800 行） |
| **静默自动更新** | `updater.rs`（1,484 行）手写：WinHTTP 下载 + 纯 Rust SHA-256 校验 + 读 GitHub Release 的 `digest` 字段 | ★★★ 我们每个版本都得教用户手动下载 | 低（用官方 `tauri-plugin-updater` 就够，~100 行） |
| **AI 编程伴侣** | 往 `~/.claude/settings.json` 合并 `PreToolUse/PostToolUse/Stop/SessionEnd` 等 hook（`lib.rs:1492-1501`），命令是 `<exe> --hook --source Claude`；配一个 MCP server（`mcp.rs`，10 个工具）；猫据此敲键盘/思考冒泡/报错炸毛/完成摇尾巴；多会话用 `session` 字段区分（`agentCompanion.ts` 的 `AgentStatusKind` + `AgentActionKind`） | ★★★★★ **最值得做的一个新功能**：我们的用户本来就是程序员，而这只猫的表现可以完全用我们自己的风格做 | 中高（Rust ~400 + 前端 ~300） |
| **OBS 透明源 / 绿幕窗** | `obs.rs`（921 行）自己起一个 localhost HTTP + SSE 服务，Alpha 透明通道给 OBS 当浏览器源；默认关闭 | ★★★ 想让用户直播的话很有用 | 中 |
| **输密码防偷窥** | `privacy.rs`（4,006 行）：Windows UIA `IsPassword` + Win32 `ES_PASSWORD`；macOS `IsSecureEventInputEnabled` + `AXSecureTextField`；**Linux AT-SPI2 焦点事件 + polkit/pinentry/gcr 认证框**；140 ms 轮询 + `clear_streak` 消抖 | ★★★ 我们的 `secret.rs` 只有 204 行，Linux 基本没有 | 中 |
| **游戏场景适配** | `game_detect.rs`（2,140 行）只读地查前台窗口/可执行文件名（**不注入、不读游戏内存**，`PROCESS_QUERY_LIMITED_INFORMATION`），全屏时自动 30 FPS 省电、让位、可一键卸载钩子 | ★★★ 「打游戏时不误触、不掉帧」是真实痛点；反作弊友好这点尤其值得学 | 中 |
| **多显示器固定** | `windows_display.rs`（631 行）记住显示器 id | ★★ 我们跨屏拖动时缩放已经修过，但没有「钉在某块屏上」 | 低 |
| **手柄 / 触控板** | `gamepad.rs`（3,746 行）macOS IOHID + Linux `/dev/input/js0..js3`；`trackpad.ts` | ★★ 有实体设备的人会觉得可爱 | 中 |
| **键盘配列** | 65% / 98 / 108 / Mac 全配列、小键盘、MacBook 触控板、键鼠左中右分色 | ★★ 好看但和我们的猫没有必然关系 | 高 |
| **9 种语言** | `locales/*.json` + `i18n.rs` | ★★ | 低（但是体力活） |
| **喂零食 / 名牌 / 项圈 / 表情快捷键** | `treat_flavor`、`cat_name_tags`、`collar_color`、`expression_hotkeys` | ★★★ 都是「小投入高讨喜」，而且**完全可以用我们的猫来做** | 低 |
| **Win7 离线包** | `win7_layered.rs`（882 行）+ `webview2-com` + 180 MB 绿包 | ★ 我们不支持 Win7，也不打算支持 | 很高 |
| **Android / 麒麟 V10 / loongarch** | `android/`、`src-kylin/` | ★ 看用户需求 | 很高 |

### 3.2 我们有、他们没有（或做法不同）

| 我们的东西 | 说明 |
|---|---|
| **配置护栏 `sanitize.rs`** | 我们的 `config.rs` 永远不直接 `serde_json::from_str::<Config>()`：一个字段坏了只会坏它自己，不会把整份配置冲掉，也不会让「改了没反应」。他们还是老写法（`config.rs:761`：`if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&content)`）—— 一个字段不认，整份配置就没了。 |
| **macOS 输入监控 / 辅助功能的区分诊断** | 他们的隐私模块很大，但权限诊断不如我们细（我们有 `keyboardSilent` 这种「授权拿到了但键盘还没通」的状态） |
| **整体缩放**（只改窗口大小，不动 `camera.zoom`） | 见 `CLAUDE.md` §11；`camera.zoom` 会裁掉画面 |
| **桌面配色独立于皮肤** | `desk_cap` / `desk_tray` / `desk_mouse` 是全局的，换毛色不换桌子 |
| **飘音符**（机器在出声就飘音符，跟插没插耳机无关） | 我们的 `float_notes` |
| **独立的 CI workflow** | 他们把 `cargo test` 塞在 release.yml 里；我们有单独的 ci.yml（Linux 跑测试 + Win/macOS 跑 `cargo check`） |

## 四、他们的工程做法里值得学的

1. **rcodesign 直接用 p12 签，不碰钥匙串** —— CI 上没有钥匙串权限弹窗。
   （我们 A1 已经照搬这个思路。）
2. **全局快捷键在键盘流里判组合键，不额外注册系统热键** —— 少一个系统级依赖，
   三个平台行为一致。
3. **发布产物冒烟** —— 他们的 release.yml 会真去挂载 dmg、跑 MCP stdio、
   用 Xvfb 无头跑一遍 Linux 二进制。我们目前只验证「文件在、大小对、sha256 对」，
   还可以再进一步。
4. **Windows 用 SignPath Foundation 的免费代码签名** —— 开源项目能白嫖。
   我们的包没签，所以用户下载会被 SmartScreen 拦，发布说明只能教他绕过去。
5. **手写零依赖**（SHA-256、MCP、HTTP、SSE 都是手写）—— 为了 3 MB 安装包。
   我们体积已经很小了，**不建议学**：用官方 crate 更划算。

## 五、路线图

### A 级 —— 补我们自己的缺口（优先做）

- [x] **A1 · macOS 固定证书签名** —— 2026-12-02 完成
  - `scripts/macos-codesign.sh`（create-cert / sign / requirement / verify / verify-artifact）
  - `release.yml` 改成「出 .app → 签名 → 自己打 dmg → 挂载校验 dmg 里的 app」
  - `docs/macos-signing.md` 写了怎么造证书、怎么设 secret、怎么确认生效
  - **证书已造好并接进仓库的 secret**（`C:\Users\jtar\.littlething-signing\`，
    证书 SHA-1 `737B219BE2064A7919245259798AC14C3B0B8FB7`），**从 v1.0.8 起生效**
  - 用户影响：v1.0.7 → v1.0.8 这一次仍需手动重加一次授权，**之后就不用再加了**
  - ✅ 已在真实 runner 上验证（workflow_dispatch run `46852868001`，四个 job 全绿）：
    签出来的 requirement 是 `identifier "com.workbuddy.littlething.cat" and certificate leaf = H"737b219b…"`
    （**没有 cdhash** → 权限会跨版本保留），dmg 挂载后里面那个 app 也复验通过
- [x] **A2 · 全局快捷键** —— 补缺口 #1。**代码已写完，CI 三平台全绿**
  （run `46864219573`：Linux `cargo test` 26 项全过 —— 其中 11 项是快捷键单测；
  Windows / macOS `cargo check` 通过）。
  新增 `src-tauri/src/hotkey.rs`：规则**只有一份**（解析、规范化、组合键判定都在这），
  规格串写「Ctrl+Alt+S」，可改可禁用（留空）；默认值 `Ctrl+Alt+S` = 打开设置、
  `Ctrl+Alt+H` = 显示/隐藏小猫。
  在 `src-tauri/src/input.rs` 已有的按键状态上加组合键判定
  （Windows 用 `WH_KEYBOARD_LL` 的 vk + 自己跟踪的 Ctrl/Alt/Shift/Meta 状态，
  macOS 用 CGEvent 事件自带的 flags），**不需要新权限**（Windows 完全不需要，
  macOS 复用已经要过的「输入监控」）。
  - 前端**不实现**任何解析规则 —— 设置页把用户写的原话发给后端
    `settings_validate_hotkey` 问一句，拿到后端给的规范串再存。
    两份规则迟早跑偏，跑偏的表现是「设置页说没问题、存进去却不认」。
  - 键盘钩子/ tap 的「要不要装」现在也看快捷键：只设了快捷键、没开键盘浮窗时，
    钩子照样装（不然快捷键永远是死的）。
  - 设置窗口开着且有焦点时**不触发** —— 免得用户在那两个框里敲「Ctrl+Alt+S」时自己把自己弹一遍。
  - 修饰键要**刚好**对上：规格写 `Ctrl+Alt+S`、用户又按了 Shift，就不触发。
  - ⚠️ **目前只支持 Windows 和 macOS** —— Linux 那边的全局键盘流还没做
    （就是下面的 A3）。所以 Linux 用户在设置页会看到「这个平台暂时不支持全局快捷键」。
- [ ] **A3 · Linux 全局键鼠（只做 X11）** —— 补缺口 #2。
  手写 FFI 走 XRecord；Wayland 那半截先不做（要用户改用户组，代价大）。
  做完之后 A2 的快捷键在 Linux 上也一起能用。
- [ ] **A4 · 静默自动更新** —— 用官方 `tauri-plugin-updater`，
  校验用 GitHub Release 的 `digest` 字段。

### B 级 —— 我们的风格能承载的新玩法

- [ ] **B1 · AI 编程伴侣**：小叽看 Claude Code 的状态（干活 / 思考 / 等确认 / 出错 / 完成），
  用我们自己的猫演出来。**先做 Claude Code 一家**（`~/.claude/settings.json` 的 hooks +
  Stdio MCP），别的客户端以后再说。
- [ ] **B2 · 小确幸**：呼噜声、打字音效、音量开关、项圈颜色、名字名牌、
  零食与心情、全屏游戏让位、锁定穿透时按住 Alt 临时拖动、`fps_cap` 省电降帧。
- [ ] **B3 · 密码防偷窥补齐**：macOS `IsSecureEventInputEnabled`、
  Windows UIA `IsPassword`、Linux AT-SPI2 + polkit/pinentry，加上消抖。

### C 级 —— 我们自己的技术债

- [ ] **C1 · 前端迁到 TypeScript + Vite**：
  v1.0.7 把前端整体反压缩成可读源码，说明「无构建工具」这条路已经到头了。
  迁过去能一次拿到：类型检查、自动压缩、真正的模块划分。
- [ ] **C2 · 发布产物冒烟测试**（对齐他们的做法）。
- [ ] **C3 · 多显示器固定**（记住显示器 id，跨屏拖动不再乱跳）。

### 不做（明确写下来，免得以后反复讨论）

- 2D/3D 双引擎、6 款毛绒猫、大肥鱼鲸鱼娘 —— **美术路线，跟我们的风格冲突**
- 键盘配列、MacBook 彩壳、涂装、鱼猫牌 —— 同上
- Win7 离线包、Android、麒麟 V10、loongarch —— 成本高、用户窄
- 手写 MCP / HTTP / SSE / SHA-256 —— 用官方 crate 更划算

## 六、状态

| 事项 | 状态 |
|---|---|
| A1 macOS 固定证书签名 | ✅ 全部完成（脚本 + CI + 证书 + secret），v1.0.8 起生效 |
| A2 全局快捷键 | ✅ 代码已写完，CI 三平台全绿（run `46864219573`）；Linux 暂不支持（等 A3） |
| B1 AI 编程伴侣 | 未开始（想法已定，优先做 Claude Code） |
| 其它 | 见 §5 |
