// ---------------------------------------------------------------------------
// skin-store.js — where the user's own skins live.
//
// WHAT THIS IS
//
// The editor produces a skin: a palette, a set of proportions, and a handful
// of PNG images for the artwork. This module keeps those and hands them back.
//
// TWO HOSTS, ONE FORMAT
//
// The desktop app keeps them in a file under the user's data directory. The
// web version keeps them in localStorage. The format is identical — a list
// of skin objects — so the two can never drift apart, and a skin made in one
// would work in the other if the file were moved.
//
// WHY A SEPARATE FILE
//
// Because the storage differs (file vs localStorage) but the format and the
// bookkeeping do not. The list, the ids, the "which one is worn" logic and
// the merging with the built-in coats are all the same on both sides.
//
// THE FORMAT
//
//   {
//     id: 'custom_xxxx',
//     name: '我的猫',
//     fur: '#8a8f98', ...            the palette
//     shape: { headSize: 0.86, ... } the proportions
//     legs: { FL: '#...' }            per-leg overrides
//     texSize: 256,
//     textures: { body: 'data:image/png;base64,...', ... }
//   }
//
// The images are PNG data URLs. They are big — a 512×512 texture is tens of
// kilobytes of base64 — so the store keeps them as they are and lets the
// host decide how to persist them.
// ---------------------------------------------------------------------------

import { createSkins } from './skins';

/** 宿主怎么存皮肤：桌面版是磁盘文件，网页版是 localStorage。 */
export interface SkinStoreOptions {
  /** localStorage 的键名（只有 createLocalSkinStore 用）。 */
  key?: string;
  /** 读出原始 JSON 文本（没有 / 读不了就返回 null）。 */
  read?: () => string | null;
  /** 把整份 JSON 文本写回去；返回 false 表示宿主没存成。 */
  write?: (text: string) => boolean | void;
}

