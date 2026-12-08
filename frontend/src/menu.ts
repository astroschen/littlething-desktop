import type { MenuItem } from './bridge';

// menu.js — 自绘右键菜单的渲染逻辑
//
// ⚠️ 为什么不用系统原生菜单：
//   原生菜单是**操作系统**画的（Windows 上就是标准 Win32 菜单），
//   想给它上液态玻璃/涂鸦风是做不到的 —— CSS 根本够不着它。
//   要跟设置页、皮肤编辑器保持同一套视觉语言，只能自己画一个 HTML 窗口。
//
// 菜单项由主进程通过 'menu:items' 通道推过来，点击后通过 'menu:pick' 回传。

(() => {
  const api = window.menuAPI;
  const menuEl = document.getElementById('menu') as HTMLElement;
  if (!api || !menuEl) return;

  let items: MenuItem[] = [];
  // 键盘高亮的位置。-1 = 没有高亮任何一项。
  //
  // ⚠️ 必须在每次 render() 时**归零**。
  //   菜单窗口是复用同一扇的（同一段 JS 上下文），如果不清零，
  //   上一次用方向键选到第 2 项、关掉菜单、重新右键打开时，
  //   高亮还停在第 2 项 —— 此时直接按 Enter 会误触发第 2 项。
  let cursor = -1;

  // ---------- 主题：先从 URL 参数里读 ----------
  //
  // ⚠️ 为什么不能只靠主进程广播：
  //   主进程是在 ready-to-show 里 send('ui:theme-changed') 推主题的，
  //   而那一刻窗口**已经 show 了** —— 用户会看到第一帧是玻璃、
  //   然后才闪成涂鸦。
  //
  //   所以主进程把主题写进 URL（?theme=doodle），脚本在模块加载时
  //   （= 第一帧渲染之前）就把它设到 <html> / <body> 上。
  //   广播仍然留着 —— 那条路管的是「菜单开着的时候别人改了风格」。
  function setTheme(theme) {
    const id = theme === 'doodle' ? 'doodle' : 'glass';
    document.documentElement.setAttribute('data-skin-ui', id);
    document.body.setAttribute('data-skin-ui', id);
  }
  try {
    const q = new URLSearchParams(location.search).get('theme');
    setTheme(q === 'doodle' ? 'doodle' : 'glass');
  } catch (_) {
    setTheme('glass');
  }

  // ---------- 面板尺寸：量好报给主进程 ----------
  //
  // ⚠️ 菜单窗口的尺寸归主进程管（tauri.conf.json 管不着它），以前是写死的
  //   216×176 —— 菜单项一多，底下几项就被窗口切掉看不见了。
  //   主进程算不准：九种语言里同一句话长短差一倍，两套主题的分隔线粗细也不同。
  //   只有这里能量准，所以每次画完都量一次报上去。
  //
  // ⚠️ 量的时候要把 CSS 里的「不许超过窗口」放开（max-height）和
  //   「宽度跟着窗口走」放开（width: max-content），否则量到的永远是窗口现在的尺寸。
  let lastSize = '';
  function reportSize() {
    const prevMaxH = menuEl.style.maxHeight;
    const prevWidth = menuEl.style.width;
    menuEl.style.maxHeight = 'none';
    menuEl.style.width = 'max-content';
    const r = menuEl.getBoundingClientRect();
    menuEl.style.maxHeight = prevMaxH;
    menuEl.style.width = prevWidth;
    // 多报 2px：窗口尺寸换算成物理像素时会取整，差 0.5px 就能把右边那条边切掉。
    const w = Math.ceil(r.width) + 2;
    const h = Math.ceil(r.height) + 2;
    const key = w + 'x' + h;
    if (key === lastSize) return;
    lastSize = key;
    if (api.setSize) api.setSize(w, h);
  }

  function render(list: MenuItem[]) {
    items = Array.isArray(list) ? list : [];
    // 每次重绘都要把高亮清掉 —— 见上面 cursor 的注释。
    cursor = -1;
    menuEl.textContent = '';

    for (const it of items) {
      if (it && it.type === 'separator') {
        const sep = document.createElement('div');
        sep.className = 'msep';
        sep.setAttribute('role', 'separator');
        menuEl.appendChild(sep);
        continue;
      }
      if (!it) continue;

      const btn = document.createElement('button');
      btn.className = 'mi';
      btn.type = 'button';
      btn.setAttribute('role', 'menuitem');
      btn.textContent = it.label || '';
      btn.dataset.action = it.action || '';

      if (it.accel) {
        const acc = document.createElement('span');
        acc.className = 'mi-accel';
        acc.textContent = it.accel;
        btn.appendChild(acc);
      }

      btn.addEventListener('click', () => {
        // 先告诉主进程「点了哪一项」，再让主进程关掉这个窗口。
        // 顺序很重要：主进程可能在处理动作时需要菜单窗口还在。
        if (it.action && api.pick) api.pick(it.action);
        if (api.close) api.close();
      });

      menuEl.appendChild(btn);
    }

    // 画完量一次 —— 菜单项变了（暂停 / 隐藏 / 换语言）尺寸都可能变。
    reportSize();
  }

  // 收到主进程推来的菜单项。
  if (api.onItems) api.onItems(render);

  // ⚠️ **主动拉一次**菜单项。
  //
  // 为什么不能只等主进程推：
  //   主进程 send('menu:items') 发生在 ready-to-show 之前，
  //   那时 preload 里的 ipcRenderer.on('menu:items') 可能还没注册上，
  //   IPC 被静默丢弃 → 菜单弹出来是**一片空白**。
  //
  //   主动同步拉取没有这个竞态。
  //   （主进程那条 send 仍然留着，处理菜单项中途变化的情况。）
  //
  // ⚠️ 拉不到也不能就这么算了 —— 菜单空着等于「右键没反应」，
  //   跟用户报的 bug 一模一样。所以拉失败时**再向主进程要一次**
  //   （异步），并在这里留个提示，方便下次从日志看出来。
  let fetched = false;
  if (api.getItems) {
    try {
      const got = api.getItems();
      if (got && got.length) {
        render(got);
        fetched = true;
      }
    } catch (err) {
      // 拿不到就让主进程推的那条路兜底 —— 这里不静默吞掉。
      console.error('menu: failed to fetch items', err);
    }
  }
  if (!fetched && api.requestItems) {
    // 异步再要一次 —— 主进程可能刚好还没准备好。
    try {
      api.requestItems(list => {
        if (list && list.length) render(list);
      });
    } catch (err) {
      console.error('menu: failed to request items', err);
    }
  }

  // 收到「界面风格变了」的广播（设置页或编辑器改了风格）。
  if (api.onUiThemeChanged) {
    api.onUiThemeChanged(theme => {
      setTheme(theme);
      // 两套主题的分隔线粗细不一样，高度会差几个像素。
      reportSize();
    });
  }

  // 字体是异步加载的：加载完再量一次，免得第一次量到的是回退字体的宽度。
  if (document.fonts && document.fonts.ready) {
    document.fonts.ready.then(() => reportSize()).catch(() => {});
  }

  // 键盘：Esc 关闭，上下键移动高亮。
  //
  // ⚠️ 原生菜单是系统画的，键盘导航是白送的。自己画就得自己实现 ——
  //   用户习惯按 Esc 关菜单、方向键选，不做就等于降级了。
  //   （cursor 的声明在上面，跟 items 放在一起。）
  function move(delta) {
    const selectable = [...menuEl.querySelectorAll<HTMLElement>('.mi')];
    if (!selectable.length) return;
    cursor = (cursor + delta + selectable.length) % selectable.length;
    selectable.forEach((el, i) => {
      if (i === cursor) {
        el.classList.add('cursor');
        el.scrollIntoView({ block: 'nearest' });
      } else {
        el.classList.remove('cursor');
      }
    });
  }

  document.addEventListener('keydown', e => {
    if (e.key === 'Escape') {
      e.preventDefault();
      if (api.close) api.close();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      move(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      move(-1);
    } else if (e.key === 'Enter' && cursor >= 0) {
      e.preventDefault();
      const el = menuEl.querySelectorAll<HTMLElement>('.mi')[cursor];
      if (el) el.click();
    }
  });

  // 菜单窗口里再右键，不该弹出 WebView 自带的那套浏览器菜单（刷新 / 打印 / 检查…）——
  // 菜单本身就是右键弹出来的，再弹一层很怪。桌宠窗口也是这么处理的（见 pet.ts）。
  window.addEventListener('contextmenu', e => {
    e.preventDefault();
  });

  // 点菜单外面 = 关闭。
  //
  // ⚠️ 菜单窗口是「总是置顶 + 不抢焦点」的，点击外面这个事件收不到
  //   （鼠标事件全在别的窗口上）。所以主进程那边监听 blur 来关。
  //   这里只处理「点在菜单自己窗口的空白处」（面板没填满窗口时）。
  document.addEventListener('mousedown', e => {
    if (!menuEl.contains(e.target as Node) && api.close) api.close();
  });

  // 暴露给测试用。
  window.__menu = { render, get items() { return items; } };
})();
