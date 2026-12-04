// 把桌面版这四个共享模块打成**经典脚本**（IIFE，工厂函数挂回 window），
// 给网页版仓库用 —— 网页版的 HTML 还是一串 <script src="assets/*.js">，
// 不用改成 <script type="module">。
//
//   npm run build:web                       → 只产出 frontend/dist-web/*.js
//   npm run build:web -- <目标目录>          → 产出后顺手拷进那个目录
//                                              （比如 ../littlething/frontend/assets）
//
// ⚠️ 产物**不压缩**：它们在网页版仓库里就是那四个文件本身，
//    压成一行的话那边就没法读、没法 grep、也没法在 devtools 里下断点。
//    真正的「打包产物」是桌面版的 frontend/dist，那个是压缩的。
//
// cat.js 里带着 three r162（网页版不再单独引 three.min.js）。
import { build } from 'vite';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'frontend');
const out = join(root, 'dist-web');
const target = process.argv[2] ? resolve(process.argv[2]) : null;

const entries = ['cat', 'skins', 'skin-store', 'skin-editor'];

for (const [i, name] of entries.entries()) {
  await build({
    root,
    configFile: false,
    logLevel: 'warn',
    build: {
      outDir: out,
      emptyOutDir: i === 0,
      minify: false,
      sourcemap: false,
      // 跟桌面版那份 vite.config.ts 保持一致。
      target: ['chrome105', 'safari13'],
      lib: {
        entry: join(root, 'web', `${name}.iife.ts`),
        formats: ['iife'],
        // IIFE 格式必须给一个全局名字；真正对外的接口是 wrapper 里挂的 window.createXxx。
        name: 'LittleThing',
        fileName: () => `${name}.js`
      }
    }
  });

  const file = join(out, `${name}.js`);
  let code = readFileSync(file, 'utf8');
  // three.js 是 MIT 许可：带着 three 的那两份（cat / skin-editor）必须保留许可全文。
  // Vite 会把源码里的 `@license` 注释清掉，所以这里显式补。
  if (code.includes('WebGLRenderer')) {
    const license = readFileSync(resolve(root, '..', 'node_modules', 'three', 'LICENSE'), 'utf8').trim();
    const body = license.split('\n').map((line) => ' * ' + line.trimEnd()).join('\n');
    code = '/*!\n * three.js r162（npm: three@0.162.0）以 MIT 许可随本包分发。\n *\n' + body + '\n */\n' + code;
  }
  const banner = [
    '// ⚠️ 自动生成，别手改。',
    '// 来源：小叽桌面版仓库 frontend/src/' + name + '.ts',
    '// 重新生成：在桌面版仓库里跑  npm run build:web -- <本目录>',
    '//',
    ''
  ].join('\n');
  writeFileSync(file, banner + code);
  if (target) {
    mkdirSync(target, { recursive: true });
    copyFileSync(file, join(target, `${name}.js`));
  }
  console.log('built', `${name}.js`);
}
if (target) console.log('copied to', target);
