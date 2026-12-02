#!/usr/bin/env bash
# 给 macOS 版小叽打「稳定的」签名。
#
# ## 为什么需要这个脚本
#
# macOS 的 TCC（隐私授权）把「辅助功能」「输入监控」的授权记在**应用的
# designated requirement** 上，不是记在文件路径上。
#
#   - 用 **ad-hoc 签名**（`codesign -s -`）时，requirement 只能写成
#     `identifier "…" and cdhash H"…"` —— cdhash 是**这个二进制的哈希**。
#     一发新版本，二进制变了 → cdhash 变了 → macOS 认为这是**另一个 app**，
#     用户必须把「输入监控」列表里的小叽**删掉再加一遍**。
#     （这就是「上一版好好的，这一版键盘就不动了」的真正原因。）
#   - 用**固定的一张证书**签名时，requirement 变成
#     `identifier "…" and certificate leaf = H"<证书 SHA-1>"`，
#     证书不变 → requirement 不变 → **升级后授权自动保留**。
#
# 自签证书就够了，不需要 Apple 开发者账号，也不需要公证。
#
# ## 用法
#
#   scripts/macos-codesign.sh create-cert <输出目录>   # 造一张自签证书（只需做一次）
#   scripts/macos-codesign.sh sign <某某.app>            # 给 .app 签名
#   scripts/macos-codesign.sh requirement <某某.app>      # 打印 designated requirement
#   scripts/macos-codesign.sh verify <某某.app> [requirement]
#   scripts/macos-codesign.sh verify-artifact <dmg|tar.gz> <requirement>
#
# ## CI 怎么用
#
#   MACOS_SIGNING_CERT_P12_BASE64  # create-cert 生成的 .p12.base64
#   MACOS_SIGNING_CERT_PASSWORD    # 对应的密码
#
# 两个都没配 → 退回 ad-hoc 签名，发布**照常成功**，但用户升级后要重新授权
# （脚本和 CI 日志都会明确警告）。配了 → 用证书签名，权限跨版本保留。
#
# 派生自 KuroCat（MIT）的同名脚本，见 THIRD_PARTY_LICENSES.md。
set -euo pipefail

CERT_NAME="${MACOS_SIGNING_CERT_NAME:-LittleThing Code Signing}"
SECRET_HINT="检查两个 secret：MACOS_SIGNING_CERT_P12_BASE64 和 MACOS_SIGNING_CERT_PASSWORD 要么都配，要么都不配。"
RCODESIGN_VERSION="0.29.0"
RCODESIGN_URL="https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign/${RCODESIGN_VERSION}/apple-codesign-${RCODESIGN_VERSION}-macos-universal.tar.gz"
RCODESIGN_SHA256="d98372d5524226ccf9dc0eda03d4e4f5826182dabb2fc3f2bd303ed9113a748d"
WORK_DIR=""
MOUNT_POINT=""

usage() {
  cat <<'EOF'
Usage:
  scripts/macos-codesign.sh create-cert <output-dir>
  scripts/macos-codesign.sh sign <app.app>
  scripts/macos-codesign.sh requirement <app.app>
  scripts/macos-codesign.sh verify <app.app> [designated-requirement]
  scripts/macos-codesign.sh verify-artifact <file.dmg|file.app.tar.gz> <designated-requirement>
EOF
  exit "${1:-2}"
}

die() {
  echo "error: $*" >&2
  if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::error::$*"
  fi
  exit 1
}

warn() {
  echo "warning: $*" >&2
  if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::warning::$*"
  fi
}

step_summary() {
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    printf '%s\n' "$*" >> "$GITHUB_STEP_SUMMARY"
  fi
}

cleanup() {
  if [[ -n "$MOUNT_POINT" ]]; then
    hdiutil detach "$MOUNT_POINT" >/dev/null 2>&1 ||
      hdiutil detach -force "$MOUNT_POINT" >/dev/null 2>&1 || true
  fi
  if [[ -n "$WORK_DIR" ]]; then
    rm -rf "$WORK_DIR" 2>/dev/null || true
  fi
}
trap cleanup EXIT

