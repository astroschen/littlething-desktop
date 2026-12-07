// build-support/test-frontend.mjs — 前端纯数据检查（秒级，不碰浏览器 / Rust）
//
//   node build-support/test-frontend.mjs
//
// 查两件事：
//   1. 键盘配列数据（frontend/src/keyboard-layouts.ts）：每块板子每一排加起来
//      一样宽（不等宽键帽会排歪）、键位不重复、每颗键都有名字；
//      设置页下拉框里的选项和 LAYOUT_IDS 一致；旧配置值 108 / 98 有人接。
//   2. 界面文案（frontend/src/i18n.ts）：九种语言一个 key 都不能缺、不能是空串；
//      页面里 data-i18n 标出来的 key、以及源码里 tr(lang, 'key') 写死的 key 都在表里。
//
// 用 esbuild（Vite 自带的依赖）把两个 TS 模块打成 ESM 再 import —— 不引入新的测试框架。

import { build } from 'esbuild';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const dir = mkdtempSync(join(tmpdir(), 'lt-frontend-test-'));
const failures = [];
const fail = (msg) => failures.push(msg);

async function load(name) {
  const outfile = join(dir, name + '.mjs');
  await build({
    entryPoints: [join(root, 'frontend/src', name + '.ts')],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    outfile,
    logLevel: 'silent',
  });
  return import(pathToFileURL(outfile).href);
}

