#!/usr/bin/env node
// 把编好的小叽真的拉起来十几秒，确认它「起来了」，而不只是「编过了」。
// 发布流水线里的运行时冒烟测试（C2），本地也能跑：
//
//   node build-support/smoke.mjs --bin <可执行文件> [--seconds 20]
//
// 三条全过才算过：
//   1. 进程在超时之前没有自己退出（崩了 / panic 了 = 失败）；
//   2. 调试日志里有 `smoke: ready` —— 前端把第一帧画出来了，说明 WebGL 上下文建成功、
//      着色器编译通过、three.js 跑完了一帧；
//   3. 日志里没有 `smoke: error` —— 渲染器起不来 / 抛异常 / 着色器编译失败都会报这个。
//
// 实现要点：
//   * 给子进程一个**全新的临时目录**（TMPDIR / TMP / TEMP）。小叽的调试日志
//     `littlething-pet-debug.log` 就写在系统临时目录里，这样每次跑都是干净的一份，
//     不会把上一次的残留当成本次的成功。
//   * 超时后主动结束进程。Windows 上用 `taskkill /T`，连 WebView2 的子进程一起清掉。
//   * Linux 上没有显示器，由流水线用 `xvfb-run -a` 包着这条命令跑
//     （脚本自己不需要知道有没有 X）。
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
const bin = opt('bin', '');
const seconds = Number(opt('seconds', '20'));
if (!bin || !existsSync(bin)) {
  console.error(`用法：node build-support/smoke.mjs --bin <存在的可执行文件> [--seconds 20]`);
  console.error(bin ? `找不到：${resolve(bin)}` : '没有给 --bin');
  process.exit(2);
}

const tmp = mkdtempSync(join(tmpdir(), 'lt-smoke-'));
const logFile = join(tmp, 'littlething-pet-debug.log');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const readLog = () => (existsSync(logFile) ? readFileSync(logFile, 'utf8') : '');

let out = '';
let err = '';
const child = spawn(resolve(bin), [], {
  env: { ...process.env, TMPDIR: tmp, TMP: tmp, TEMP: tmp },
  stdio: ['ignore', 'pipe', 'pipe']
});
// 留个上限：真出问题时日志可能刷得很凶，别把 CI 的内存吃光。
const cap = (buf) => (out.length < 64 * 1024 ? buf.toString() : '');
const capErr = (buf) => (err.length < 64 * 1024 ? buf.toString() : '');
child.stdout.on('data', (b) => { out += cap(b); });
child.stderr.on('data', (b) => { err += capErr(b); });
let exit = null;
child.on('exit', (code, signal) => { exit = { code, signal }; });
child.on('error', (e) => { exit = { code: -1, signal: null, spawnError: String(e) }; });

function stop() {
  if (exit) return;
  if (process.platform === 'win32') {
    spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' });
  } else {
    try { child.kill('SIGTERM'); } catch { /* 已经没了 */ }
    setTimeout(() => { try { child.kill('SIGKILL'); } catch { /* 已经没了 */ } }, 2000).unref();
  }
}

function fail(why, log) {
  stop();
  console.error(`SMOKE FAILED: ${why}`);
  if (exit) console.error(`进程退出了：code=${exit.code} signal=${exit.signal}${exit.spawnError ? ' ' + exit.spawnError : ''}`);
  console.error('--- stderr（末尾 40 行）---');
  console.error(err.split('\n').slice(-40).join('\n') || '(空)');
  console.error('--- stdout（末尾 20 行）---');
  console.error(out.split('\n').slice(-20).join('\n') || '(空)');
  console.error(`--- 调试日志 ${logFile}（末尾 60 行）---`);
  console.error(log.split('\n').slice(-60).join('\n') || '(空)');
  process.exit(1);
}

console.log(`smoke: ${resolve(bin)}（最多等 ${seconds} 秒，日志在 ${logFile}）`);
const deadline = Date.now() + seconds * 1000;
let log = '';
while (Date.now() < deadline) {
  await sleep(500);
  log = readLog();
  if (/^.*smoke: error\b/m.test(log)) fail('渲染器报了错（smoke: error）', log);
  // 线程 panic 之后主线程还活着（没有 panic=abort），所以光看「进程还在」不够。
  if (/panicked at/.test(err) || /panicked at/.test(out)) fail('有线程 panic 了', log);
  if (/smoke: ready\b/.test(log)) {
    stop();
    const ready = log.split('\n').find((l) => l.includes('smoke: ready')) || '';
    console.log(`SMOKE OK: ${ready.trim()}`);
    // 日志是别人的地盘（临时目录），成功就清掉；失败时留着上面的路径好去查。
    setTimeout(() => { try { rmSync(tmp, { recursive: true, force: true }); } catch { /* 忽略 */ } }, 300).unref();
    process.exit(0);
  }
  if (exit) fail('进程没等到第一帧就自己退出了', log);
}
fail('超时了也没等到 `smoke: ready`', log);
