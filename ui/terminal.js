// One xterm.js view on one tmux session.
import { Terminal } from "./vendor/xterm.mjs";
import { FitAddon } from "./vendor/addon-fit.mjs";

const { invoke, Channel } = window.__TAURI__.core;
const THEME = {
  background: "#0f2224", foreground: "#dbe7e4", cursor: "#f0b13c", cursorAccent: "#0f2224", selectionBackground: "#2f5a5c",
  black: "#17302f", red: "#ef7f6d", green: "#7ccb93", yellow: "#f0b13c", blue: "#7fb6e6", magenta: "#cfa0dc", cyan: "#6fcbc6", white: "#dbe7e4",
  brightBlack: "#7d9896", brightRed: "#ff9d8c", brightGreen: "#9be0ae", brightYellow: "#ffcb66", brightBlue: "#a2cdf2", brightMagenta: "#e2bdec", brightCyan: "#96e0dc", brightWhite: "#ffffff",
};

export function attachTerminal(host, number, { onExit, onError }) {
  const term = new Terminal({
    theme: THEME, fontFamily: '"SF Mono", Menlo, monospace', fontSize: 13, lineHeight: 1.15,
    macOptionClickForcesSelection: true, scrollback: 0, allowProposedApi: false,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(host);
  fit.fit();

  let id = null;
  let closed = false;
  let early = "";
  const send = (data) => {
    if (closed) return;
    if (id === null) early += data;
    else invoke("term_write", { id, data }).catch(() => {});
  };
  term.onData(send);
  // Shift+Enter is a new line in Claude Code; a plain terminal would send Enter.
  term.attachCustomKeyEventHandler((e) => {
    if (e.key !== "Enter" || !e.shiftKey) return true;
    if (e.type === "keydown") send("\u001b\r");
    e.preventDefault();
    return false;
  });
  // tmux passes selected text as OSC 52: "<target>;<base64>".
  term.parser.registerOscHandler(52, (data) => {
    const base64 = data.slice(data.indexOf(";") + 1);
    if (base64 === "?") return true;
    try {
      const text = new TextDecoder().decode(Uint8Array.from(atob(base64), (c) => c.charCodeAt(0)));
      if (text) invoke("copy_text", { text }).catch(() => {});
    } catch { /* not base64: nothing to copy */ }
    return true;
  });

  const onData = new Channel();
  onData.onmessage = (bytes) => closed || term.write(new Uint8Array(bytes));
  const exit = new Channel();
  exit.onmessage = () => closed || onExit();

  const resize = () => {
    if (closed || !host.clientWidth || !host.clientHeight) return;
    fit.fit();
    if (id !== null) invoke("term_resize", { id, cols: term.cols, rows: term.rows }).catch(() => {});
  };
  let timer;
  const observer = new ResizeObserver(() => { clearTimeout(timer); timer = setTimeout(resize, 60); });
  observer.observe(host);

  invoke("term_attach", { number, cols: term.cols, rows: term.rows, onData, onExit: exit }).then((value) => {
    if (closed) return invoke("term_close", { id: value });
    id = value;
    if (early) send(early);
    resize();
    term.focus();
  }).catch((e) => closed || onError(e));

  return {
    number,
    dispose() {
      if (closed) return;
      closed = true;
      observer.disconnect();
      clearTimeout(timer);
      if (id !== null) invoke("term_close", { id }).catch(() => {});
      term.dispose();
    },
  };
}
