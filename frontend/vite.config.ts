import { defineConfig, type Plugin } from 'vite';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { readFileSync } from 'node:fs';

// root 必须写在这里：命令行只给 --config 时，Vite 的 root 是**当前工作目录**（仓库根），
// 不写的话五个 HTML 入口全都找不到。
const root = fileURLToPath(new URL('.', import.meta.url));
// 入口也要写成绝对路径：input 是对象时 Vite 原样交给 rollup，
// rollup 会拿相对路径去比**当前工作目录**（仓库根），而不是 root。
const html = (name: string) => resolve(root, name);

// three.js 是 MIT 许可：分发包里必须带着它的版权声明和许可全文。
// Vite 的 esbuild 压缩会把源码里的 `@license` 注释清掉（实测 dist 里一个都不剩），
// 所以在打包阶段显式补回去 —— 只补真正把 three 打进来的那个 chunk（靠 WebGLRenderer 认）。
const THREE_LICENSE = readFileSync(resolve(root, '..', 'node_modules', 'three', 'LICENSE'), 'utf8').trim();
const threeLicense = (): Plugin => ({
  name: 'three-license',
  renderChunk(code) {
    if (!code.includes('WebGLRenderer')) return null;
    const body = THREE_LICENSE.split('\n').map((line) => ` * ${line}`.trimEnd()).join('\n');
    return { code: `/*!\n * three.js r162（npm: three@0.162.0）以 MIT 许可随本包分发。\n *\n${body}\n */\n${code}`, map: null };
  }
});

// 前端构建：五个窗口各一个 HTML 入口，源码在 src/，产物在 dist/。
//
// ⚠️ 产物是**压缩**的（Vite 默认行为），源码保持可读 —— 仓库里放的是 src/，
//   dist/ 不进仓库（.gitignore 的 `dist/` 已经盖住）。
//   改完跑 `npm run build`；`npm run typecheck` 只做类型检查。
//
// three 用 npm 包（package.json 里精确锁在 0.162.0）：
//   r162 是最后一个还带 WebGL1 回退的版本（r163 移除了），
//   macOS 10.13~11 和老 WebView2 要靠它。cat.ts 里关掉了色彩管理和物理光照单位，
//   让画面跟以前自带的 r128 一模一样 —— 细节见 cat.ts 文件头。
export default defineConfig({
  root,
  plugins: [threeLicense()],
  // Vite 自己把 esbuild 的 legalComments 设成 'none' —— 压缩时连 `/*!` / `@license`
  // 注释一起清掉，上面 threeLicense() 补的许可全文也就白补了（实测：插件确实加上了，
  // 压缩完又没了）。这里改回 'inline'，许可声明才能真的留在分发包里。
  esbuild: {
    legalComments: 'inline'
  },
  // root = 本文件所在目录（frontend/），所以脚本里不用写 `cd frontend`。
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    // Tauri 的窗口是 WebView2 / WKWebView / WebKitGTK，按它们各自的下限取交集。
    target: ['chrome105', 'safari13'],
    // 资源一律走文件，别内联成 base64 —— 安装包里的资源要能被按需加载。
    assetsInlineLimit: 0,
    rollupOptions: {
      input: {
        pet: html('pet.html'),
        settings: html('settings.html'),
        'skin-editor': html('skin-editor.html'),
        menu: html('menu.html'),
        index: html('index.html')
      }
    }
  },
  server: {
    port: 1420,
    strictPort: true
  },
  clearScreen: false
});
