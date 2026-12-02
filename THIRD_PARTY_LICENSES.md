# 第三方许可清单

小叽（littlething-desktop）使用了以下第三方软件。每项的许可条款都保留在
其源码或分发包中，随本项目一起分发。

## 运行时依赖

| 组件 | 版本 | 许可 | 用途 |
|---|---|---|---|
| [Tauri](https://tauri.app/) | 2.x | MIT OR Apache-2.0 | 桌面应用外壳（WebView2 / WKWebView / WebKitGTK） |
| [three.js](https://threejs.org/) | r138（`frontend/assets/three.min.js`） | MIT | 3D 渲染 |

## 开发依赖

| 组件 | 许可 | 用途 |
|---|---|---|
| [@tauri-apps/cli](https://www.npmjs.com/package/@tauri-apps/cli) | MIT OR Apache-2.0 | Tauri 的命令行工具（构建 / 打包） |

## 派生自其它项目

| 组件 | 许可 | 用途 |
|---|---|---|
| [KuroCat](https://github.com/qianyiai/KuroCat) | MIT | `scripts/macos-codesign.sh`（macOS 固定证书签名脚本）派生自其同名脚本 |

KuroCat 部分：

```
MIT License

Copyright (c) 2026 KuroCat Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 说明

- `frontend/assets/three.min.js` 是 three.js 的官方构建产物，文件头部保留了原始的
  `@license` 注释块（`Copyright 2010-2021 Three.js Authors`，
  `SPDX-License-Identifier: MIT`）。
- Rust 侧的直接依赖（`tauri`、`tauri-plugin-single-instance`、`serde`、
  `serde_json`、`windows` crate）都是 MIT OR Apache-2.0 许可，随 Cargo 依赖树
  一并分发；`Cargo.lock` 里记录了确切版本。
