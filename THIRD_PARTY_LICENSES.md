# 第三方许可清单

小叽（littlething-desktop）使用了以下第三方软件。每项的许可条款都保留在
其源码或分发包中，随本项目一起分发。

## 运行时依赖

| 组件 | 版本 | 许可 | 用途 |
|---|---|---|---|
| [Tauri](https://tauri.app/) | 2.x | MIT OR Apache-2.0 | 桌面应用外壳（WebView2 / WKWebView / WebKitGTK） |
| [three.js](https://threejs.org/) | r162（npm `three@0.162.0`，打进 `frontend/dist/assets/cat-*.js`） | MIT | 3D 渲染 |

## 开发依赖

| 组件 | 许可 | 用途 |
|---|---|---|
| [@tauri-apps/cli](https://www.npmjs.com/package/@tauri-apps/cli) | MIT OR Apache-2.0 | Tauri 的命令行工具（构建 / 打包） |
| [Vite](https://vite.dev/) | MIT | 前端构建（`npm run build`） |
| [TypeScript](https://www.typescriptlang.org/) | Apache-2.0 | 类型检查（`npm run typecheck`） |
| [@types/three](https://www.npmjs.com/package/@types/three) | MIT | three.js 的类型声明 |

## 说明

- three.js r162 由 npm 依赖（`three@0.162.0`）打包进 `frontend/dist/assets/cat-*.js`。
  Vite 的压缩默认会清掉源码里的 `@license` 注释，所以 `frontend/vite.config.ts` 里
  显式把 MIT 许可全文补回那个 chunk（`esbuild.legalComments: 'inline'` + `threeLicense()` 插件），
  分发包里带着它；许可原文见 `node_modules/three/LICENSE`。
- Rust 侧的直接依赖（`tauri`、`tauri-plugin-single-instance`、`serde`、
  `serde_json`、`windows` crate）都是 MIT OR Apache-2.0 许可，随 Cargo 依赖树
  一并分发；`Cargo.lock` 里记录了确切版本。
