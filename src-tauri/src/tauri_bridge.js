(() => {
  const cache = window.__LT_CACHE__ || {
    config: {},
    skins: '',
    skin: null,
    inputStatus: {},
    menuItems: [],
    openPayload: null,
    windowLabel: '',
    appVersion: '',
    // AI 编程伴侣（Claude Code）的状态快照。
    agentStatus: null
  };

  function invoke(cmd, args) {
    if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
      return window.__TAURI__.core.invoke(cmd, args || {}).catch(() => {});
    }
    if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {
      return window.__TAURI_INTERNALS__.invoke(cmd, args || {}).catch(() => {});
    }
    return Promise.resolve();
  }

  // 问后端要一个**结果**的调用：失败会把错误原样抛出去，
  // 不像 invoke 那样 .catch(() => {}) 吞掉。
  //
  // ⚠️ 只给「返回值本身就是答案」的场景用（比如校验快捷键）。
  //   那些「调完就算了、失败无所谓」的通道还是用 invoke。
  function invokeForResult(cmd, args) {
    if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
      return window.__TAURI__.core.invoke(cmd, args || {});
    }
    if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {
      return window.__TAURI_INTERNALS__.invoke(cmd, args || {});
    }
    return Promise.resolve(null);
  }

  // 串行队列：给「一次改一个、但用户会连着改」的那类通道用。
  //
  // ⚠️ 为什么需要它：
  //   Tauri 的 invoke 是**并发**的 —— 连发三次，主进程那边三次命令各跑各的
  //   任务，谁先拿到锁谁先写。三行取色器连着拖，就可能出现「最后落盘的
  //   反而是第一次改的那个值」。
  //   所以这里要自己排成一条队。
  //
  // 用法：queue = queue.then(() => invoke(...))，一个接一个排队。
  let deskQueue = Promise.resolve();

  function listen(eventName, cb) {
    if (typeof cb !== 'function') return;
    const attach = () => {
      if (window.__TAURI__ && window.__TAURI__.event && window.__TAURI__.event.listen) {
        window.__TAURI__.event.listen(eventName, ev => cb(ev.payload)).catch(err => {
          console.error('listen failed:', eventName, err);
        });
        return true;
      }
      return false;
    };
    if (attach()) return;
    const t = setInterval(() => {
      if (attach()) clearInterval(t);
    }, 10);
  }

  function applyPetOpacity(cfg) {
    if (cache.windowLabel !== 'pet' || !cfg) return;
    const op = typeof cfg.opacity === 'number' ? cfg.opacity : 1;
    if (document.documentElement) {
      document.documentElement.style.opacity = String(op);
    } else {
      document.addEventListener('DOMContentLoaded', () => {
        document.documentElement.style.opacity = String(op);
      }, { once: true });
    }
  }

  applyPetOpacity(cache.config);

  listen('pet:config', cfg => {
    if (cfg && typeof cfg === 'object') {
      cache.config = cfg;
      applyPetOpacity(cfg);
    }
  });
  listen('pet:skin-cache', skin => {
    cache.skin = skin || null;
  });
  listen('ui:theme-changed', theme => {
    if (cache.config) cache.config.skinUi = theme;
  });
  listen('settings:skins-changed', text => {
    if (typeof text === 'string') cache.skins = text;
  });
  listen('menu:items', items => {
    if (Array.isArray(items)) cache.menuItems = items;
  });
  listen('input:status-changed', status => {
    if (status && typeof status === 'object') cache.inputStatus = status;
  });
  listen('pet:headphone-state', hp => {
    if (hp && typeof hp === 'object') cache.headphoneState = hp;
  });

  window.petAPI = {
    getConfig: () => cache.config || {},
    getSkin: () => {
      const id = (cache.config && cache.config.skinId) || '';
      if (!id) return null;
      if (cache.skin && cache.skin.id === id) return cache.skin;
      try {
        const raw = JSON.parse(cache.skins || '{}');
        const list = Array.isArray(raw.skins) ? raw.skins : [];
        return list.find(s => s && s.id === id) || null;
      } catch (_) {
        return null;
      }
    },
    getSkins: () => cache.skins || '',
    saveSkins: text => {
      cache.skins = String(text || '');
      invoke('skin_save_skins', { text: cache.skins });
    },
    openSkinEditor: baseId => invoke('skin_open_editor', { baseId: baseId || '' }),
    wearSkin: id => invoke('skin_wear', { id: id || '' }),
    skinRemoved: id => invoke('skin_removed', { id: id || '' }),
    onConfig: cb => listen('pet:config', cb),
    onGlobalKey: cb => listen('pet:global-key', cb),
    onGlobalMouse: cb => listen('pet:global-mouse', cb),
    onSecretState: cb => listen('pet:secret-state', cb),
    // 光标在桌宠窗口里的位置（窗口正穿透时主进程每 ~33ms 推一次）——
    // 渲染进程靠它判断「光标下面有没有东西」，再把结果报回去。
    onCursor: cb => listen('pet:cursor', cb),
    // 「光标下面有东西」→ 窗口别穿透；没有 → 150ms 后恢复穿透。
    setHit: on => invoke('pet_hit', { hit: !!on }),
    // AI 编程伴侣：Claude Code 的 hook 报上来的状态
    // （干活 / 思考 / 等你确认 / 出错 / 干完了）。
    onAgentState: cb => listen('agent:state', cb),
    // 点气泡 → 把那个会话的窗口提到前台（「带路」）。返回 { ok, reason }。
    jumpToAgent: sessionId => invoke('agent_jump', { sessionId: String(sessionId || '') }),
    // 驻留气泡里跳不过去的条目（会话已经关了）：点一下打开设置页的收件箱去结掉。
    openInbox: () => invoke('inbox_open'),
    // 收件箱（驻留气泡）：启动时拉一次快照，之后变化靠 agent:inbox 推。
    inboxList: () => invokeForResult('inbox_list'),
    // 跳过去了 → 结掉（how = 'jumped'）。
    inboxResolve: (id, how) => invokeForResult('inbox_resolve', { id: String(id || ''), how: String(how || '') }),
    onInbox: cb => listen('agent:inbox', p => cb(p || {})),
    getHeadphoneState: () => cache.headphoneState || null,
    onHeadphoneState: cb => listen('pet:headphone-state', cb),
    openSettings: () => invoke('pet_open_settings'),
    saveUiTheme: theme => invoke('settings_save_ui_theme', { theme }),
    onUiThemeChanged: cb => listen('ui:theme-changed', cb),
    showContextMenu: (x, y) => invoke('pet_show_context_menu', { x, y }),
    setIgnoreMouse: ignore => invoke('pet_ignore_mouse', { ignore: !!ignore }),
    drag: (dx, dy) => invoke('pet_drag', { dx, dy }),
    setDragging: on => invoke('pet_dragging', { on: !!on }),
    // 窗口该不该显示 —— 主进程裁决（用户隐藏 / 暂停监听 / 全屏退让）。
    onVisibility: cb => listen('pet:visibility', cb),
    // 前台程序变了：是不是全屏、是不是游戏 / CAD、是不是带反作弊的游戏。
    onPower: cb => listen('pet:power', cb),
    // 气泡栈占了多高 → 让主进程把窗口往上加高（最多 240px），气泡走了再收回去。
    setHeadroom: height => invoke('pet_headroom', { height: Number(height) || 0 }),
    // MCP 触发的动作（happy / pet / angry / …）。
    onAction: cb => listen('pet:action', cb),
    quit: () => invoke('pet_quit'),
    debug: message => invoke('pet_renderer_log', { message: String(message || '') }),
    // 启动自检（C2 冒烟测试）：kind = 'ready' | 'error'，不受 debug 开关影响。
    smoke: (kind, detail) => invoke('pet_smoke', { kind: String(kind || ''), detail: String(detail || '') }),
  };

  window.settingsAPI = {
    getConfig: () => cache.config || {},
    saveConfig: config => invoke('settings_save_config', { next: config }),
    // 校验一个快捷键写法。
    //
    // ⚠️ 规则在 Rust 那边（src-tauri/src/hotkey.rs），
    //    前端**不实现**任何解析 —— 两份规则迟早跑偏。
    // 返回 { ok, canonical, reason }。
    validateHotkey: raw => invokeForResult('settings_validate_hotkey', { raw: String(raw || '') }),
    setLanguage: language => invoke('settings_set_language', { language }),
    saveUiTheme: theme => invoke('settings_save_ui_theme', { theme }),
    // 桌具配色（键帽 / 键托 / 鼠标身）。
    //
    // ⚠️ 走独立命令 settings_save_desk，不用 saveConfig ——
    //   saveConfig 的语义是「设置页保存完毕，关掉设置窗口」。
    //   用户正拖着色板呢，窗口被自己关了。
    saveDesk: desk => {
      // 排队发，别让几次改动在主进程那边乱序到达（见 deskQueue 的注释）。
      deskQueue = deskQueue.then(() => invoke('settings_save_desk', { next: desk || {} }));
      return deskQueue;
    },
    onUiThemeChanged: cb => listen('ui:theme-changed', cb),
    close: () => invoke('settings_close'),
    resetPosition: () => invoke('settings_reset_position'),
    getInputStatus: () => cache.inputStatus || {},
    // 权限状态变了就通知设置页重画提示 ——
    // 用户在「系统设置」里把开关打开之后，页面上的「需要授权」要立刻消失，
    // 不然他会以为没生效。
    onInputStatusChanged: cb => listen('input:status-changed', st => cb(st || {})),
    openInputPermissionSettings: () => invoke('input_open_permission_settings'),
    openSkinEditor: baseId => invoke('skin_open_editor', { baseId: baseId || '' }),
    openDemo: () => invoke('pet_open_demo'),
    onSkinsChanged: cb => listen('settings:skins-changed', () => cb()),
    // ---- AI 编程伴侣（Claude Code）----
    //
    // ⚠ 装 hook 是**用户的决定** —— 绝不自动装。
    //   agent_status 报告：装没装、装在哪个文件、当前状态、正在跑几个会话；
    //   reason 是机器可读代号（翻译在 settings.js 的 ERROR_TEXT 里）。
    // ⚠ 这三个是「返回值本身就是答案」的调用，所以用 invokeForResult ——
    //   失败要把错误抛给设置页显示，不吞掉。
    agentStatus: () => invokeForResult('agent_status'),
    agentInstallHook: target => invokeForResult('agent_install_hook', { target: target || null }),
    agentUninstallHook: target => invokeForResult('agent_uninstall_hook', { target: target || null }),
    // 「复制提示词」：把别的客户端（Cursor / Antigravity / Copilot）该怎么配写给 AI 看。
    agentPromptForAi: lang => invokeForResult('agent_prompt_for_ai', { lang: lang || 'zh' }),
    // ---- 收件箱 / 账本（后端 ledger.rs；收件箱从账本推导，不另存一份）----
    inboxList: () => invokeForResult('inbox_list'),
    inboxResolve: (id, how) => invokeForResult('inbox_resolve', { id: String(id || ''), how: String(how || '') }),
    onInbox: cb => listen('agent:inbox', p => cb(p || {})),
    ledgerList: () => invokeForResult('ledger_list'),
    ledgerClear: () => invokeForResult('ledger_clear'),
    // 收件箱里的「跳过去」：跟桌宠气泡点一下是同一件事。
    agentJump: sessionId => invokeForResult('agent_jump', { sessionId: String(sessionId || '') }),
    // ---- 收件箱 / 账本（后端 ledger.rs；收件箱从账本推导，不另存一份）----
    inboxList: () => invokeForResult('inbox_list'),
    // 用户在设置页说「结掉了」。how 只认后端白名单里的代号：handled。
    inboxResolve: (id, how) => invokeForResult('inbox_resolve', { id: String(id || ''), how: String(how || '') }),
    onInbox: cb => listen('agent:inbox', p => cb(p || {})),
    ledgerList: () => invokeForResult('ledger_list'),
    ledgerClear: () => invokeForResult('ledger_clear'),
    // 收件箱里的「跳过去」：跟桌宠气泡点一下是同一件事（返回 { ok, reason }）。
    agentJump: sessionId => invoke('agent_jump', { sessionId: String(sessionId || '') }),
    // 显示器列表（多显示器绑定用）。
    getMonitors: () => invokeForResult('settings_monitors'),
    // 现在是不是管理员身份、这台机器支不支持「管理员重启」。
    getElevatedStatus: () => invokeForResult('settings_elevated_status'),
    // 以管理员身份重启（Windows）；成功的话本进程会自己退出。
    relaunchAdmin: () => invokeForResult('settings_relaunch_admin'),
    // MCP 服务端：开着没有、地址和令牌是多少（设置页显示令牌，好让用户贴进客户端配置）。
    getMcpStatus: () => invokeForResult('settings_mcp_status'),
    // macOS：重装一遍输入钩子（换了授权、或者接了 Karabiner 之后）。
    reconnectInput: () => invoke('input_reconnect'),
    // macOS：键盘监听的诊断信息（两种授权 + 见过的键盘类型）。
    getInputDiagnostic: () => invokeForResult('input_diagnostic'),
    // macOS：重置本 app 的「输入监控 / 辅助功能」授权。
    resetInputPermissions: () => invokeForResult('input_reset_permissions'),
    // macOS：进入 / 退出「按下你想改的那颗键」的学习模式。
    learnModifier: on => invoke('input_learn_modifier', { on: !!on }),
    // 刚才学到的那颗物理修饰键 + 它所在的键盘类型号。
    getLearnedModifier: () => invokeForResult('input_learned'),
    onLearnedModifier: cb => listen('input:learned', () => cb()),
    // 把渲染进程实际用的语言报给主进程（设置页切到「跟随系统」时用）。
    reportLanguage: lang => invoke('ui_report_language', { language: String(lang || '') }),
    // ---- 自动更新 ----
    //
    // ⚠️ 检查更新**只在用户点了按钮之后**才发生 ——
    //   小叽是常驻桌宠，开机就联网问版本号太吵了。
    getAppVersion: () => cache.appVersion || '',
    checkUpdate: () => invokeForResult('updater_check'),
    installUpdate: () => invokeForResult('updater_install'),
    onUpdateProgress: cb => listen('updater:progress', p => cb(p || {})),
    // 设置页已经被开着了的时候，托盘里的「检查更新」要把这件事送进来。
    onOpen: cb => {
      if (cache.openPayload) {
        const p = cache.openPayload;
        cache.openPayload = null;
        queueMicrotask(() => cb(p));
      }
      listen('settings:open', payload => cb(payload || {}));
    },
    getSkins: () => cache.skins || '',
    saveSkins: text => {
      cache.skins = String(text || '');
      invoke('skin_save_skins', { text: cache.skins });
    },
    wearSkin: id => invoke('skin_wear', { id: id || '' }),
    skinRemoved: id => invoke('skin_removed', { id: id || '' }),
  };

  window.skinEditorAPI = {
    getConfig: () => cache.config || {},
    saveConfig: config => invoke('skin_editor_save_config', { next: config }),
    onUiThemeChanged: cb => listen('ui:theme-changed', cb),
    getSkins: () => cache.skins || '',
    saveSkins: text => {
      cache.skins = String(text || '');
      invoke('skin_save_skins', { text: cache.skins });
    },
    wearSkin: id => invoke('skin_wear', { id: id || '' }),
    skinRemoved: id => invoke('skin_removed', { id: id || '' }),
    skinsChanged: () => invoke('skin_changed'),
    onOpen: cb => {
      if (cache.openPayload) {
        const p = cache.openPayload;
        cache.openPayload = null;
        queueMicrotask(() => cb(p));
      }
      listen('skin-editor:open', payload => cb(payload || {}));
    },
    close: () => invoke('skin_editor_close'),
  };

  window.menuAPI = {
    // 渲染进程量好菜单面板的实际大小之后报给主进程，主进程把菜单窗口改成这个尺寸。
    setSize: (width, height) => invoke('menu_resize', { width: Number(width), height: Number(height) }),
    onItems: cb => listen('menu:items', items => cb(items || [])),
    getItems: () => cache.menuItems || [],
    requestItems: cb => {
      invoke('menu_get_items').then(items => {
        if (Array.isArray(items)) {
          cache.menuItems = items;
          cb(items);
        }
      });
    },
    pick: action => invoke('menu_pick', { action }),
    close: () => invoke('menu_close'),
    onUiThemeChanged: cb => listen('ui:theme-changed', cb),
  };

  // 「跟随系统」：渲染进程知道浏览器的语言，主进程不知道（它只能读环境变量，
  // 在 macOS 上还经常是错的）。所以每个窗口启动时都报一次 ——
  // 托盘和窗口标题才能用对语言。菜单窗口每次都建，所以一定有人报。
  try {
    if (cache.config && cache.config.language === 'auto') {
      invoke('ui_report_language', { language: String(navigator.language || '') });
    }
  } catch (_) {
    /* 报不上就用主进程自己猜的那个 */
  }
})();
