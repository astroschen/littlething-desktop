// ---------------------------------------------------------------------------
// skins.js — the skin system, split out of cat.js
//
// WHY THIS FILE EXISTS
//
// The cat is drawn from CanvasTexture maps that are painted with 2D canvas
// calls, not from image files. That makes a "skin" a small piece of data
// (a palette, a pattern, a set of proportions) plus a little drawing code —
// which is exactly the shape a user-facing skin editor wants to produce.
//
// Before this file existed, all of that lived inside cat.js: the COATS
// array, the pattern painters, the shape parameter table, and the slider
// code that built the editor UI. Adding a skin meant editing a 1500-line
// generated file in three places (cat.js, index.html, settings.html).
//
// The split is deliberate about WHERE the boundary sits:
//
//   skins.js  — data and pure drawing. Knows about colours, patterns and
//                proportions. Does NOT know what a head, a paw or a tail is.
//   cat.js    — the 3D scene. Knows about geometry and the render loop.
//                Asks skins.js to paint; skins.js never reaches back.
//
// The one thing that does not split cleanly is applyShape(): changing a
// proportion rebuilds the torso geometry and re-anchors the limbs, so it
// has to touch live scene objects. So the split puts the PARAMETER TABLE
// and the EDITOR here, and leaves the application of those parameters in
// cat.js, where the geometry lives.
//
// Everything here is pure with respect to the scene: give it colours and a
// canvas context, it paints. No THREE objects, no DOM beyond the sliders
// it builds, no state.
// ---------------------------------------------------------------------------

