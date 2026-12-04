// 网页版用的经典脚本入口（skin-editor）。见 cat.iife.ts 顶部的说明。
import { createSkinEditor } from '../src/skin-editor';

(window as any).createSkinEditor = createSkinEditor;
