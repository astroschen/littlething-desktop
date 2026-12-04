// npm test 的跨平台入口。
//
// 先把前端构建出来（frontend/src → frontend/dist）：Rust 那边在**编译期**就把
// frontend/dist 嵌进 exe，目录不存在会直接编不过（tauri-codegen: assets_path 不存在就 panic）。
//
// 然后：
//   Windows：走 build-support\test.bat —— 它会自己探测 Visual Studio，
//            没有就退到 GNU 工具链 + CRT shim（这台机器上没装 VS，
//            直接 cargo test 会链接失败）。
//   macOS / Linux：直接 cargo test。
//
// 用法：npm test（等价于 node build-support/test.mjs）
// ⚠️ 需要 Node 20+（前端构建）和 Rust。

import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const isWindows = process.platform === 'win32';

function run(cmd, args) {
  return new Promise((resolve) => {
    const child = spawn(cmd, args, { stdio: 'inherit', cwd: root, shell: true });
    child.on('error', (err) => {
      console.error('[test] 起不来：', err.message);
      resolve(1);
    });
    child.on('exit', (code, signal) => {
      if (signal) {
        console.error(`[test] 被信号 ${signal} 掐断`);
        resolve(1);
        return;
      }
      resolve(code === null ? 1 : code);
    });
  });
}

const built = await run('npm', ['run', 'build']);
if (built !== 0) {
  console.error('[test] 前端构建失败，Rust 这边编不过（要嵌 frontend/dist）。');
  process.exit(1);
}

const cmd = isWindows ? 'cmd.exe' : 'cargo';
const args = isWindows
  ? ['/c', join(here, 'test.bat')]
  : ['test', '--manifest-path', join(here, '..', 'src-tauri', 'Cargo.toml')];

const child = spawn(cmd, args, { stdio: 'inherit', cwd: root });

child.on('error', (err) => {
  console.error('[test] 起不来：', err.message);
  process.exit(1);
});

child.on('exit', (code, signal) => {
  if (signal) {
    console.error(`[test] 被信号 ${signal} 掐断`);
    process.exit(1);
  }
  process.exit(code === null ? 1 : code);
});