export function createSkins() {

  // -------------------------------------------------------------------------
  // Coats — the built-in skins.
  //
  // The order is the order they appear in the picker, and the first one is
  // the default (叽吧猫).
  //
  // A coat is a palette plus an optional pattern name. The pattern painters
  // below match on the name, so a coat may carry several (a calico with
  // 'calico' and 'tabby' would get both).
  //
  // Recognised colour slots:
  //   fur / patch / line / eye / whisker / whiskerOut / stripe / inner / tail
  // Optional extras, used by particular patterns:
  //   patchA / patchB   (calico's two patch colours)
  //   runeBase / runeInk / runeGlow   (the rune leg)
  //   ink / browInk / shade          (元首猫's swept markings)
  //   stern              (0..1, how far the eyes droop — 元首猫 only)
  //   legs               ({ L, R }) per-leg override: a colour, or 'rune'
  //   noStripes          true to hide the three forehead marks
  // -------------------------------------------------------------------------
  const COATS = [
    { id: 'jiba', name: '叽吧猫', pattern: 'tuxedomask', noStripes: true,
      fur: '#191a1d', patch: '#f7f5ee', line: '#6b6c70', eye: '#8fae62', whisker: '#fbfaf5', whiskerOut: '#cfcdc4',
      stripe: '#191a1d', inner: '#b98e8e', tail: '#191a1d',
      legs: { L: '#f7f5ee', R: '#f7f5ee' } },
    { id: 'tuxedo', name: '奶牛猫', fur: '#151515', patch: '#f8f6ef', line: '#8b8f86', eye: '#e2b93b', whisker: '#f4f4ee', stripe: '#151515', inner: '#151515' },
    { id: 'orange', name: '橘猫', pattern: 'tabby', fur: '#e9973f', patch: '#fbe8c9', line: '#7a4312', eye: '#5c8a3a', whisker: '#fffaf0', stripe: '#c26a1f', inner: '#e9973f' },
    { id: 'tabby', name: '狸花猫', pattern: 'tabby', fur: '#a08a6c', patch: '#a08a6c', line: '#3f3324', eye: '#8fae4a', whisker: '#f4f0e4', stripe: '#4d3d2b', inner: '#d9a79a' },
    { id: 'calico', name: '三花猫', pattern: 'calico', fur: '#f8f6ef', patch: '#f8f6ef', patchA: '#e9973f', patchB: '#1d1c1a', tail: '#1d1c1a', line: '#8a8676', eye: '#c79a2e', whisker: '#b5b1a2', whiskerOut: '#b5b1a2', stripe: '#f8f6ef', inner: '#f2b9b0' },
    { id: 'white', name: '白猫', fur: '#f8f6ef', patch: '#f8f6ef', line: '#8a8676', eye: '#5aa9c9', whisker: '#b5b1a2', whiskerOut: '#b5b1a2', stripe: '#f8f6ef', inner: '#f2b9b0' },
    { id: 'blue', name: '蓝灰猫', fur: '#8090a0', patch: '#8090a0', line: '#3c4650', eye: '#e0a63a', whisker: '#f4f4ee', stripe: '#667686', inner: '#c59aa0' },
    /* ---------- 三套新设计 ---------- */
    { id: 'rune', name: '符文猫', pattern: 'rune', noStripes: true,
      fur: '#f6f4ee', patch: '#fbf9f3', line: '#9c9689', eye: '#b9c14c', whisker: '#ffffff', whiskerOut: '#b0aa9c',
      stripe: '#f6f4ee', inner: '#e9b7b0', tail: '#f6f4ee',
      legs: { L: 'rune' }, runeBase: '#b0a898', runeInk: '#3b3731', runeGlow: '#79d2cf' },
    { id: 'yuanshou', name: '元首猫', pattern: 'swept', noStripes: true,
      fur: '#f1ece1', patch: '#f8f4ea', line: '#918b7d', eye: '#b3935f', whisker: '#fffdf6', whiskerOut: '#aca697',
      stripe: '#f1ece1', inner: '#e0aca6', tail: '#f1ece1',
      ink: '#27272b', browInk: '#27272b', shade: '#e0d2b8', stern: 0.42 },
    { id: 'christmas', name: '圣诞猫', pattern: 'christmas', noStripes: true,
      fur: '#fbf8f1', patch: '#ffffff', line: '#8a3038', eye: '#e2a922', whisker: '#ffffff', whiskerOut: '#d4cfc4',
      stripe: '#c82333', inner: '#f3a6a6', tail: '#c82333',
      legs: { L: '#ffffff', R: '#ffffff' } }
  ];

  // -------------------------------------------------------------------------
  // Shape — the proportions the editor exposes.
  //
  // Each row is [key, label, min, max, default]. The min/max are real
  // limits, not decoration: applyShape() rebuilds the torso from these and
  // re-anchors the limbs, so values outside the tested range let the head
  // poke through the neck or the legs detach from the body.
  //
  // The labels are the Chinese names shown next to each slider.
  // -------------------------------------------------------------------------
  // [键, 中文名, 最小值, 最大值, 默认值]
  const SHAPE: Array<[string, string, number, number, number]> = [
    ['headSize', '头的大小', 0.75, 1.5, 0.86], ['headW', '头的宽度', 0.8, 1.35, 0.94], ['headH', '头的高度', 0.75, 1.25, 1.01], ['neck', '头的高低', -0.3, 0.3, 0.02], ['neckW', '脖子宽度', 0.8, 2.2, 1.31],
    ['earSize', '耳朵大小', 0.5, 1.6, 1.05], ['earSpread', '耳朵间距', 0.6, 1.4, 0.95], ['eyeSize', '眼睛大小', 0.6, 1.8, 1.2], ['eyeSpread', '眼睛间距', 0.6, 1.5, 0.9], ['eyeY', '眼睛高低', -0.25, 0.4, 0.31], ['eyeTilt', '眼睛角度', -0.7, 0.7, -0.08],
    ['bodyW', '身体宽度', 0.7, 1.5, 0.86], ['bodyH', '身体高度', 0.8, 1.3, 0.98],
    ['legThick', '腿的粗细', 0.5, 1.7, 0.97], ['legGap', '两腿间距', 0.5, 1.8, 1], ['footSize', '脚的大小', 0.6, 1.7, 0.89], ['tailThick', '尾巴粗细', 0.4, 1.7, 0.73], ['shoulderW', '上半身体', 0.8, 1.6, 1.15], ['whiskY', '胡子高低', -0.15, 0.25, 0.08]
  ];

  // The default proportions, as a plain object.
  const defaultShape = () => { const o = {}; for (const [k, , , , d] of SHAPE) o[k] = d; return o; };

  // The four legs, in a stable order. Each one owns its own texture now, so
  // a skin can mark them independently instead of only "left vs right".
  const LEG_KEYS = ['FL', 'FR', 'HL', 'HR'];
  const LEG_LABELS = { FL: '左前腿', FR: '右前腿', HL: '左后腿', HR: '右后腿' };

  // -------------------------------------------------------------------------
  // Drawing primitives
  //
  // These are the vocabulary a pattern is written in. They used to be
  // private to cat.js; pulling them out here is what makes it possible to
  // paint a coat without touching the scene.
  //
  // u runs round the cat (0.25 = facing the viewer, 0.75 = the back),
  // v runs bottom to top. ru / rv are radii in the same units, so 0.1
  // means a tenth of the texture.
  //
  // blob() wraps around the seam: it draws three copies at u-1, u and u+1,
  // so a mark near u=0 or u=1 does not get sliced in half.
  // -------------------------------------------------------------------------
  const blob = (g, TEX, u, v, ru, rv, color, rot = 0) => {
    g.fillStyle = color;
    for (const du of [-1, 0, 1]) {
      g.beginPath();
      g.ellipse((u + du) * TEX, (1 - v) * TEX, ru * TEX, rv * TEX, rot, 0, 7);
      g.fill();
    }
  };

  // A leaf-shaped mark from (u0,v0) to (u1,v1): fat in the middle, pointed
  // at both ends. `th` is how fat it is at the waist.
  const leaf = (g, TEX, u0, v0, u1, v1, th, color) => {
    g.fillStyle = color;
    for (const du of [-1, 0, 1]) {
      const x0 = (u0 + du) * TEX, y0 = (1 - v0) * TEX, x1 = (u1 + du) * TEX, y1 = (1 - v1) * TEX;
      const mx = (x0 + x1) / 2, my = (y0 + y1) / 2, len = Math.hypot(x1 - x0, y1 - y0);
      const nx = -(y1 - y0) / len * th * TEX, ny = (x1 - x0) / len * th * TEX;
      g.beginPath(); g.moveTo(x0, y0);
      g.quadraticCurveTo(mx + nx, my + ny, x1, y1);
      g.quadraticCurveTo(mx - nx * 0.9, my - ny * 0.9, x0, y0);
      g.fill();
    }
  };

  // -------------------------------------------------------------------------
  // paintCoat — draw a coat's pattern onto the body and head textures.
  //
  // `ctx` is { body, head, TEX, M } where body/head are 2D canvas contexts
  // and M is the material bag (only M.tail is touched here).
  //
  // The tail has no texture channel of its own — it is a solid colour set
  // from c.tail (or c.fur). That is deliberate: the tail is a spline that
  // bends every frame, so its UV runs along a curve and any pattern painted
  // in UV space would stretch with the bend.
  // -------------------------------------------------------------------------
  function paintCoat(c, ctx) {
    const b = ctx.body, h = ctx.head, TEX = ctx.TEX;
    for (const g of [b, h]) { g.fillStyle = c.fur; g.fillRect(0, 0, TEX, TEX); }

    if ((c.pattern || '').includes('tabby')) {
      const marks = [[0.2, 0.17, 0.05], [0.285, 0.1, 0.03], [0.37, 0.19, 0.06], [0.455, 0.12, 0.035], [0.54, 0.16, 0.05], [0.62, 0.09, 0.03]];   // height, length, how far it droops
      for (const [v, len, droop] of marks) {
        leaf(b, TEX, 0.86, v + 0.02, 0.86 + len + 0.12, v - droop, 0.02, c.stripe);
        leaf(b, TEX, 0.64, v + 0.02, 0.64 - len - 0.12, v - droop, 0.02, c.stripe);
      }
      leaf(b, TEX, 0.75, 0.12, 0.75, 0.7, 0.02, c.stripe);                             // spine
      leaf(h, TEX, 0.75, 0.35, 0.75, 0.85, 0.022, c.stripe);
      leaf(h, TEX, 0.68, 0.45, 0.62, 0.72, 0.016, c.stripe);
      leaf(h, TEX, 0.82, 0.45, 0.88, 0.72, 0.016, c.stripe);                          // back of the head
    }

    if ((c.pattern || '').includes('calico')) {
      blob(b, TEX, 0.04, 0.42, 0.15, 0.2, c.patchA); blob(b, TEX, 0.56, 0.22, 0.13, 0.13, c.patchB); blob(b, TEX, 0.78, 0.5, 0.16, 0.22, c.patchB); blob(b, TEX, 0.5, 0.56, 0.1, 0.12, c.patchA);
      blob(h, TEX, 0.11, 0.7, 0.13, 0.24, c.patchA, 0.3); blob(h, TEX, 0.42, 0.72, 0.11, 0.22, c.patchB, -0.3); blob(h, TEX, 0.75, 0.5, 0.2, 0.3, c.patchB);
    }

    /* ---------- 三套新皮肤的花纹 ---------- */
    if ((c.pattern || '').includes('rune')) {
      // 符文猫：通体雪白，只在额头留一枚极淡的青色符印，呼应单侧虎斑腿上的刻痕。
      const cx = 0.25 * TEX, cy = (1 - 0.71) * TEX, glow = c.runeGlow || '#7fd6d2';
      h.save(); h.globalAlpha = 0.5; h.strokeStyle = glow; h.lineWidth = 2.2; h.lineJoin = 'round';
      h.beginPath(); h.moveTo(cx, cy - 14); h.lineTo(cx + 11, cy); h.lineTo(cx, cy + 14); h.lineTo(cx - 11, cy); h.closePath(); h.stroke();
      h.beginPath(); h.moveTo(cx - 5.5, cy); h.lineTo(cx + 5.5, cy); h.moveTo(cx, cy - 5.5); h.lineTo(cx, cy + 5.5); h.stroke();
      h.restore();
      // 身体侧后方几道几乎看不见的弧线，避免大面积纯白显得发空
      b.save(); b.globalAlpha = 0.16; b.strokeStyle = glow; b.lineWidth = 1.6;
      for (let i = 0; i < 3; i++) { b.beginPath(); b.arc(0.66 * TEX, 0.44 * TEX, (0.07 + i * 0.035) * TEX, -0.9, 0.9); b.stroke(); }
      b.restore();
    }

    if ((c.pattern || '').includes('tuxedomask')) {
      // 按用户最新标注图 (refs/jiba-target-v5.png) 的结构重画（第十轮·关键修正）：
      // 参考图逐行扫描证实——两个白口鼻贴片与额条**不相连**（条底与瓣顶之间隔一段黑鼻梁），
      // 白条到鼻梁上方就停，两瓣独立悬浮在口鼻部、彼此贴住成八字。
      const white = c.patch, T = TEX, cx = 0.25 * T, ink = c.mouthInk || '#000000';
      // 黑下巴：两端上翘的细弧带（先画，被两瓣压住中央后露出两端）
      h.fillStyle = ink;
      h.beginPath(); h.moveTo(0.03 * T, (1 - 0.40) * T);
      h.quadraticCurveTo(cx, (1 - 0.22) * T, 0.47 * T, (1 - 0.40) * T);
      h.quadraticCurveTo(cx, (1 - 0.33) * T, 0.03 * T, (1 - 0.40) * T);
      h.closePath(); h.fill();
      // 两瓣口鼻贴片：独立、贴住、位于鼻梁两侧下方（中心 ±0.037u，眼中心下方约 0.59E）
      blob(h, TEX, 0.213, 0.470, 0.037, 0.104, white);
      blob(h, TEX, 0.287, 0.470, 0.037, 0.104, white);
      // 额条：蘑菇圆顶 → 等宽细条 → 到鼻梁上方为止（底端 v=0.545，与两瓣顶部留黑缝）
      const half = [                    // 右半控制点 (u, v)，自顶向下
        [0.250, 0.802],                 // 蘑菇顶中心（圆滑弧峰）
        [0.276, 0.788],                 // 帽弧肩
        [0.290, 0.735],                 // 帽下缘（帽比条身略宽）
        [0.274, 0.672],                 // 收回条宽 / 收腰
        [0.273, 0.610],                 // 等宽细条下段
        [0.268, 0.565],                 // 条底微收
        [0.250, 0.520]                  // 条底中心（鼻梁上方收圆，不接两瓣）
      ];
      const P = half.map(([u, v]) => [u * T, (1 - v) * T]);
      for (let i = P.length - 1; i >= 0; i--) P.push([0.5 * T - P[i][0], P[i][1]]);   // 左半镜像
      h.fillStyle = white;
      h.beginPath();
      const n = P.length;
      h.moveTo((P[0][0] + P[1][0]) / 2, (P[0][1] + P[1][1]) / 2);
      for (let i = 1; i <= n; i++) {
        const p = P[i % n], m = [(p[0] + P[(i + 1) % n][0]) / 2, (p[1] + P[(i + 1) % n][1]) / 2];
        h.quadraticCurveTo(p[0], p[1], m[0], m[1]);
      }
      h.closePath(); h.fill();
      // 身体：白围兜 / 白袜前腿不变
      blob(b, TEX, 0.25, 0.58, 0.15, 0.235, white);
      blob(b, TEX, 0.25, 0.33, 0.11, 0.14, white);
      blob(b, TEX, 0.25, 0.17, 0.10, 0.13, white);
    }

    if ((c.pattern || '').includes('swept')) {
      // 元首猫：只取花色 —— 斜掠额头的黑斑、鼻下对称的小色块、半垂的严肃眼。
      const ink = c.ink || '#26262a', cx = 0.25 * TEX, cy = (1 - 0.44) * TEX, rad = 0.22 * TEX;
      blob(h, TEX, 0.375, 0.805, 0.12, 0.16, ink, -0.6);        // 斜刘海：从耳根斜掠到眉骨
      blob(h, TEX, 0.425, 0.895, 0.07, 0.09, ink, -0.4);
      blob(h, TEX, 0.25, 0.425, 0.026, 0.016, ink);             // 鼻头
      blob(h, TEX, 0.218, 0.362, 0.03, 0.016, ink, 0.12);       // 鼻下左小斑
      blob(h, TEX, 0.282, 0.362, 0.03, 0.016, ink, -0.12);      // 鼻下右小斑
      // 胸口奶色用径向渐变，边界融进底毛，避免硬椭圆像贴了一块补丁
      const grad = b.createRadialGradient(cx, cy, rad * 0.3, cx, cy, rad);
      grad.addColorStop(0, c.shade || '#e0d2b8'); grad.addColorStop(1, c.fur);
      b.fillStyle = grad; b.beginPath(); b.ellipse(cx, cy, rad, rad * 1.05, 0, 0, 7); b.fill();
    }

    if ((c.pattern || '').includes('christmas')) {
      // 圣诞猫：胸口一只红礼盒，中间压一道绿叶，正面一颗金铃铛；脸颊两点红。
      blob(b, TEX, 0.25, 0.50, 0.22, 0.26, '#c82333');
      blob(b, TEX, 0.25, 0.50, 0.14, 0.16, '#1f6f43');
      blob(b, TEX, 0.25, 0.50, 0.055, 0.055, '#ffd166');
      blob(h, TEX, 0.14, 0.42, 0.045, 0.028, '#f59ca9');
      blob(h, TEX, 0.36, 0.42, 0.045, 0.028, '#f59ca9');
    }

    // The artwork lives on the source canvases; uploading them to the live
    // textures is the caller's job (cat.js's uploadSources), because the
    // caller also knows what resolution is live right now.
    if (ctx.M && ctx.M.tail) ctx.M.tail.color.set(c.tail || c.fur);
  }

  // -------------------------------------------------------------------------
  // paintRuneLeg — the rune coat's single striped foreleg.
  //
  // The leg texture's v=0 is the shoulder, v=1 is the paw, and the canvas
  // top corresponds to the paw end.
  // -------------------------------------------------------------------------
  function paintRuneLeg(c, ctx) {
    const g = ctx.leg, T = ctx.TEX;
    g.fillStyle = c.runeBase || '#b0a898'; g.fillRect(0, 0, T, T);
    // 虎斑横纹要「细而疏」：条纹之间留出明显的浅灰底，否则会糊成一条纯黑腿。
    const bands = [[0.12, 0.030], [0.27, 0.038], [0.42, 0.028], [0.57, 0.040], [0.72, 0.030], [0.87, 0.034]];
    for (const [v, hgt] of bands) {
      g.fillStyle = c.runeInk || '#3b3731';
      const y0 = (1 - v) * T;
      g.beginPath(); g.moveTo(0, y0 - hgt * T);
      for (let x = 0; x <= T; x += 8) g.lineTo(x, y0 - hgt * T + Math.sin(x / T * Math.PI * 2 + v * 9) * hgt * T * 0.3);
      for (let x = T; x >= 0; x -= 8) g.lineTo(x, y0 + hgt * T + Math.sin(x / T * Math.PI * 2 + v * 9) * hgt * T * 0.3);
      g.closePath(); g.fill();
    }
    // 淡青符文刻痕：比虎斑更细、更淡、更稀疏，只作点缀而不喧宾夺主。
    if (c.runeGlow) {
      g.save(); g.globalAlpha = 0.55; g.strokeStyle = c.runeGlow; g.lineWidth = 1.8; g.lineJoin = 'round';
      for (let i = 0; i < 3; i++) {
        const y = (1 - (0.2 + i * 0.25)) * T;
        g.beginPath(); g.moveTo(T * 0.2, y - 7); g.lineTo(T * 0.31, y + 6); g.lineTo(T * 0.42, y - 7); g.stroke();
        g.beginPath(); g.moveTo(T * 0.62, y); g.lineTo(T * 0.7, y - 8); g.lineTo(T * 0.78, y); g.lineTo(T * 0.7, y + 8); g.closePath(); g.stroke();
      }
      g.restore();
    }
    g.fillStyle = c.fur; g.fillRect(0, 0, T, T * 0.07);   // 爪尖保持白色
    ctx.legTex.needsUpdate = true;
  }

  // -------------------------------------------------------------------------
  // legSpec — what one leg should show.
  //
  // The built-in coats were written when a leg had only two states, "left"
  // and "right", and the coat's `legs` map used those keys:
  //
  //   jiba:  legs: { L: '#f7f5ee', R: '#f7f5ee' }   (white socks)
  //   rune:  legs: { L: 'rune' }                     (one striped foreleg)
  //
  // Now that every leg owns its own texture the keys are FL / FR / HL / HR.
  // A coat that still says L / R is not broken — it means "the front legs",
  // and the hind legs keep the coat's patch colour, which is exactly what
  // they showed before (the hind paw shared the patch material).
  //
  // So: a new-style key wins; otherwise fall back to the old-style key;
  // otherwise to the colour that leg used to show.
  // -------------------------------------------------------------------------
  function legSpec(c, key) {
    const spec = c.legs || {};
    if (spec[key] != null) return spec[key];
    if (key === 'FL') return spec.L != null ? spec.L : c.fur;
    if (key === 'FR') return spec.R != null ? spec.R : c.fur;
    // The hind paws used to share the patch material, so they follow it.
    return c.patch || c.fur;
  }

  // -------------------------------------------------------------------------
  // applyLegs — attach a texture to each leg's material.
  //
  // The artwork itself is painted elsewhere (cat.js's paintSources, which
  // works on the 512 source canvases); this function only decides WHICH
  // texture each leg shows.
  //
  // Each leg now owns its own texture, so a skin can mark them differently:
  // "FL" / "FR" = front left / front right, "HL" / "HR" = hind left / hind right.
  //
  // A leg's spec is either:
  //   - a colour string ('#a08a6c')  -> flat colour, no texture
  //   - 'rune'                       -> the rune coat's tabby sleeve
  //   - 'texture:<slot>'              -> a custom texture painted by the editor
  //
  // `legs` maps the key to the THREE material; `ctx` supplies the textures.
  // -------------------------------------------------------------------------
  function applyLegs(c, legs, ctx) {
    for (const key of LEG_KEYS) {
      const m = legs[key];
      if (!m) continue;
      const want = legSpec(c, key);
      const tex = ctx.textures && ctx.textures[key];
      if (want === 'rune' && tex) {
        m.map = tex.t; m.color.set('#ffffff'); m.needsUpdate = true;
      } else if (typeof want === 'string' && want.startsWith('texture:')) {
        // A painted texture from the editor. The key after the colon names a
        // slot in the skin's own texture bundle.
        const slot = want.slice(8);
        const t = ctx.custom && ctx.custom[slot];
        if (t) { m.map = t.t; m.color.set('#ffffff'); m.needsUpdate = true; }
        else { m.map = null; m.color.set(c.fur); m.needsUpdate = true; }
      } else {
        m.map = null; m.color.set(want); m.needsUpdate = true;
      }
    }
  }

  // -------------------------------------------------------------------------
  // applyTail — give the tail its own material state.
  //
  // The tail used to be flat-coloured only. It can now carry a texture:
  //   - undefined                   -> flat colour (the built-in coats)
  //   - 'texture:<slot>'            -> a painted texture from the editor
  //   - c.tailPaint present          -> the built-in ring/stripe markings,
  //                                     painted onto the tail's own texture
  //
  // The tail's UV runs along its length (v = root -> tip) and around it
  // (u), so a painted tail texture is a strip that wraps the tail.
  // -------------------------------------------------------------------------
  function applyTail(c, mat, ctx) {
    const want = c.tailSpec;
    if (typeof want === 'string' && want.startsWith('texture:')) {
      const slot = want.slice(8);
      const t = ctx.custom && ctx.custom[slot];
      if (t) { mat.map = t.t; mat.color.set('#ffffff'); mat.needsUpdate = true; return true; }
    }
    if (c.tailPaint && ctx.tailTexture) {
      mat.map = ctx.tailTexture.t; mat.color.set('#ffffff'); mat.needsUpdate = true; return true;
    }
    mat.map = null;
    mat.color.set(c.tail || c.fur);
    mat.needsUpdate = true;
    return false;
  }

  // -------------------------------------------------------------------------
  // paintTailArt — draw a built-in coat's tail markings.
  //
  // The tail is a strip: u wraps around the tail, v runs root -> tip. A ring
  // marking at v sits at a fixed distance along the tail; a stripe that runs
  // the length of it varies in u instead.
  //
  // Only coats that actually ask for it (c.tailPaint) call this.
  // -------------------------------------------------------------------------
  function paintTailArt(c, ctx) {
    const g = ctx.tail, T = ctx.TEX;
    const rings = c.tailRings || [];
    for (const [v, hgt, color] of rings) {
      g.fillStyle = color || c.stripe || c.fur;
      const y0 = (1 - v) * T;
      g.fillRect(0, y0 - hgt * T, T, hgt * T * 2);
    }
    if (c.tailStripe) {
      // A stripe running along the tail: a band in u, spanning the length.
      const [u0, u1, v0, v1] = c.tailStripe;
      g.fillStyle = c.stripe || c.fur;
      g.fillRect(u0 * T, (1 - v1) * T, (u1 - u0) * T, (v1 - v0) * T);
    }
  }

  // -------------------------------------------------------------------------
  // renderCoatButtons — fill a container with one button per coat.
  //
  // The coat list used to be written out by hand in index.html *and* in
  // settings.html *and* in cat.js. Three copies drift apart the moment someone
  // adds a skin. Now COATS is the only place a skin is declared, and the UI
  // asks this function to build itself.
  //
  // short: whether to use the abbreviated label (the old index.html used
  // "奶牛" / "狸花" / "三花" / "蓝灰" to keep the row narrow).
  // list:  use this list instead of COATS. The skin picker shows the built-in
  //        coats plus the user's own skins; only the caller knows what the
  //        user made, so the caller owns that list.
  function renderCoatButtons(container: HTMLElement | null, onPick: ((id: string, btn: HTMLButtonElement) => void) | null, opts: { list?: any[]; current?: string; short?: boolean } = {}) {
    if (!container) return [];
    const o = opts || {};
    const list = o.list || COATS;
    container.innerHTML = '';
    const out: HTMLButtonElement[] = [];
    for (const c of list) {
      const b = document.createElement('button');
      b.type = 'button';
      b.dataset.coat = c.id;
      b.setAttribute('aria-pressed', String(c.id === o.current));
      const sw = document.createElement('span');
      sw.className = 'sw';
      sw.style.background = c.fur;
      b.appendChild(sw);
      b.appendChild(document.createTextNode(o.short ? shortName(c) : c.name));
      if (onPick) b.addEventListener('click', () => onPick(c.id, b));
      container.appendChild(b);
      out.push(b);
    }
    return out;
  }
  // The old index.html labels were 2 characters for the four multi-char names.
  const SHORT = { tuxedo: '奶牛', tabby: '狸花', calico: '三花', blue: '蓝灰', christmas: '圣诞' };
  function shortName(c) { return SHORT[c.id] || c.name; }

  // -------------------------------------------------------------------------
  // DEFAULT_CUSTOM — the fallback palette for a skin the user made.
  //
  // A built-in coat states every colour it uses. A user-made one might not:
  // the editor lets them change a few colours and leave the rest alone, and
  // the saved JSON then only carries what they actually touched.
  //
  // So every custom skin is merged over these defaults before it is used.
  // Without this, `M[k].color.set(undefined)` would leave the material
  // white on the first skin that didn't set, say, `stripe`.
  // -------------------------------------------------------------------------
  const DEFAULT_CUSTOM = {
    name: '我的皮肤',
    fur: '#8a8f98', patch: '#c9ccd2', line: '#3a3d42', eye: '#b9d36b',
    whisker: '#f4f4ee', whiskerOut: '#cfcdc4', stripe: '#5a5e66', inner: '#e0a0a8',
    tail: '#8a8f98',
    stern: 0,
  };

  // Merge a user-made skin over the defaults. Unknown keys are kept as they
  // are (the editor may store extra notes), missing ones come from the
  // defaults.
  function normalizeCustom(skin) {
    if (!skin || typeof skin !== 'object') return null;
    const out = { ...DEFAULT_CUSTOM, ...skin };
    out.id = String(skin.id || ('custom_' + Math.random().toString(36).slice(2, 8)));
    out.name = out.name || DEFAULT_CUSTOM.name;
    out.fur = out.fur || DEFAULT_CUSTOM.fur;
    out.tail = out.tail || out.fur;
    out.legs = out.legs && typeof out.legs === 'object' ? out.legs : {};
    out.textures = out.textures && typeof out.textures === 'object' ? out.textures : {};
    // A skin with no proportions of its own uses the defaults.
    out.shape = out.shape && typeof out.shape === 'object' ? { ...defaultShape(), ...out.shape } : defaultShape();
    return out;
  }

  return {
    COATS, SHAPE, defaultShape,
    LEG_KEYS, LEG_LABELS,
    paintCoat, paintRuneLeg, applyLegs, applyTail, paintTailArt, legSpec,
    blob, leaf,
    renderCoatButtons,
    DEFAULT_CUSTOM, normalizeCustom,
    // The wallpaper options live next to the coats because they are the other
    // half of "what the desk looks like" — same picker, same data shape.
    WALLS: [['浅色桌面', 'transparent', '#e9ebb6'], ['深色桌面', '#1f2226', '#454c57'], ['蓝色桌面', '#2f5d8a', '#454c57'], ['照片桌面', 'linear-gradient(135deg,#3b2f4a,#b8693f 55%,#e9c46a)', '#454c57']]
  };
}

export type SkinsApi = ReturnType<typeof createSkins>;
