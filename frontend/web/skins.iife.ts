// 网页版用的经典脚本入口（skins）。见 cat.iife.ts 顶部的说明。
import { createSkins } from '../src/skins';

(window as any).createSkins = createSkins;
