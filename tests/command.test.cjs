const { test } = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const { setImmediate: tick } = require("node:timers/promises");

const bundle = fs.readFileSync("dist/send-clipboard.js", "utf8");
const devices = ["Phone", "Laptop"].map((alias, i) => ({
  alias, ip: "192.168.0." + (i + 2), fingerprint: String(i).repeat(64),
}));

async function command({ prefs = {}, list = devices, kind = "text", reply, cache = "broken" } = {}) {
  const state = [], sent = [], notices = [], hud = [];
  let index, effect;
  const react = {
    useState(initial) {
      const i = index++;
      if (!(i in state)) state[i] = initial;
      return [state[i], value => { state[i] = value; }];
    },
    useRef(value) { return state[index++] ??= { current: value }; },
    useEffect(fn) { effect = fn; },
  };
  const api = {
    environment: { assetsPath: "/assets" }, getPreferenceValues: () => prefs,
    LocalStorage: { getItem: async () => cache, setItem: async () => {} },
    showToast: notice => notices.push(notice), showHUD: title => hud.push(title),
    Action: {}, Icon: {}, List: {}, Color: {}, Toast: { Style: { Success: "ok", Failure: "fail" } },
  };
  const execFile = (binary, args, opts, callback) => {
    assert.equal(binary, "/assets/localsend-helper");
    if (args[0] === "send") {
      sent.push(args);
      return Promise.resolve(reply?.(sent.length) ?? { ok: true, detail: "text" })
        .then(value => callback(null, JSON.stringify(value)));
    }
    callback(null, JSON.stringify(args[0] === "clipboard" ? { kind, revision: 17 } : { devices: list, selfAlias: "Mac" }));
  };
  const jsx = (_, props) => props;
  const modules = { react, "react/jsx-runtime": { jsx, jsxs: jsx }, "@raycast/api": api,
    child_process: { execFile }, path: require("node:path") };
  const context = { module: {}, require: id => modules[id], setTimeout, clearTimeout };
  vm.runInNewContext(bundle, context);
  const render = () => { index = 0; return context.module.exports.default(); };
  render();
  effect();
  await tick();
  const items = () => render().children[1].children;
  const actions = () => items()[0].actions.children.filter(Boolean);
  return { render, items, actions, notices, hud, sent };
}

test("selected peer, revision and port reach the helper exactly once", async () => {
  const ui = await command({ prefs: { port: "53318" } });
  const send = ui.actions()[0].onAction;
  await Promise.all([send(), send()]);
  assert.equal(ui.sent.length, 1);
  assert.deepEqual([...ui.sent[0]], ["send", "--ip", devices[0].ip, "--port", "53318",
    "--fingerprint", devices[0].fingerprint, "--alias", "Mac", "--revision", "17"]);
  assert.equal(ui.hud.length, 1);
});

test("partial multi-device failure keeps the launcher open", async () => {
  const ui = await command({ reply: n => n === 2 ? { ok: false, error: "Busy" } : { ok: true } });
  await ui.actions()[1].onAction();
  assert.equal(ui.sent.length, 2);
  assert.equal(ui.hud.length, 0);
  assert.match(ui.notices[0].title, /1\/2/);
  assert.match(ui.notices[0].message, /Laptop: Busy/);
});

test("late rejection never becomes success", async () => {
  let resolve;
  const ui = await command({ reply: () => new Promise(r => { resolve = r; }) });
  const sending = ui.actions()[0].onAction();
  await new Promise(r => setTimeout(r, 1250));
  assert.equal(ui.items()[0].accessories[0].tag.value, "Awaiting confirmation");
  assert.equal(ui.render().isLoading, false);
  resolve({ ok: false, error: "Declined" });
  await sending;
  assert.equal(ui.hud.length, 0);
  assert.equal(ui.notices[0].style, "fail");
});

test("empty clipboard and stale cache cannot send", async () => {
  for (const kind of ["empty", "missing"]) {
    const ui = await command({ kind });
    assert.equal(ui.actions()[0].title, "Refresh");
  }
  const ui = await command({ list: [], cache: JSON.stringify(devices) });
  assert.equal(ui.items().length, 0);
  assert.equal(ui.render().children[0].title, "No devices found");
});

test("invalid port and close preference", async () => {
  const bad = await command({ prefs: { port: "65536" } });
  assert.match(bad.render().children[0].description, /Invalid/);
  const ui = await command({ prefs: { closeAfterSend: false } });
  await ui.actions()[1].onAction();
  assert.equal(ui.hud.length, 0);
  assert.equal(ui.notices[0].style, "ok");
});
