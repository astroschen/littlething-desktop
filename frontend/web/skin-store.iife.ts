// 网页版用的经典脚本入口（skin-store）。见 cat.iife.ts 顶部的说明。
import { createSkinStore, createLocalSkinStore } from '../src/skin-store';

(window as any).createSkinStore = createSkinStore;
(window as any).createLocalSkinStore = createLocalSkinStore;