try {
  // ---------- 1. 键盘配列 ----------
  const kb = await load('keyboard-layouts');
  const ids = kb.LAYOUT_IDS;
  if (!Array.isArray(ids) || ids.length !== 7) fail(`expected 7 layouts, got ${ids && ids.length}`);

  for (const id of ids) {
    const L = kb.LAYOUTS[id];
    if (!L) { fail(`${id}: missing from LAYOUTS`); continue; }
    const rows = L.rows;
    if (!Array.isArray(rows) || rows.length === 0) { fail(`${id}: no rows`); continue; }

    const widths = rows.map((r) => r.reduce((a, k) => a + k[1], 0));
    const w = widths[0];
    widths.forEach((x, i) => {
      if (Math.abs(x - w) > 1e-9) fail(`${id}: row ${i} is ${x}u wide, row 0 is ${w}u`);
    });

    const seen = new Set();
    let keys = 0;
    rows.forEach((row, r) => row.forEach(([code, kw, label, span = 1], i) => {
      if (!code) return; // 空位只占宽度
      keys++;
      if (seen.has(code)) fail(`${id}: duplicate key ${code} (row ${r}, slot ${i})`);
      seen.add(code);
      if (!(kw > 0)) fail(`${id}: ${code} has width ${kw}`);
      if (typeof label !== 'string' || label === '') fail(`${id}: ${code} has no label`);
      if (!Number.isInteger(span) || span < 1 || span > 2) fail(`${id}: ${code} has rowSpan ${span}`);
    }));

    if (!(L.unit > 0)) fail(`${id}: unit ${L.unit}`);
    const boardW = w * L.unit;
    // 窗口里给键盘留的宽度是按 2.7 ~ 2.85 调的（cat.ts 的 KB_BASE_WIDTH），
    // 再宽就伸出窗口了 —— 改 unit 的时候别越过这条线。
    if (boardW > 2.9) fail(`${id}: board is ${boardW.toFixed(3)} wide, more than the window allows (2.9)`);
    console.log(`  layout ${id.padEnd(3)} ${rows.length} rows x ${w}u, ${keys} keys, board ${boardW.toFixed(3)} x ${(rows.length * L.unit).toFixed(3)}`);
  }

  for (const legacy of ['108', '98']) {
    if (kb.normalizeLayoutId(legacy) === legacy) fail(`legacy layout "${legacy}" is not mapped to a current id`);
  }
  if (kb.normalizeLayoutId('nonsense') !== kb.DEFAULT_LAYOUT) fail('an unknown layout id does not fall back to DEFAULT_LAYOUT');
  if (!ids.includes(kb.DEFAULT_LAYOUT)) fail('DEFAULT_LAYOUT is not one of LAYOUT_IDS');

  const settingsHtml = readFileSync(join(root, 'frontend/settings.html'), 'utf8');
  const select = settingsHtml.match(/<select id="keyboardLayout">([\s\S]*?)<\/select>/);
  if (!select) {
    fail('settings.html: <select id="keyboardLayout"> not found');
  } else {
    const options = [...select[1].matchAll(/value="([^"]+)"/g)].map((m) => m[1]);
    const missing = ids.filter((id) => !options.includes(id));
    const extra = options.filter((id) => !ids.includes(id));
    if (missing.length) fail(`settings.html: keyboardLayout is missing option(s) ${missing.join(', ')}`);
    if (extra.length) fail(`settings.html: keyboardLayout has unknown option(s) ${extra.join(', ')}`);
  }

  // ---------- 2. 界面文案 ----------
  const i18n = await load('i18n');
  const langs = i18n.LANGS;
  if (!Array.isArray(langs) || langs.length !== 9) fail(`expected 9 languages, got ${langs && langs.length}`);
  const table = i18n.STRINGS;
  const allKeys = Object.keys(table.en || {});
  if (allKeys.length === 0) fail('i18n: the string table is empty');

  for (const key of allKeys) {
    for (const lang of langs) {
      const v = table[lang] && table[lang][key];
      if (typeof v !== 'string' || v.trim() === '') fail(`i18n: "${key}" is missing for ${lang}`);
    }
  }
  for (const lang of langs) {
    for (const key of Object.keys(table[lang] || {})) {
      if (!(key in table.en)) fail(`i18n: ${lang} has "${key}" but en does not`);
    }
  }

  // 页面里标了 data-i18n / data-i18n-xxx 的 key 必须都在表里。
  for (const page of ['settings.html', 'pet.html', 'skin-editor.html', 'menu.html']) {
    const html = readFileSync(join(root, 'frontend', page), 'utf8');
    for (const m of html.matchAll(/data-i18n(?:-[a-z]+)?="([^"]+)"/g)) {
      if (!(m[1] in table.en)) fail(`${page}: data-i18n="${m[1]}" is not in the string table`);
    }
  }

  // 源码里写死的 tr(lang, 'key') / t('key') 也得在表里（别名从 import 里认）。
  const srcDir = join(root, 'frontend/src');
  for (const file of readdirSync(srcDir).filter((f) => f.endsWith('.ts') && f !== 'i18n.ts')) {
    const code = readFileSync(join(srcDir, file), 'utf8');
    const imp = code.match(/import\s*\{([^}]*)\}\s*from\s*'\.\/i18n'/);
    if (!imp) continue;
    const entry = imp[1].split(',').map((s) => s.trim()).find((s) => /^t(\s+as\s+\w+)?$/.test(s));
    if (!entry) continue;
    const alias = entry.includes(' as ') ? entry.split(/\s+as\s+/)[1] : 't';
    const esc = alias.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const two = new RegExp(`\\b${esc}\\(\\s*lang\\s*,\\s*'([A-Za-z0-9_]+)'`, 'g');
    const one = new RegExp(`\\b${esc}\\(\\s*'([A-Za-z0-9_]+)'`, 'g');
    const used = new Set();
    for (const m of code.matchAll(two)) used.add(m[1]);
    for (const m of code.matchAll(one)) used.add(m[1]);
    for (const key of used) {
      if (!(key in table.en)) fail(`${file}: ${alias}(..., '${key}') is not in the string table`);
    }
  }
  console.log(`  i18n: ${allKeys.length} keys x ${langs.length} languages`);

  if (failures.length) {
    console.error(`\ntest:frontend FAILED (${failures.length})`);
    for (const f of failures) console.error('  - ' + f);
    process.exitCode = 1;
  } else {
    console.log('\ntest:frontend OK');
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
