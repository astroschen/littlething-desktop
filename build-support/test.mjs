// npm test 的跨平台入口。
//
// Windows：走 build-support\test.bat —— 它会自己探测 Visual Studio，
//          没有就退到 GNU 工具链 + CRT shim（这台机器上没装 VS，
//          直接 cargo test 会链接失败）。
// macOS / Linux：直接 cargo test。
//
// 用法：npm test（等价于 node build-support/test.mjs）

import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const isWindows = process.platform === 'win32';

const cmd = isWindows ? 'cmd.exe' : 'cargo';
const args = isWindows
  ? ['/c', join(here, 'test.bat')]
  : ['test', '--manifest-path', join(here, '..', 'src-tauri', 'Cargo.toml')];

const child = spawn(cmd, args, { stdio: 'inherit', cwd: join(here, '..') });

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