bundle_id() {
  /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist"
}

designated_requirement() {
  codesign -d -r- "$1" 2>&1 | sed -n 's/^#* *designated => //p'
}

print_requirement() {
  local requirement
  requirement="$(designated_requirement "$1")"
  [[ -n "$requirement" ]] || die "$1 没有 designated requirement"
  echo "$requirement"
}

verify_app() {
  local app="$1" requirement="${2:-}"
  codesign --verify --strict --all-architectures --verbose=2 \
    -R "=identifier \"$(bundle_id "$app")\"" "$app" || return 1
  if [[ -n "$requirement" ]]; then
    codesign --verify --strict --all-architectures -R "=$requirement" "$app" || return 1
    echo "$app: 满足预期的 designated requirement"
  fi
}

find_app() {
  find "$1" -maxdepth 1 -name '*.app' -type d -print -quit
}

# base64 解码：不同系统的 base64 参数不一样（GNU 要 --decode，BSD 要 -D），
# openssl 的 base64 在哪儿都有，所以优先用它。
decode_b64() {
  if command -v openssl >/dev/null 2>&1; then
    openssl base64 -d -A
  elif base64 --decode </dev/null >/dev/null 2>&1; then
    base64 --decode
  else
    base64 -D
  fi
}

# rcodesign（apple-platform-rs）能**直接用 PKCS#12 里的私钥签名**，
# 不碰 macOS 的钥匙串 —— CI 上没有钥匙串权限弹窗，比 `security import` 稳得多。
ensure_rcodesign() {
  if command -v rcodesign >/dev/null 2>&1; then
    command -v rcodesign
    return 0
  fi
  local tgz="$WORK_DIR/rcodesign.tar.gz" extract="$WORK_DIR/rcodesign-bin" bin
  mkdir -p "$extract"
  curl -fsSL "$RCODESIGN_URL" -o "$tgz" || return 1
  printf '%s  %s\n' "$RCODESIGN_SHA256" "$tgz" | shasum -a 256 -c - >/dev/null || return 1
  tar -xzf "$tgz" -C "$extract"
  bin="$(find "$extract" -name rcodesign -type f -print -quit)"
  [[ -n "$bin" ]] || return 1
  chmod +x "$bin"
  echo "$bin"
}

sign_with_p12() {
  local app="$1" id="$2" rcodesign_bin cert_info fingerprint
  umask 077
  WORK_DIR="$(cd "$(mktemp -d)" && pwd -P)"

  printf '%s' "$MACOS_SIGNING_CERT_P12_BASE64" | tr -d '[:space:]' |
    decode_b64 > "$WORK_DIR/signing.p12" ||
    die "MACOS_SIGNING_CERT_P12_BASE64 不是合法的 base64。$SECRET_HINT"
  [[ -s "$WORK_DIR/signing.p12" ]] || die "MACOS_SIGNING_CERT_P12_BASE64 是空的。$SECRET_HINT"
  printf '%s' "$MACOS_SIGNING_CERT_PASSWORD" > "$WORK_DIR/signing.password"

  rcodesign_bin="$(ensure_rcodesign)" ||
    die "拿不到 rcodesign（下载或校验失败），没法用 PKCS#12 签名。$SECRET_HINT"
  cert_info="$("$rcodesign_bin" analyze-certificate \
    --p12-file "$WORK_DIR/signing.p12" \
    --p12-password-file "$WORK_DIR/signing.password" 2>&1)" ||
    die "打不开这个 PKCS#12 证书。MACOS_SIGNING_CERT_P12_BASE64 得是 p12 文件的 base64，MACOS_SIGNING_CERT_PASSWORD 得是它的密码。$SECRET_HINT"

  fingerprint="$(printf '%s\n' "$cert_info" |
    awk '/^SHA-1 fingerprint:/ { print tolower($3); exit }')"
  [[ "$fingerprint" =~ ^[0-9a-f]{40}$ ]] ||
    die "取不到证书的 SHA-1 指纹。$SECRET_HINT"

  # designated requirement 只认「标识 + 证书叶子」，不认二进制哈希 ——
  # 这正是升级后授权能保留的原因。
  csreq -r "=identifier \"$id\" and certificate leaf = H\"$fingerprint\"" -b "$WORK_DIR/dr.csreq" ||
    die "csreq 编译 designated requirement 失败"

  echo "用证书 SHA-1 $fingerprint 给 $app 签名（走 rcodesign ${RCODESIGN_VERSION}，不碰钥匙串）"
  "$rcodesign_bin" sign \
    --p12-file "$WORK_DIR/signing.p12" \
    --p12-password-file "$WORK_DIR/signing.password" \
    --code-requirements-file "$WORK_DIR/dr.csreq" \
    --timestamp-url none \
    "$app" "$WORK_DIR/signed.app"
  rm -rf "$app"
  mv "$WORK_DIR/signed.app" "$app"
  # 上面 umask 077 造出来的目录是 700 —— 权限收得太紧的话，
  # 打进 dmg 之后别的用户（或者挂载 dmg 的人）会打不开这个 app。
  # 恢复成常规的「目录 755 / 可执行文件 755」。
  chmod -R u+rwX,go+rX "$app"
}

