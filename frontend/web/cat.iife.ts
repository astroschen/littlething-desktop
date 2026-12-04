// 网页版用的经典脚本入口（cat）。
//
// 桌面版这边已经是 ES 模块（frontend/src/cat.ts），网页版的 HTML 却还是
// 一串 <script src="assets/cat.js">。build-support/build-web.mjs 用 Vite 的
// 库模式把这一份打成单个 IIFE，工厂函数挂回 window —— 网页版 HTML 就不用改。
import { createCat } from '../src/cat';

(window as any).createCat = createCat;
