<div align="center">

<img src="frontend/assets/icons/logo.png" width="120" alt="小叽 logo">

# 小叽 · 桌面版

**一只住在你桌面上的 3D 小贱贱。**

它会跟着你的键盘和鼠标转头，会在没人理它的时候自己睡着，
还会在你敲密码的时候悄悄扭头 —— 装作什么都没看见。

`Windows 10/11` · `macOS 12+` · `Linux（X11）` · `10 款内建皮肤` · `皮肤编辑器` · `双界面风格` · `输密码自动避让` · `AI 编程伴侣`

[功能](#功能) · [快速开始](#快速开始) · [构建](#构建) · [项目结构](#项目结构) · [自定义皮肤](#自定义皮肤) · [常见问题](#常见问题)

</div>

<div align="center">

<img src="promo/01-hero.png" alt="主视觉" width="860">

<img src="promo/02-features.png" alt="功能一览" width="860">

<img src="promo/03-secret.png" alt="保密模式" width="860">

<img src="promo/04-skin-editor.png" alt="皮肤编辑器" width="860">

</div>

## 这是什么

> 轻量级 Windows（Win10/11 & Win7 无效）/ macOS（12+）/ Linux（X11 会话下键鼠跟随可用，Wayland 不支持）
> 透明置顶桌面打字猫咪伴侣（开箱自带 10 款手绘猫咪皮肤：叽吧猫、奶牛猫、橘猫、狸花猫、
> 三花猫、白猫、蓝灰猫、符文猫、元首猫、圣诞猫，支持输密码自动扭头避让防偷窥，
> 并内置完整皮肤编辑器，支持自己动手定制或新增更多猫咪！），
> 用 Claude Code 写代码时，它还会在旁边看着你干活、把状态演出来（AI 编程伴侣，见下文）。
> 基于 Tauri v2（系统原生全局钩子 + 系统 WebView 里的 three.js WebGL 引擎 + HTML5 Canvas）打造。
> 单文件便携低耗，开箱即用。

小叽（LittleThing）是一只 3D 桌面宠物。桌面版是它的 Tauri 封装版本，
把浏览器里那只小猫搬到了你的桌面上：透明无边框、永远置顶、鼠标移上去才可点。

和网页版共用同一套 3D 渲染与皮肤系统，所以你在网页版做的皮肤，
拷一份到桌面版照样能用。

### 支持的平台

| 平台 | 最小版本 | 状态 |
|---|---|---|
| **Windows** | 10 / 11 | ✅ 完整支持（键鼠跟随走 Win32 低层钩子，无需额外授权；支持自动更新） |
| **macOS** | 12+（Apple Silicon） | ⚠️ 可运行，全局跟随需在「系统设置 → 隐私与安全性」里授权（键盘要「输入监控」）；支持自动更新 |
| **Linux** | Debian/Ubuntu（X11 会话） | ⚠️ 只提供 `.deb` 安装包；**X11 会话下全局键鼠跟随可用**（不用授权），**Wayland 不支持**（点窗口、拖猫、桌具在任何桌面环境下都正常）；**不支持自动更新** |

> **Windows 7 不支持。** 键盘钩子走的是 `WH_KEYBOARD_LL`，
> 这套 API 在 Win7 上虽然存在，但 Tauri v2 依赖的 WebView2 运行时在 Win7 上也没有。

> **macOS 授权说明。** macOS 把「读全局键盘」和「读别的 app 的界面」拆成了
> **两个不同的授权**，别混：
> - **「输入监控」** → 监听全局键盘事件（跟的是你按了什么键）
> - **「辅助功能」** → 读别的窗口里的 UI（保密模式用它判断「当前是不是密码框」）
>
> 全局跟随走系统的 CGEventTap，macOS 要求应用获得对应的授权，
> 否则系统**不会报错、也不会把输入告诉它**——表现就是猫的眼睛不动、键盘没反应。
> 设置页会检测并给出跳转按钮，并且**写清楚要开的是哪一个**。
>
> **光标位置不用任何授权。** 猫跟着鼠标转走的是系统光标位置的轮询，
> 不需要授权；只有「鼠标按键让爪子按下去」才需要「辅助功能」。
>
> **Linux 说明。** Linux 版用 **X11 的 XRecord** 录全局键鼠 —— X11 会话下**不用任何授权**，
> 猫的眼睛会跟着外部光标转，键盘上也会显示你按了哪个键，全局快捷键也一起生效。
>
> **Wayland 会话不支持。** Wayland 底下 XRecord 只能听见 X11 客户端（XWayland 那一半）的事件，
> 也就是「在浏览器里按的键听得见，在 Wayland 原生应用里按的听不见」—— 半聋比全聋更坑人，
> 所以我们**没有**做半截的 Wayland 支持，设置页会直接说「当前会话不支持全局跟随」。
> 点窗口、拖猫、桌具在任何 Linux 桌面环境下都正常。

**Tauri 版直接调 CoreGraphics 的 CGEventTap，键盘跟随要的是「输入监控」这一项。**

## 功能

### 🐱 小猫

| | |
|---|---|
| **3D 实时渲染** | WebGL + three.js，程序化生成，无外部模型资源 |
| **键盘 / 鼠标跟随** | 全局钩子捕获输入，小猫会朝你打字的方向转头、跟到鼠标位置（macOS 上光标位置走系统轮询，不需要授权） |
| **自动入睡** | 默认闲置 2 分钟自己睡着，可调；被唤醒时眨眨眼、弹一下 |
| **待机小动作** | 舔爪、左右张望、歪头、抖耳朵，6~14 秒随机一次 |
| **空闲降频** | 活跃 60fps → 空闲 30fps → 深度空闲 15fps，空闲时 rAF 彻底停下让合成器进入低功耗 |
| **多显示器** | 拔掉扩展屏后要手动拉回来：托盘右键 →「窗口回到屏幕内」（设置页里的同一个按钮叫「重置位置」），猫会回到主屏右下角 |

### 🔒 保密模式

你正在输入密码时，小猫会**扭头看向别处**，同时眯起眼睛装作什么都没发生。

实现方式是主进程每 250 毫秒探测一次系统焦点控件是否落在密码框上。
探测在系统层进行，不读任何按键内容 —— 它只知道「现在是不是在输密码」。

演示窗口里那只猫也一样（扭头方向按它自己所在的位置算）。
在设置里关掉「保密模式」的话，两边都不扭头。

为了保证这个功能真正可用，桌宠窗口**绝不允许抢走输入焦点**：
一旦抢走，你在密码框里就一个字都打不进去了。

### 🖱️ 桌面交互

- **鼠标穿透** —— 只有猫、键盘、鼠标和头顶的气泡接鼠标；窗口里其余空白的地方**真正穿透**到下面的程序
- **拖动 / 右键** —— 按住猫拖动可以把它挪到任意位置（位置会被记住），在猫身上点右键弹菜单
- **右键菜单** —— 显示/隐藏小叽、设置…、窗口回到屏幕内、检查更新…、退出
- **托盘常驻** —— 关闭窗口应用不会退出，托盘图标一直都在
- **托盘左键单击** —— 弹出跟小猫右键**一模一样**的菜单（不做显示/隐藏切换）
- **全局快捷键** —— `Ctrl+Alt+S` 打开设置、`Ctrl+Alt+H` 显示/隐藏小叽，可以在设置页改，也可以留空禁用
  - macOS 上快捷键要用到「输入监控」权限（跟全局键盘跟随是同一个开关）
  - Windows 和 Linux（X11 会话）上直接生效；**Wayland 会话不支持**（跟全局跟随一样）
  - 设置窗口开着并且有焦点的时候快捷键不触发 —— 免得你在那两个框里敲「Ctrl+Alt+S」的时候自己把自己弹一遍

### 🎨 双界面风格

设置页、皮肤编辑器、右键菜单、演示窗口，以及桌宠窗口头顶的状态气泡，**共用一套主题变量**，
可以整套切换：

| 风格 | 样子 |
|---|---|
| **液态玻璃**（默认） | 半透明毛玻璃卡片，圆润通透 |
| **卡通涂鸦** | 米黄纸底 + 粗黑描边 + Comic Sans，像手绘本 |

风格会被记住，重启后还在。切换是**零闪烁**的 —— 首帧渲染前就定好了，
不会先闪一下玻璃色再变涂鸦。

### 🎨 自定义皮肤

一套完整的皮肤编辑器，配实时 3D 预览（见 [自定义皮肤](#自定义皮肤)）。

### ⚙️ 设置

界面语言 · 界面风格 · 毛色/皮肤 · 自定义皮肤 · 演示窗口 · 显示键盘 · 显示鼠标 ·
左手鼠标布局 · 演示模式（自动打字）· 全局键盘跟随 · 全局鼠标跟随 ·
**允许鼠标躁动**（+ 躁动强度）· 入睡等待 · **整体缩放** · 不透明度 · 永远置顶 ·
开机自动启动 · 允许拖动 · 保密模式 · **耳机监听** · **播放时飘音符** · 诊断日志 ·
**检查更新** · **AI 编程伴侣**（装 / 卸载 hook、看当前状态）

> **「允许鼠标躁动」** —— 让光标尾巴自己晃一点。
> 只有**鼠标在动的时候**才躁动，鼠标一停就安静下来。
> 强度可调，默认关闭。

> **「整体缩放」** —— 猫、键盘、鼠标、桌子**一起**放大缩小，
> 不是只缩猫。窗口本身也按同一个倍数变大，所以画面构图一点不变，
> 只是整个桌宠在屏幕上占的地方变大了。

> **「播放时飘音符」** —— 机器在出声（放音乐 / 看视频 / 网页有声音），
> 小猫周围就飘音符，**没插耳机也飘**。
> 戴不戴耳机是另一件事，由「耳机监听」决定：插着耳机听歌时飘的是歌词
> （macOS 能读到正在放什么歌），没插耳机就只是音符，不戴耳机。

### ⬆️ 自动更新

设置页最下面有一组「更新」，点「检查更新」就能看有没有新版本；
托盘菜单里也有「检查更新…」。

- **Windows / macOS** —— 有新版本可以直接在应用里下载安装。
  下载包会用**签名校验**过，签名对不上就不装 —— 别人改过的包装不进来。
- **Linux** —— 暂时没有自动更新。我们发的是 `.deb`，装到系统目录要管理员权限，
  自动装会失败，所以老老实实让你去发布页手动下载。
- **Windows 便携版**（单个 exe 的绿色版）**也不能自动更新** ——
  自动更新只认「安装包」那种形式，便携版请自己换文件。
- **不会开机偷偷联网** —— 只有你点了「检查更新」才会去问服务器。
- macOS 上装完会自己重新打开小叽；
  Windows 上装完由安装程序负责重新拉起。

### 🤖 AI 编程伴侣

用 Claude Code 写代码的时候，小叽会**在旁边看着你干活**，并把状态演出来：

| 你在干嘛 | 猫的反应 | 头顶气泡 |
|---|---|---|
| 干活中 | **真的在敲键帽**（键帽会亮、会沉下去），敲的节奏跟着工具变 | 💻 写代码中… / 运行命令中… / 查资料中… / 阅读代码中… 等 |
| 思考中 | 尾巴慢摇，脑袋旁边冒一串漫画气泡：三个由小变大的圆点，最后是一朵云 | 🧠 思考中… |
| 等你确认 | 抬起头看你（等你点头） | ⏳ 等你确认… |
| 出错了 | 炸毛、抖一下 | ❌ 出错了 · 工具名 |
| 干完了 | 摇尾巴、开心 | ✅ 干完了！ |

做法是在 Claude Code 的 `~/.claude/settings.json` 里**追加** 9 个事件的 hook 命令
（`小叽 --agent-hook`），让 Claude Code 在开工、调用工具、等你确认、出错、收工时通知小叽一声。

- **你动手的时候它让位** —— 你一碰鼠标或键盘，猫立刻停下来；停手约 2.4 秒后才接着演。
  状态气泡一直在。
- **多个会话同时在跑会叠起来显示**（最多三行，更多时折叠成「还有 N 个会话在跑」）；
  结束的会话会自动清掉，不会一直卡在「思考中」。
- **它看得到**：哪个事件、哪个工具名、哪个会话。
  **它看不到**：你的对话内容、命令的输出、文件的内容、`transcript` —— 这些连解析都不解析。
- **状态只在本机传** —— hook 把事件从本机 socket 送给正在运行的小叽，不联网。
- **不会覆盖你已有的 hook** —— 装之前先把 `settings.json` 备份成 `settings.json.littlething.bak`；
  只往里追加，卸载时也只删自己那几条，别人配的 hook 一根汗毛都不动。
- **装一次就行** —— 设置页 →「🤖 AI 编程伴侣」→「安装 hook」
  （装好以后同一个按钮变成「卸载 hook」）。
  装完**重启一下 Claude Code**（或新开一个会话）才会生效。
- **hook 绝不添乱** —— 任何一步失败都悄悄退出，不弹窗、不报错、不阻塞 Claude Code。
  小叽没开着的时候，hook 就是白跑一趟。
- 暂时只认 **Claude Code**（别的客户端以后再说），也**还没有 MCP server**
  （hook 已经够用了）。

## 快速开始

### 环境要求

- **Rust ≥ 1.86**（`src-tauri/Cargo.toml` 里的 `rust-version`）+ **Node.js ≥ 20.19**
  （Vite 7 的要求；前端构建和 `@tauri-apps/cli` 这个命令行工具都用它）
- **Windows 10+ / macOS 12+ / Linux(Debian/Ubuntu)** —— 三个平台都能装能用；
  全局键鼠跟随 Windows 和 Linux（X11 会话）开箱即用，
  macOS 需要系统授权（键盘跟随要「输入监控」），Wayland 会话暂不支持

> 各平台的完整支持情况见上方[「支持的平台」](#支持的平台)。

### 安装与启动

```bash
git clone <this-repo>
cd littlething-desktop

# 装 Tauri 的命令行工具（只需要装一次）
npm install -g @tauri-apps/cli@^2

# 装前端依赖（只需要装一次）
npm ci

# 开发模式运行（Vite 热更新 + Tauri 窗口）
npm run tauri:dev
```

### 直接用打包好的版本

从 [Releases](https://github.com/astroschen/littlething-desktop/releases) 下载。
**这个 Release 页现在只发 Tauri 版**（WebView2 / WKWebView / WebKitGTK），
Electron 版（v1）的最后一条是 v1.0.4，之后不再更新。

**Windows**（x64）

- `LittleThing-Tauri-Setup-x.x.x-x64.exe` —— 安装版，带开机自启和开始菜单
- `LittleThing-Tauri-Portable-x.x.x-x64.exe` —— 便携版，**单个 exe**，双击即用、绿色无残留

> Windows 为什么有两个包：安装版是 MSVC 编译的，exe 依赖系统的
> VC++ 运行时（安装包会自己带上并安装它，所以双击就能用）；
> 便携版是 GNU 编译的，CRT 和 WebView2 加载器全部静态链进去，
> **一个文件就是全部**，拷到哪都能跑，代价是体积略大一点点。

**macOS**（Apple Silicon / arm64）

- `LittleThing-Tauri-x.x.x-arm64.dmg` —— 拖进「应用程序」即可

**Linux**（x64）

- `LittleThing-Tauri-x.x.x-x64.deb` —— Debian / Ubuntu 安装包

> 名字里的 `-Tauri-` 是历史包袱：以前同一条 Release 上同时摆着 Electron 和 Tauri
> 两套外壳的包（用户拿到手的是完全不同的两个程序，混了没法用），靠这个中缀区分。
> 现在只剩 Tauri 了，中缀保留着，是为了跟同一条 Release 里 v1.0.4 及更早的
> Electron 附件一眼分得开。
>
> 下载文件名用的是英文 `LittleThing` 而不是「小叽」：GitHub 的 Release 附件名
> 会把非 ASCII 字符和空格剥掉，中文名上传后会被改成 `Setup.x.x.x.exe` 这种
> 莫名其妙的字符串。构建配置里的 `artifactName` 已经固定成英文名，产物名和
> 上传后的名字保持一致。

> **macOS 发布的是 Apple Silicon 版（arm64）。** Tauri 版的全局输入钩子是
> 纯 Rust 直接调 CoreGraphics 的 CGEventTap，没有「只提供 arm64 预编译产物」
> 这种限制，Intel Mac 上同样能编译能跑 —— 只是 CI 目前只打了 arm64 的包。

> **macOS 首次打开需要手动放行。** 应用没有 Apple 开发者签名，
> Gatekeeper 会拦下来。右键点图标选「打开」，或者终端里执行：
> ```bash
> xattr -cr /Applications/小叽.app
> ```

## 构建

仓库里只有一套外壳：Tauri v2。构建需要 [Rust](https://rustup.rs/)（≥ 1.86）、
Node.js（≥ 20.19）和 Tauri 的命令行工具：

```bash
npm install -g @tauri-apps/cli@^2    # 只需要装一次
```

```bash
npm ci                # 装前端依赖（three / vite / typescript）
npm run typecheck     # 前端类型检查
npm run build         # 前端构建：frontend/src → frontend/dist（压缩；Rust 编译期把它嵌进 exe）
npm run build:web -- <网页版仓库的 frontend/assets>   # 生成网页版用的共享包（frontend/dist-web/）
npm run build:win     # Windows：NSIS 安装包（没有 Visual Studio 时自动退成单文件 exe）
npm run build:mac     # macOS：dmg
npm run build:linux   # Linux：deb
npm test              # Rust 单元测试（配置护栏）
npm run smoke -- --bin <编好的可执行文件>   # 冒烟测试：真跑十几秒，确认第一帧画出来了
```

> ⚠️ `frontend/dist` 是 Rust **编译期**要嵌的东西 —— 任何 `cargo build / check / test`
> 之前都得先 `npm run build`（`build-windows-gnu.bat`、`test.mjs` 和 CI 都会自己先做这一步）。

产物落在 `src-tauri/target/release/bundle/`。

> `build:win` 走的是 `build-support/build-tauri.bat`。它干两件事：
> **①** 把 cargo 放上 PATH —— 有些机器的 `%USERPROFILE%\.cargo\bin` 不在 PATH 里，
> `tauri build` 会直接报 `failed to run 'cargo metadata' ... program not found`；
> **②** 看有没有 Visual Studio：有就出 NSIS 安装包，
> 没有就退到 `build-windows-gnu.bat`（MinGW 那条，出**单个 exe**，不需要 VS）。
> 两条路的产物不一样，脚本每次都会说是走的哪条。

> macOS 的 dmg 只能在 macOS 上打，Linux 的 deb 需要 Linux 环境，
> 所以跨平台发布走 CI（`.github/workflows/release.yml`）：
> 打 `v*` tag → 三个平台各跑一个 job → 产物自动汇总到同一条 Release。

### Tauri 版（v2，正式发布走的就是它）

Tauri 版的安装包只有几 MB，内存占用也低一个量级。

```bash
npm run tauri:build    # Windows：单个 exe（GNU 工具链，不需要 Visual Studio）
```

`npm run tauri:build` 走的是 `build-support/build-windows-gnu.bat`，它用
MinGW-w64 + `rust-lld` 链接，因此**本机没装 Visual Studio 也能打**。
代价是要手工绕两个 Windows 特有的坑（脚本里都写了注释）：
WebView2 的加载器要换成静态版本、以及补几个 MinGW 不导出的 MSVC CRT 符号。

`npm run build:win` 走的是 `build-support/build-tauri.bat`：
它自己把 cargo 放上 PATH（有些机器的 `.cargo\bin` 不在 PATH 里，
`tauri build` 会直接报 `program not found`），然后看有没有 Visual Studio ——
有就出 NSIS 安装包，没有就自动退回上面那条 GNU 路。

有 Visual Studio 的话，直接用官方的路子更省事：

```bash
cargo install tauri-cli --version "^2"
tauri build              # Windows / macOS / Linux 都能出正式安装包
```

CI 里走的就是后者（`.github/workflows/release.yml` 的 `build-tauri` job）：
Windows 用 runner 自带的 MSVC 工具链，macOS 出 dmg，Linux 出 deb。

> 两套外壳的产物**名字不同**（Tauri 侧带 `-Tauri-` 中缀）：以前同一条 Release 上
> 两套包并存，不加中缀会互相覆盖。现在只发 Tauri 了，中缀留着是为了跟历史上
> v1.0.4 及更早的 Electron 附件区分开。

Windows 这边 CI **发两个包**：安装包（MSVC）和便携版（GNU）。
Rust 的 MSVC 目标默认动态链接 CRT，裸 exe 需要 `vcruntime140.dll`，
干净的机器上没有 —— 所以 MSVC 那条路只发 NSIS 安装包（它自带 VC++ Redistributable）。
便携版走 GNU 那条路（CRT 和 WebView2 加载器全部静态链进去），
出来就是**单个 exe**，拷到哪都能跑。

macOS 这边有个 `src-tauri/Entitlements.plist`：Tauri 默认开着 hardened runtime，
而 WKWebView 要跑 JIT，必须有 `com.apple.security.cs.allow-jit` 这两个权限，
否则网页脚本跑不起来。

## 项目结构

```
littlething-desktop/
├── frontend/             # ⭐ 前端源码的唯一一份（TypeScript + Vite）
│   ├── pet.html          # 桌宠窗口：透明背景、穿透、拖动、右键菜单
│   ├── settings.html     # 设置窗口
│   ├── skin-editor.html  # 皮肤编辑器窗口
│   ├── menu.html         # 自绘右键菜单窗口（托盘和小猫共用）
│   ├── index.html        # 演示窗口
│   ├── vite.config.ts / tsconfig.json
│   │
│   ├── src/              # ⭐ 源码全在这（五个窗口各一个入口）
│   │   ├── cat.ts / skins.ts / skin-store.ts / skin-editor.ts  # 渲染与皮肤（与网页版同源）
│   │   ├── agent-bubble.ts   # AI 编程伴侣的气泡
│   │   ├── pet.ts / settings.ts / editor.ts / menu.ts / app.ts # 五个窗口各自的接线
│   │   └── bridge.d.ts       # 主进程注入的 window.petAPI / settingsAPI… 的类型
│   │
│   ├── web/              # 网页版共享包的入口（npm run build:web → frontend/dist-web/）
│   ├── dist/             # 构建产物（压缩，不进仓库；Rust 在编译期把它嵌进 exe）
│   ├── dist-web/         # 网页版共享包产物（不压缩；拷进网页版仓库的 frontend/assets/）
│   │
│   └── assets/
│       ├── icons/             # 应用 / 托盘图标
│       │
│       ├── ui-theme-vars.css  # ⭐ 共享主题变量层（两套风格 + 跨风格语义别名）
│       ├── agent-bubble-core.css    # 桌宠窗口气泡结构层
│       ├── agent-bubble-themes.css  # 桌宠窗口气泡主题层
│       ├── skin-editor.css    # 编辑器结构层
│       ├── editor-themes.css  # 编辑器主题层
│       ├── settings-core.css  # 设置窗口结构层
│       ├── settings-themes.css# 设置窗口主题层
│       ├── menu-core.css      # 右键菜单结构层
│       ├── menu-themes.css    # 右键菜单主题层
│       ├── demo-core.css      # 演示窗口结构层
│       └── demo-themes.css    # 演示窗口主题层
│
├── src-tauri/            # Tauri v2 后端（Rust）：窗口、托盘、IPC、配置、输入钩子
│   ├── src/*.rs          # 宿主层（config.rs 配置 / sanitize.rs 配置护栏 / input.rs + input_linux.rs 键鼠 /
│   │                     #         hotkey.rs 快捷键 / agent.rs AI 伴侣 / updater.rs 自动更新 /
│   │                     #         secret.rs 保密模式 / audio.rs 音频 …）
│   ├── tauri_bridge.js   # 给前端用的宿主 API
│   ├── Entitlements.plist# macOS：WKWebView 要 JIT，必须带这两个权限
│   └── capabilities/      # 权限声明
├── build-support/        # Windows 打包脚本（GNU 工具链）+ 测试入口（test.mjs）+ 冒烟测试（smoke.mjs）
├── scripts/              # macos-codesign.sh：macOS 固定证书签名
│
├── CHANGELOG.md          # 更新记录（发布流水线会把当前版本那节写进 latest.json）
├── CLAUDE.md             # 给 AI 协作者看的项目约定（坑都在里面）
├── promo/                 # 宣传图（README 里展示的那几张）
```

### 架构上的几个要点

**1. 前端是 TypeScript + Vite，产物压缩；网页版靠共享包同步。**
源码在 `frontend/src/`：`npm run typecheck` 做类型检查，`npm run build` 产出压缩的 `frontend/dist/`
（不进仓库，Rust 在编译期把它嵌进 exe）。
渲染与皮肤那四个模块（`cat.ts` / `skins.ts` / `skin-store.ts` / `skin-editor.ts`）与网页版**同源**：
网页版仓库里那四个 `frontend/assets/*.js` 是 `npm run build:web -- <网页版目录>` 生成的经典脚本
（未压缩，头部带「自动生成」横幅，别手改）。
差异只在宿主层：网页版用 localStorage，桌面版用磁盘文件。
存储层把读写函数当参数接收，所以格式和簿记只有一处实现。

**2. 每处界面都是「结构层 + 主题层」两层。**
`*-core.css` 管布局，`*-themes.css` 管配色。
颜色全部来自共享的 `frontend/assets/ui-theme-vars.css` —— 五处界面（设置 / 编辑器 / 菜单 / 演示 / 桌宠窗口的气泡）
只认语义别名（`--ui-text`、`--ui-panel`、`--ui-accent`…），
不直接引用具体色值。加第三套风格只需要再加一个 `*-themes.css`。

**3. 右键菜单是自绘的，不是系统菜单。**
Windows 上的原生菜单由系统绘制，CSS 够不着它 —— 想让它跟设置页一样有玻璃/涂鸦风
是做不到的。所以托盘和小猫的右键**共用同一扇自绘窗口**，
菜单项表也只有一份（`contextMenuItems()`），两处天然一致。

**4. 皮肤是三层纹理。**
`base`（纯色底）/ `pattern`（内建花纹）/ `stroke`（用户画笔）。
改毛色只重画 `base` + 重画 `pattern`，**永远不碰 `stroke` 层** ——
这就是「画完再改色不丢笔迹」「换底子不丢笔迹」的机制根源。

**5. 鼠标穿透由两边配合：渲染进程认形状，主进程扳开关。**
窗口一旦开启穿透就收不到自己的 `mousemove`，渲染进程无法自救；
而主进程看不见渲染进程画了什么。分工是：主进程 60Hz 轮询光标，
光标在窗内时把位置推给渲染进程（`pet:cursor`）；渲染进程拿真轮廓做命中测试
（猫、键盘、鼠标、气泡）后回一句「在不在东西上」（`pet_hit`）；
主进程据此开关窗口的穿透标志，并留 150ms 的宽限，免得光标在轮廓边缘时闪烁。
另有 16ms 一轮的轮询兜底 —— 即使全局钩子失败，鼠标也一定移得进猫身上。

**6. 全局输入钩子跑在主进程内。**
直接调 Win32 的 `WH_KEYBOARD_LL` / `WH_MOUSE_LL`，事件直达主进程，
不多开子进程、不多一层解析。

**7. 菜单弹不出来是有兜底的，不是「点了没反应」。**
自绘菜单依赖 `ready-to-show`（一次性事件，要求合成器真的产出一帧）。
电脑睡眠 / 锁屏之后渲染进程可能卡住，这个事件就永远不来 ——
所以除了它还有三条兜底：超时 1.2 秒直接显示、加载失败重建窗口（最多 2 次）、
重试用尽退到系统原生菜单。唤醒 / 解锁时还会顺手重建托盘图标。
换句话说：**最差也有个能用的菜单，而不是右键彻底没反应。**

**8. AI 编程伴侣的状态走本机 socket，不走网络。**
`--agent-hook` 模式的小叽进程只干一件事：把 Claude Code 喂给 stdin 的事件
经 `127.0.0.1` 的随机端口送给正在运行的小叽（端口和令牌写在应用数据目录的
`agent-ipc.json` 里），然后安静退出。这个模式在建窗口、抢单实例锁**之前**就判掉了，
所以它不会弹窗、不会抢焦点；任何一步失败都 exit 0，stderr 一个字都不写。

## 自定义皮肤

设置窗口 →「自定义皮肤」→「✎ 编辑皮肤…」。
打开编辑器时会自动以**当前穿着的那件**皮肤作为起点。

### 编辑器能做什么

- **基础皮肤** —— 选一件现成的皮肤当底子（10 件内建 + 你自己的），
  它的花纹会带进来，你再在上面改
- **配色** —— 毛色、斑块、描边、条纹、眼睛、耳内、尾巴，七项独立可调
- **体型** —— 19 个滑块，分 7 组（整体 / 头部 / 耳朵 / 眼睛 / 身体 / 腿脚 / 尾巴），
  从头的大小、耳朵尺寸、眼睛间距到身体宽高、腿的粗细、脚的大小、尾巴粗细，
  可一键「全部恢复默认」
- **花纹（涂绘）** —— 直接在纹理上绘制，
  可切换身体 / 头部 / 四条腿 / 尾巴等槽位分别作画，
  提供画笔、填充、擦除三种工具

> 花纹**类型**（虎斑 / 三花 / 符文 / 燕尾等）由「基础皮肤」决定 ——
> 换底子会把那件皮肤的花纹一起带进来，你再在上面手绘修改。

### 画画时的一些细节

- **笔刷大小看得见** —— 鼠标处会画一个圈，**圈多大就是这一笔画多大**。
  滑杆上的数字是「纹理像素」，屏幕上看到的是「实际像素」，两者差着一个倍数 ——
  有这个圈才对得上。
- **预览猫能拖着转** —— 按住左键左右拖，猫就跟着转（绕 Y 轴），
  从各个方位检查自己画的花纹对不对。松手停在那个角度。
  「转一圈」按钮则让它自动转一整圈。
- **窗口高度会跟着缩放** —— 拖大编辑器，预览区跟着撑满；
  拖小，内容不会被撑破，窗口能装下多少是多少。

### 换底子时保留什么

| | 保留 | 替换 |
|---|:---:|:---:|
| 你的画笔笔迹 | ✅ | |
| 体型 | ✅ | |
| 正在编辑这件皮肤的 id | ✅ | |
| 底色 + 花纹 | | ✅ |
| 你手打的颜色 | | ❌ |

手打的颜色属于旧底子的调色板，混两套调色板会得到哪件都不像的结果，
所以换底子时会被舍去。

### 皮肤存哪儿

| | 桌面版 | 网页版 |
|---|---|---|
| 位置 | `%APPDATA%\com.littlething.cat\custom-skins.json` | localStorage `littlething.skins` |

桌面版那格是 Windows 的写法：macOS 在 `~/Library/Application Support/` 下、
Linux 在 `~/.local/share/` 下，后面的目录名一样。

> 目录名在 v1.0.9 之后换过。
> 第一次启动新版本时，设置和自定义皮肤会**自动从旧目录搬过来** ——
> 先找换名之前的那个目录，再找更早的 Electron 版目录
> `%APPDATA%\littlething-cat-desktop\`。旧目录本身留在原地，可以自己删。

**两边格式完全一样**（`{ version: 1, skins: [...] }`），
所以网页版做的皮肤拷到桌面版就能用，反之亦然。

### 内建皮肤

叽吧猫 · 奶牛猫 · 橘猫 · 狸花猫 · 三花猫 · 白猫 · 蓝灰猫 · 符文猫 · 元首猫 · 圣诞猫

## 常见问题

<details>
<summary><b>鼠标移到猫身上点不动</b></summary>

这是穿透逻辑在起作用 —— 只有猫、键盘、鼠标和头顶的气泡接鼠标，其余空白处都穿透到底下的窗口。
如果鼠标**确实在**猫身上却点不到，试试关掉设置里的「全局鼠标跟随」再开一次；
另外确认「允许拖动猫咪」没有被误关。

托盘菜单里的「窗口回到屏幕内」可以把跑到屏幕外的猫拉回来。
</details>

<details>
<summary><b>小猫一直停在「思考中」</b></summary>

状态是按 Claude Code 的会话记的，正常情况下「干完了」几秒后就会回落。
如果会话被强杀、或者小叽没收到收工事件，猫会停在上一个状态上 ——
小叽会自己收拾：会话所属的进程（`claude` / `node` 等）不在了就清掉，
30 分钟没有任何事件也清掉。

想看它到底收到了什么：打开设置里的「诊断日志」，每次状态变化都有一行
`agent: {事件名} [{会话前 8 位}] -> {状态} pid={进程号}`。
</details>

<details>
<summary><b>在 Windows 托盘设置里拨了开关，小叽的图标却没变化</b></summary>

Windows 的「任务栏设置 → 其他系统托盘图标」里，每个应用有个独立的显示开关。
系统把这个开关记在注册表 `HKCU\Control Panel\NotifyIconSettings` 下。

关键在于：**系统只在图标被「添加」（`NIM_ADD`）的那一刻读这个开关**，
之后再调 `setImage()` 之类的只是改内容，**不会重新走一遍可见性判定**。

所以小叽会在两种情况下重新注册托盘图标：

- 设置窗口或皮肤编辑器**获得焦点**时（你改完开关点回程序的那一刻）
- **每 5 秒轮询一次注册表**，发现开关变了就重建

通常改完开关几秒内就会生效，不用重启程序。
</details>

<details>
<summary><b>右键小猫或托盘图标，右键菜单弹不出来</b></summary>

现在这个情况**有兜底**：菜单除了走常规的 `ready-to-show`，
还挂着三条备用路径 —— 超时 1.2 秒直接显示、加载失败重建窗口（最多 2 次）、
重建还不行就退到系统原生菜单。所以最差也能弹出一个能用的菜单。

如果连原生菜单都没出现：

- 先试试**鼠标左键点托盘图标**（现在左键弹的是同一扇菜单）
- 确认托盘图标本身还在（Windows 可能把它收进了「隐藏图标」区域）
- 电脑**睡眠 / 锁屏之后**如果菜单失灵，动一下鼠标唤醒屏幕再试 ——
  唤醒时程序会主动重建菜单窗口和托盘图标

诊断日志在 `%TEMP%\littlething-pet-debug.log`，
右键时会有 `tray right-click` / `contextmenu at` / `context menu ...` 这些记录，
能直接看出事件走到哪一步了。
</details>

<details>
<summary><b>全局键盘/鼠标跟随没反应</b></summary>

先打开设置页 —— 它会直接告诉你当前是什么情况：

- **「macOS 需要……授权」** → 点下面的按钮打开系统设置，
  按提示里写的那一项打开（键盘跟随是「隐私与安全性 → **输入监控**」，
  保密模式是「隐私与安全性 → **辅助功能**」）。
  小叽会自动重装监听；万一键盘还是没反应，**退出小叽再打开一次**。
  没有这个授权，系统不会把你在别的软件里的输入告诉小叽，而且不会报错。
- **「授权拿到了，但键盘还没通」** → 授权没问题，是监听器没重建。
  **退出小叽再打开一次**就好了。
- ✅ **从 v1.0.8 起，升级之后不用再重新授权了。**
  小叽现在用**同一张固定的证书**签名，macOS 认的是「证书 + 应用标识」，
  而不是「这个二进制的哈希」—— 所以升级之后，「输入监控」「辅助功能」的授权
  会**自动保留**。
  - ⚠️ 只有**从 v1.0.7 升到 v1.0.8 这一回**要手动重加一次：
    之前是临时签名（ad-hoc），现在是证书签名，macOS 认的是两回事。
    升上去之后把「输入监控」里的小叽**删掉、再加一遍**，
    **以后每次升级就不用再动了**。
  - 维护细节见 `scripts/macos-codesign.sh` 和 `.github/workflows/release.yml` 里的
    `Sign the macOS app and build the dmg` 一步。
- **「当前会话不支持全局跟随」** → 你是 Linux 用户，而且用的是 **Wayland**。
  Wayland 底下我们拿不到完整的全局输入（XRecord 只听得见 X11 客户端那半边），
  所以干脆不做半截的，直接跟你说清楚。
  切回 **X11 会话**（登录界面右下角那个齿轮里能选）就正常了。
  （不影响的部分：猫依然能点、能拖动猫咪，桌具、设置、飘音符都正常。）
- **「全局跟随启动失败」** → 系统级输入监听没装上，
  打开「启用诊断日志」看详情。

Windows 上一般不会出现这个问题 —— 打开「启用诊断日志」，
日志写在系统临时目录的 `littlething-pet-debug.log`；
macOS 上还会固定写一份到 `~/Library/Logs/LittleThing/littlething-pet-debug.log`，
里面会记录钩子的启动结果。
</details>

<details>
<summary><b>保密模式下猫一直扭头</b></summary>

探测器问的是「系统焦点控件是不是密码框」。
某些第三方密码管理器用的是自绘控件而不是标准密码框，系统层面识别不出来。

可以在设置里关掉「保密模式（输密码时扭头不看）」。
</details>

<details>
<summary><b>改了设置但猫没反应</b></summary>

托盘里「窗口回到屏幕内」可以解决窗口跑出屏幕范围的情况。
另外设置窗口保存后会自动关闭，重新打开即可看到最新状态。
</details>


## 许可

本项目基于 MIT License 发布 —— 详见 [LICENSE](LICENSE)。

第三方组件的许可信息见 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。