sign_app() {
  local app="$1" id requirement
  local p12="${MACOS_SIGNING_CERT_P12_BASE64:-}" password="${MACOS_SIGNING_CERT_PASSWORD:-}"
  [[ -d "$app" ]] || die "找不到 app 包：$app"
  id="$(bundle_id "$app")"

  if [[ -n "$p12" || -n "$password" ]]; then
    [[ -n "$p12" && -n "$password" ]] ||
      die "MACOS_SIGNING_CERT_P12_BASE64 和 MACOS_SIGNING_CERT_PASSWORD 必须同时设置。$SECRET_HINT"
    sign_with_p12 "$app" "$id"
  elif [[ -n "${MACOS_SIGNING_IDENTITY:-}" ]]; then
    echo "用 $MACOS_SIGNING_IDENTITY 给 $app 签名"
    codesign --force --sign "$MACOS_SIGNING_IDENTITY" --identifier "$id" --timestamp=none "$app"
  elif verify_app "$app" >/dev/null 2>&1; then
    echo "$app 已经有有效签名，保持原样"
  else
    echo "给 $app 打 ad-hoc 签名"
    codesign --force --sign - --identifier "$id" "$app"
  fi

  verify_app "$app" || die "$app 签名后没通过校验"
  requirement="$(print_requirement "$app")"
  echo "Designated requirement: $requirement"
  if [[ "$requirement" == *cdhash* ]]; then
    warn "这是 ad-hoc 签名，用户每次升级都得重新授予「辅助功能 / 输入监控」。配置 MACOS_SIGNING_CERT_P12_BASE64 和 MACOS_SIGNING_CERT_PASSWORD 才能保住权限。"
    step_summary "macOS 签名：ad-hoc。用户升级后需要重新授予辅助功能 / 输入监控。"
  else
    step_summary "macOS 签名：${requirement}（用户升级后权限保留）"
  fi
}

verify_artifact() {
  local file="$1" requirement="$2" app="" mounted="" attempt
  [[ -f "$file" ]] || die "找不到发布产物：$file"
  [[ -n "$requirement" ]] || die "没给 $file 期望的 designated requirement"
  WORK_DIR="$(mktemp -d)"

  case "$file" in
    *.dmg)
      MOUNT_POINT="$WORK_DIR/mnt"
      mkdir -p "$MOUNT_POINT"
      for attempt in 1 2 3; do
        if hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$MOUNT_POINT" "$file" >/dev/null; then
          mounted=1
          break
        fi
        sleep $((attempt * 3))
      done
      [[ -n "$mounted" ]] || die "挂载不了 $file"
      app="$(find_app "$MOUNT_POINT")"
      ;;
    *.tar.gz | *.tgz)
      tar -xzf "$file" -C "$WORK_DIR"
      app="$(find_app "$WORK_DIR")"
      ;;
    *)
      die "不支持的发布产物：$file"
      ;;
  esac

  [[ -n "$app" ]] || die "$file 里没有 .app 包"
  verify_app "$app" "$requirement" || die "$file 里的 app 不是按预期签名的"
  echo "$file: 校验通过"
}