export function createSkinStore(options: SkinStoreOptions = {}) {
  const skins = createSkins();
  const KEY = options.key || 'littlething.skins';
  const VERSION = 1;

  // Read the raw list from the host.
  function readRaw() {
    try {
      const text = options.read ? options.read() : null;
      if (!text) return [];
      const data = JSON.parse(text);
      if (!data || !Array.isArray(data.skins)) return [];
      return data.skins;
    } catch (_) {
      // A corrupt store must not take the app down. Start over.
      return [];
    }
  }

  // Give every user skin an id of its own.
  //
  // The id is the skin's identity: it is what the picker matches on and what
  // the pet's config remembers. Two skins with the same id would fight over
  // that one slot.
  //
  // A user skin must also never carry a built-in coat's id — the picker lets
  // a user skin REPLACE a built-in one with the same id, so such a skin
  // would make the built-in coat disappear from the list.
  //
  // Older versions of the app did not enforce this, so the store may be
  // holding a skin that does. It is renamed here, and the renamed list is
  // written back so the fix sticks.
  function migrateIds(list) {
    const used = new Set(skins.COATS.map(c => c.id));
    let changed = false;
    for (const s of list) {
      if (!s || typeof s !== 'object') continue;
      let id = String(s.id || '');
      if (!id || used.has(id)) {
        let fresh = 'custom_' + Math.random().toString(36).slice(2, 8);
        while (used.has(fresh)) fresh = 'custom_' + Math.random().toString(36).slice(2, 8);
        id = fresh;
        s.id = id;
        changed = true;
      }
      used.add(id);
    }
    if (changed) writeRaw(list);
    return list;
  }

  // The list as it is on disk, with the ids fixed up.
  //
  // The migration runs once per store, not on every read: rewriting the
  // file on every single lookup would be wasteful, and the point of it is
  // to clean up an old store, not to keep checking.
  let migrated = false;
  function stored() {
    const list = readRaw();
    if (!migrated) {
      migrated = true;
      return migrateIds(list);
    }
    return list;
  }

  function writeRaw(list) {
    if (!options.write) return false;
    try {
      options.write(JSON.stringify({ version: VERSION, skins: list }));
      return true;
    } catch (_) {
      return false;
    }
  }

  // The user's skins, with the built-in ones folded in.
  //
  // The returned list is what the skin picker shows: the built-in coats
  // first, then the user's own. A user skin with the same id as a built-in
  // one replaces it — that is how "edit a built-in coat" works.
  function all() {
    const out = skins.COATS.slice();
    for (const s of stored()) {
      const norm = skins.normalizeCustom(s);
      if (!norm) continue;
      norm.custom = true;
      const i = out.findIndex(c => c.id === norm.id);
      if (i >= 0) out[i] = norm;
      else out.push(norm);
    }
    return out;
  }

  // Only the user's own skins.
  function mine() {
    return stored()
      .map(s => {
        const norm = skins.normalizeCustom(s);
        if (!norm) return null;
        norm.custom = true;
        return norm;
      })
      .filter(Boolean);
  }

  // Find a skin by id — the user's own first, then the built-in coats.
  //
  // The two are kept apart on purpose. `find` is what the editor opens with,
  // and the editor treats a user skin and a built-in coat differently: one
  // keeps its id when saved, the other becomes a new skin. Returning them
  // from one lookup would hide that difference.
  function find(id) {
    for (const s of stored()) {
      const norm = skins.normalizeCustom(s);
      if (norm && norm.id === id) return norm;
    }
    return null;
  }

  // Find a built-in coat by id.
  function findCoat(id) {
    return skins.COATS.find(c => c.id === id) || null;
  }

  // Save a skin. If one with the same id exists, it is replaced.
  function save(skin) {
    const norm = skins.normalizeCustom(skin);
    if (!norm) return null;
    norm.custom = true;

    // A user skin must never take a built-in coat's id.
    //
    // The picker merges the two lists, and a user skin with the same id
    // REPLACES the built-in one. That is how "edit my own skin" works — but
    // it also means a skin that somehow ended up with a built-in id (an old
    // version, a hand-edited file, an import) would silently delete the
    // built-in coat from the list.
    //
    // So the id is checked here, where it can still be fixed.
    if (skins.COATS.some(c => c.id === norm.id)) {
      norm.id = 'custom_' + Math.random().toString(36).slice(2, 8);
    }

    const list = stored();
    const i = list.findIndex(s => s && s.id === norm.id);
    // Keep only what the skin actually needs — the texture images are the
    // big part, and dropping the unused ones keeps the store small.
    const slim = {
      id: norm.id,
      name: norm.name,
      fur: norm.fur, patch: norm.patch, line: norm.line, eye: norm.eye,
      whisker: norm.whisker, whiskerOut: norm.whiskerOut, stripe: norm.stripe,
      inner: norm.inner, tail: norm.tail,
      patchA: norm.patchA, patchB: norm.patchB,
      runeBase: norm.runeBase, runeInk: norm.runeInk, runeGlow: norm.runeGlow,
      ink: norm.ink, browInk: norm.browInk, shade: norm.shade,
      stern: norm.stern,
      legs: norm.legs,
      shape: norm.shape,
      // The pattern flags. These decide what the built-in painter draws, so
      // dropping them costs the user their cat's markings: a tabby saved
      // and re-opened would come back plain, because `pattern` is what
      // paintCoat() reads to know it should draw the stripes at all.
      pattern: norm.pattern,
      // The three forehead marks. jiba / rune / yuanshou hide them; without
      // this flag they would reappear on a skin that is supposed to have
      // none.
      noStripes: norm.noStripes,
      // Each slot's OWN base colour.
      //
      // This is what keeps the colour pickers honest across a save: 「毛色」
      // changes the body and the head and nothing else. Without it, every
      // slot falls back to the shared palette, and the first colour change
      // after re-opening repaints the whole cat — the tail and the legs
      // change too, because they happen to derive from `fur`.
      slotBase: norm.slotBase,
      // The user's own brush strokes, kept apart from the finished artwork.
      //
      // The finished texture has base + pattern + strokes baked together.
      // The editor needs the strokes on their own layer — a colour change
      // re-derives the pattern layer and would wipe them otherwise.
      strokes: norm.strokes,
      texSize: norm.texSize || 256,
      textures: norm.textures || {},
    };
    // Do not write empty colour slots — they would just add noise.
    for (const k of Object.keys(slim)) {
      if (k === 'legs' || k === 'shape' || k === 'textures' || k === 'slotBase' || k === 'strokes') continue;
      if (slim[k] == null || slim[k] === '') delete slim[k];
    }
    if (i >= 0) list[i] = slim;
    else list.push(slim);
    writeRaw(list);
    return slim;
  }

  function remove(id) {
    const list = stored();
    const next = list.filter(s => !s || s.id !== id);
    if (next.length === list.length) return false;
    writeRaw(next);
    return true;
  }

  return {
    all, mine, find, findCoat, save, remove,
    get count() { return stored().length; },
  };
};

// ---------------------------------------------------------------------------
// A localStorage-backed store, for the web version.
// ---------------------------------------------------------------------------
export function createLocalSkinStore(key: string) {
  return createSkinStore({
    key: key || 'littlething.skins',
    read: () => {
      try { return localStorage.getItem(key || 'littlething.skins'); } catch (_) { return null; }
    },
    write: text => {
      try { localStorage.setItem(key || 'littlething.skins', text); } catch (_) { /* 存不下就算了 */ }
    },
  });
};
