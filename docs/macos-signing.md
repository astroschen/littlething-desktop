# macOS 签名与「权限跨版本保留」

> 这份文档讲两件事：为什么 macOS 版升级后经常要重新授权，以及我们怎么把它修掉。

## 一、问题的根子

macOS 的隐私授权（TCC）——「辅助功能」「输入监控」—— **不是记在文件路径上，也不是记在
app 名字上，而是记在这个 app 的 _designated requirement_（指定要求）上**。

不同的签名方式，requirement 长这样：

| 签名方式 | designated requirement | 升级后会怎样 |
|---|---|---|
| ad-hoc（`codesign -s -`，临时签名） | `identifier "…" and cdhash H"…"` | `cdhash` 是**这个二进制的哈希**。发新版 → 二进制变了 → requirement 变了 → **macOS 认为是另一个 app** → 用户必须去「系统设置 → 隐私与安全性 → 输入监控」把旧的小叽**删掉，再重新加一遍** |
| 固定证书（本项目现在用的方式） | `identifier "…" and certificate leaf = H"<证书 SHA-1>"` | 证书不变 → requirement 不变 → **授权自动保留** |

所以「上一版好好的，这一版键盘就不动了」不是 bug，是 **ad-hoc 签名的必然结果**。

自签证书就够了：不需要 Apple 开发者账号，也不需要公证（notarization），
只要**每次发布都用同一张证书**。

## 二、一次性配置（维护者操作）

### 1. 造一张证书

**在仓库外面**的目录跑（私钥不能进仓库）：

```bash
# Linux / macOS
scripts/macos-codesign.sh create-cert ~/littlething-signing

# Windows（Git Bash，openssl 装了就行）
scripts/macos-codesign.sh create-cert "D:/secrets/littlething-signing"
```

会生成：

| 文件 | 用途 |
|---|---|
| `littlething-signing.p12` | 证书 + 私钥（**备份好，别丢**） |
| `littlething-signing.p12.base64` | 塞进 GitHub secret |
| `littlething-signing.password` | p12 的密码（**备份好**） |
| `littlething-signing.crt` | 证书本体，方便查指纹 |

> ⚠️ **这张 p12 就是「权限连续性」的命根子。** 丢了或者换了新的，
> 所有老用户都要重新授权一次。备份到密码管理器或者离线硬盘。

### 2. 接到 GitHub Actions

```bash
gh secret set MACOS_SIGNING_CERT_P12_BASE64 --repo astroschen/littlething-desktop < littlething-signing.p12.base64
gh secret set MACOS_SIGNING_CERT_PASSWORD   --repo astroschen/littlething-desktop < littlething-signing.password
```

### 3. 发一个版本

打 tag → CI 跑 → macOS 那一步会用证书签名。日志里应该出现：

```
用证书 SHA-1 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx 给 .../小叽.app 签名
Designated requirement: identifier "com.workbuddy.littlething.cat" and certificate leaf = H"..."
```

如果看到的是 `cdhash`，说明 **secret 没配或没生效**，这次还是 ad-hoc。

## 三、CI 里发生了什么

`.github/workflows/release.yml` 的 macOS 部分，顺序是**刻意**的：

1. `tauri build --bundles app` —— 只出 `.app`，**不出 dmg**
   （dmg 是 hdiutil 打的，必须在**打包之前**签好名，否则 dmg 里装的是没签好的 app）
2. `scripts/macos-codesign.sh sign` —— 用固定证书签名
   - 走 [rcodesign](https://github.com/indygreg/apple-platform-rs)（apple-codesign），
     **直接用 p12 里的私钥签，不碰 macOS 钥匙串** —— CI 上没有钥匙串权限弹窗
   - designated requirement 由 `csreq` 现场编译：
     `=identifier "<bundle id>" and certificate leaf = H"<证书 SHA-1>"`
3. `hdiutil create` —— 自己打 dmg（app + `/Applications` 软链，和 Tauri 的做法一致）
4. `scripts/macos-codesign.sh verify-artifact` —— **把 dmg 挂载起来**，检查里面那个 app
   确实满足预期的 requirement。**这一步不过，发布就发不出去** —— 防止哪天
   「签名步骤被改坏了但没人发现」，把一份没签好的 app 发给用户。

## 四、现在的状态

- **机制已经就位**（脚本 + CI 改造都在仓库里）。
- **已经在真实 runner 上跑通**（workflow_dispatch run `46852868001`，四个 job 全绿）：
  签出来的 designated requirement 是
  `identifier "com.workbuddy.littlething.cat" and certificate leaf = H"737b219b…"`
  —— **没有 cdhash**，也就是说 macOS 会认成同一个 app，授权能跨版本保留。
  打完的 dmg 会被挂载起来复验一遍，里面那个 app 也满足同一个 requirement，
  校验不过就不发布。
- **证书已配置**（2026-12-02）：仓库的 `MACOS_SIGNING_CERT_P12_BASE64` /
  `MACOS_SIGNING_CERT_PASSWORD` 两个 secret 都已设置，**从 v1.0.8 起就是固定证书签名**。
- 证书和私钥在本机：`C:\Users\jtar\.littlething-signing\`
  （`littlething-signing.p12` = 证书 + 私钥，`littlething-signing.password` = 密码）。
  ⚠️ **这个目录要备份到别处**（密码管理器 / 离线盘）。私钥丢了 = 所有老用户都得重新授权。
- 从 ad-hoc 切到证书签名的**那一次**（v1.0.7 → v1.0.8），所有 macOS 用户仍然要重新授权一次
  —— 因为 requirement 变了（从 cdhash 变成证书叶子）。**这一次是最后一次。**
- v1.0.8 之前的老版本之间互相升级，权限照样要重新授权（那时候还是 ad-hoc）。

## 五、常见问题

**Q：Gatekeeper 还是说「无法验证开发者」？**
A：正常。自签证书没有 Apple 的公证（notarization），Gatekeeper 一定会拦。
用户第一次打开时在「系统设置 → 隐私与安全性」点一次「仍要打开」，
或者终端里 `xattr -cr /Applications/小叽.app`。

**Q：能不能顺便做公证，把 Gatekeeper 也消掉？**
A：公证需要 Apple 开发者账号（每年 99 美元）和一个能被 Apple 认可的
Developer ID 证书，自签证书过不了公证这一关。所以现在不做。

**Q：能不能改成用 Apple 开发者证书（Developer ID）？**
A：可以，而且比自签更好（能公证、能免 Gatekeeper 提示）。但需要付费账号。
要做的话把 `MACOS_SIGNING_CERT_P12_BASE64` 换成 Developer ID 的 p12 就行，
脚本不用改 —— requirement 会自动变成 `certificate leaf = H"<Developer ID 的 SHA-1>"`。

**Q：脚本在 Windows 上能跑吗？**
A：`create-cert` 能（有 openssl 就行）。`sign` / `verify` 只能在 macOS 上跑
（要用 `codesign`、`csreq`、`hdiutil`）。

**Q：`scripts/macos-codesign.sh` 在 Windows 上打开会不会变成 CRLF？**
A：不会。`.gitattributes` 里写了 `*.sh text eol=lf`。