create_cert() {
  local out="$1" fingerprint
  [[ ! -e "$out/littlething-signing.p12" ]] ||
    die "$out/littlething-signing.p12 已经存在了。**继续用现在这张**：换一张证书，macOS 会当成新 app，用户又得重新授权。"
  command -v openssl >/dev/null || die "需要 openssl"

  umask 077
  mkdir -p "$out"
  # 私钥绝对不能进仓库 —— 检查输出目录是不是落在某个 git 工作区里。
  local probe="$out"
  while [[ ! -e "$probe" ]]; do
    local parent
    parent="$(dirname "$probe")"
    [[ "$parent" != "$probe" ]] || break
    probe="$parent"
  done
  if git -C "$probe" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    die "$out 在 git 工作区里面，私钥不能放在仓库里，换个地方"
  fi

  WORK_DIR="$(mktemp -d)"
  cat > "$WORK_DIR/openssl.cnf" <<EOF
[ req ]
distinguished_name = dn
x509_extensions = codesign
prompt = no
[ dn ]
CN = $CERT_NAME
[ codesign ]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
subjectKeyIdentifier = hash
EOF
  openssl req -new -x509 -newkey rsa:2048 -nodes -days 7300 -sha256 \
    -config "$WORK_DIR/openssl.cnf" \
    -keyout "$WORK_DIR/signing.key" -out "$out/littlething-signing.crt" >/dev/null 2>&1 ||
    die "openssl 造不出证书"

  LITTLETHING_P12_PASSWORD="$(openssl rand -base64 24)"
  export LITTLETHING_P12_PASSWORD
  # 3DES + SHA-1：老一点的 macOS「钥匙串访问」才导得进这个 p12。
  openssl pkcs12 -export -name "$CERT_NAME" \
    -inkey "$WORK_DIR/signing.key" -in "$out/littlething-signing.crt" \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
    -passout env:LITTLETHING_P12_PASSWORD -out "$out/littlething-signing.p12"
  openssl base64 -A -in "$out/littlething-signing.p12" -out "$out/littlething-signing.p12.base64"
  printf '%s' "$LITTLETHING_P12_PASSWORD" > "$out/littlething-signing.password"
  fingerprint="$(openssl x509 -in "$out/littlething-signing.crt" -noout -fingerprint -sha1 |
    cut -d= -f2 | tr -d ':')"

  cat <<EOF
自签代码签名证书已创建，有效期 20 年。
  证书 SHA-1：$fingerprint
  文件：$out/littlething-signing.p12、littlething-signing.p12.base64、littlething-signing.password

把它接到本仓库的 GitHub Actions secrets：
  gh secret set MACOS_SIGNING_CERT_P12_BASE64 < "$out/littlething-signing.p12.base64"
  gh secret set MACOS_SIGNING_CERT_PASSWORD < "$out/littlething-signing.password"

**备份好 p12 和密码，每次发布都用同一张证书。**
换一张证书，macOS 就把小叽当成新 app，用户又得重新授权一次。
EOF
}

case "${1:-}" in
  create-cert) [[ $# -eq 2 ]] || usage; create_cert "$2" ;;
  sign) [[ $# -eq 2 ]] || usage; sign_app "$2" ;;
  requirement) [[ $# -eq 2 ]] || usage; print_requirement "$2" ;;
  verify) [[ $# -ge 2 && $# -le 3 ]] || usage; verify_app "$2" "${3:-}" ;;
  verify-artifact) [[ $# -eq 3 ]] || usage; verify_artifact "$2" "$3" ;;
  -h | --help | help) usage 0 ;;
  *) usage ;;
esac
