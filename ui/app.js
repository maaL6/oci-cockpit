import { attachTerminal } from "./terminal.js";

const { invoke, Channel } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const TICKETS_EVERY = 120_000;
const ENV_EVERY = 10_000;
const STEPS = [["container", "Container"], ["branch", "Branch"], ["app", "O'Work"], ["status", "Status"], ["claude", "Claude"]];
const PAIR_REVIEW = "👤👤 Pair review";
const MAIN_STATUSES = ["🏃 In progress", "👤👤 Pair review", "🔍 To check"];

const state = {
  sections: null, live: new Map(), opened: new Set(), env: null, statuses: [],
  number: null, detail: null, notice: null,
  /** The last start: { number, steps, running, error, request }. One at a time, whatever ticket is shown. */
  run: null,
};
let terminal = null;

/** Builds an element. Text always goes in as text: titles come from GitHub. */
function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === false || value === null) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key === "class") node.className = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}
const button = (label, onclick, props = {}) => el("button", { type: "button", onclick, ...props }, label);
const messageOf = (e) => (typeof e === "string" ? e : e?.message ?? String(e));
function errorBox(e, retry) {
  return el("div", { class: "error", role: "alert" },
    el("p", {}, messageOf(e), e?.command ? el("code", {}, e.command) : null), retry ? button("Retry", retry) : null);
}

// ---- environment ----
function renderEnv() {
  const { env } = state;
  const lamp = (name, on, text) => el("span", { class: `lamp ${on === null ? "" : on ? "on" : "off"}` }, name, el("small", {}, text));
  const dirty = env?.git?.dirty.length ?? 0;
  $("lamps").replaceChildren(
    lamp("Container", env && env.container, !env ? "checking" : env.container ? "running" : env.docker ? "stopped" : "Docker is off"),
    lamp("O'Work", env && env.app, !env ? "checking" : env.app ? "answering" : "not answering"),
    env?.git ? button([el("b", {}, env.git.branch || "no branch"), el("small", {}, dirty ? `${dirty} uncommitted` : "clean")], () => showFiles(env.git),
      { class: `branch ${dirty ? "dirty" : ""}`, title: env.git.branch }) : "",
  );
  $("open-app").disabled = !env?.app;
}
async function refreshEnv() {
  const before = state.env?.git?.branch;
  state.env = await invoke("env_status").catch(() => state.env);
  renderEnv();
  if (state.env?.git?.branch !== before) renderTicket();
}

// ---- ticket list ----
function renderList() {
  if (!state.sections) return;
  const row = (t) => el("li", {}, el("button", {
    type: "button", "data-ticket": t.number, class: `${state.live.has(t.number) ? "live" : ""} ${t.mine ? "mine" : ""}`, title: t.title,
    "aria-current": t.number === state.number ? "true" : undefined, onclick: () => select(t.number),
  }, el("b", {}, String(t.number)), el("span", {}, t.title), t.mine && t.status === PAIR_REVIEW ? el("small", {}, "yours") : null, state.live.has(t.number) ? el("i", { title: "Claude session open" }) : null));
  const shown = new Set(state.sections.flatMap((s) => s.tickets.map((t) => t.number)));
  // A session keeps running after its ticket has left the groups.
  const others = [...state.live.keys()].filter((n) => !shown.has(n)).map((number) => ({ number, title: "Claude session", mine: true }));
  const groups = others.length ? [...state.sections, { status: "Other open sessions", primary: true, tickets: others }] : state.sections;
  $("list").replaceChildren(...(groups.length ? groups.map((s) => {
    const details = el("details", { open: s.primary || state.opened.has(s.status) },
      el("summary", {}, el("span", {}, s.status), el("small", {}, String(s.tickets.length))), el("ul", {}, s.tickets.map(row)));
    details.addEventListener("toggle", () => details.open ? state.opened.add(s.status) : state.opened.delete(s.status));
    return details;
  }) : [el("p", { class: "quiet" }, "Nothing in these groups right now.")]));
}
/** Local and cheap: follows sessions that end or crash on their own. */
async function refreshSessions() {
  const live = await invoke("live_sessions").catch(() => null);
  if (!live) return;
  const before = JSON.stringify([...state.live]);
  state.live = new Map(live);
  if (JSON.stringify([...state.live]) === before) return;
  renderList();
  const session = !state.live.has(state.number) ? null : state.live.get(state.number) ? "dead" : "live";
  const known = ["live", "dead"].includes(state.detail?.session) ? state.detail.session : null;
  if (state.detail && !state.run?.running && session !== known) loadDetail({ quiet: true });
}
function loadStatuses() {
  return invoke("status_options").then((s) => { state.statuses = s ?? []; renderTicket(); }).catch(() => {});
}
async function refreshTickets() {
  $("refresh").classList.add("busy");
  const live = refreshSessions();
  if (!state.statuses.length) loadStatuses();
  try {
    state.sections = await invoke("list_tickets");
    $("list-error").replaceChildren();
  } catch (e) {
    $("list-error").replaceChildren(errorBox(e, refreshTickets));
  }
  await live;
  $("refresh").classList.remove("busy");
  renderList();
  if (state.detail && !state.run?.running) loadDetail({ quiet: true });
}

// ---- selected ticket ----
function closeTerminal() {
  terminal?.dispose();
  terminal = null;
  $("terminal").replaceChildren();
}
function syncTerminal() {
  const session = state.detail?.session;
  const wanted = session === "live" || session === "dead";
  if (!wanted) return closeTerminal();
  if (terminal?.number === state.number) return;
  closeTerminal();
  const number = state.number;
  terminal = attachTerminal($("terminal"), number, {
    onExit: () => { closeTerminal(); if (state.number === number) loadDetail(); refreshTickets(); },
    onError: (e) => { closeTerminal(); state.notice = { error: e, retry: () => loadDetail() }; renderTicket(); },
  });
}
async function select(number) {
  if (state.number !== number) {
    closeTerminal();
    Object.assign(state, { number, detail: null, notice: null });
    renderList();
    renderTicket();
  }
  await loadDetail();
}
/** `quiet`: a background refresh. It never shows an error, and leaves the page alone when nothing changed. */
async function loadDetail({ quiet = false } = {}) {
  const number = state.number;
  if (number === null) return;
  const before = JSON.stringify(state.detail);
  try {
    const detail = await invoke("ticket_detail", { number });
    if (state.number !== number) return;
    state.detail = detail;
    if (quiet && JSON.stringify(detail) === before) return;
    if (state.notice?.error) state.notice = null;
  } catch (e) {
    if (state.number !== number || quiet) return;
    state.notice = { error: e, retry: () => loadDetail() };
  }
  renderTicket();
  syncTerminal();
}

function renderTicket() {
  const { number, detail, notice, run, env } = state;
  $("empty").hidden = number !== null;
  $("ticket").hidden = number === null;
  if (number === null) return;
  const busy = run?.running;
  const mine = run?.number === number ? run : null;
  const branch = env?.git?.branch;
  const onBranch = detail && branch !== undefined && (detail.branches.includes(branch) || branch.startsWith(`${number}-`));
  const elsewhere = detail && env?.git && !onBranch;
  const session = detail?.session;

  const actions = [];
  if (detail) {
    if (session !== "live" || elsewhere) {
      actions.push(button(busy && mine ? "Starting…" : detail.label, () => start({ number, shown: detail.effects, branch: null, allow_other_sessions: false }),
        { class: session === "resumable" && onBranch ? "" : "main", disabled: Boolean(busy) }));
    }
    if (session === "resumable" || session === "dead") {
      actions.push(button("Resume", () => openSession(false), { class: onBranch ? "main" : "", disabled: Boolean(busy), title: "Continue the last conversation for this ticket" }));
      actions.push(button("New session", () => openSession(true), { disabled: Boolean(busy), title: "Start a new conversation. The old one stays in Claude Code's history" }));
    }
    if (state.statuses.length) actions.push(statusMenu(detail.ticket));
    actions.push(button("Ticket", () => link("ticket", number), { class: "link" }));
    for (const pr of detail.ticket.prs) actions.push(button(`PR ${pr.number}`, () => link("pr", pr.number), { class: "link" }));
  }

  $("ticket").replaceChildren(
    el("div", { class: "title" }, el("span", { class: "number" }, String(number)),
      el("div", {}, el("h1", {}, detail?.ticket.title ?? (notice?.error ? "Ticket not loaded" : "Loading…")),
        el("p", { class: "status" }, detail ? detail.ticket.status ?? "Not on the board" : "", detail && !detail.ticket.mine ? el("small", {}, detail.ticket.free ? "assigned to nobody" : "assigned to someone else") : null))),
    el("div", { class: "actions" }, actions),
    ...(mine ? [checklist(mine)] : []),
    ...(elsewhere && !busy ? [el("p", { class: "caution" }, `The code is on ${branch || "no branch"}, not on this ticket. Start changes the branch.`)] : []),
    ...(session === "dead" ? [el("p", { class: "caution" }, "Claude stopped with an error. Its last screen is below.")] : []),
    ...(notice?.error ? [errorBox(notice.error, notice.retry)] : notice ? [el("p", { class: "caution", role: "status" }, notice.text)] : []),
  );
}
function checklist(run) {
  return el("div", { class: "check" },
    el("ol", {}, STEPS.map(([key, name]) => {
      const step = run.steps[key];
      return el("li", { class: step?.state ?? "waiting" }, el("b", {}, name), el("small", {}, step?.state === "failed" ? "failed" : step?.note || { running: "working", done: "done" }[step?.state] || ""));
    })),
    run.error ? errorBox(run.error, () => start(run.request)) : null);
}
function statusMenu(ticket) {
  const option = (s) => el("option", { value: s, disabled: s === ticket.status }, s);
  const others = state.statuses.filter((s) => !MAIN_STATUSES.includes(s));
  const menu = el("select", { "aria-label": "Move to", disabled: !ticket.item_id }, el("option", { value: "" }, "Move to…"),
    MAIN_STATUSES.filter((s) => state.statuses.includes(s)).map(option), el("optgroup", { label: "Other" }, others.map(option)));
  menu.value = "";
  menu.addEventListener("change", () => menu.value && moveTo(ticket, menu.value, menu));
  return menu;
}
async function moveTo(ticket, target, menu) {
  menu.disabled = true;
  const number = ticket.number;
  let notice;
  try {
    const result = await invoke("change_status", { number, expected: ticket.status, target });
    notice = result.kind === "conflict"
      ? { text: `This ticket was already moved to ${result.current ?? "no status"}. Nothing was changed.` } : { text: `Moved to ${target}.` };
  } catch (e) {
    notice = { error: e, sticky: true };
  }
  if (state.number === number) {
    await loadDetail();
    if (state.number === number) { state.notice = notice; renderTicket(); }
  } else if (notice.error || !notice.text.startsWith("Moved")) {
    // The user has moved on: a change that did not happen must still be known.
    dialog(`${number} was not moved to ${target}`, [el("p", {}, notice.text ?? messageOf(notice.error))]);
  }
  refreshTickets();
}
async function openSession(fresh) {
  const number = state.number;
  try {
    await invoke("open_session", { number, fresh });
    if (state.number === number) closeTerminal();
  } catch (e) {
    if (state.number === number) { state.notice = { error: e }; renderTicket(); }
    return;
  }
  if (state.number === number) await loadDetail();
  refreshTickets();
}
const link = (kind, number) => invoke("open_link", { kind, number }).catch((e) => { state.notice = { error: e }; renderTicket(); });

// ---- start ----
async function start(request) {
  if (state.run?.running) return;
  const { number } = request;
  const run = (state.run = { number, steps: {}, running: true, error: null, request });
  state.notice = null;
  renderTicket();
  const onStep = new Channel();
  onStep.onmessage = (e) => { run.steps[e.step] = e; if (state.number === number) renderTicket(); };
  let outcome = null;
  try {
    outcome = await invoke("start_ticket", { request, onStep });
  } catch (e) {
    run.error = e;
  }
  run.running = false;
  if (outcome && outcome.kind !== "ready" && state.run === run) state.run = null;
  if (outcome) ask(outcome, request);
  if (outcome?.kind === "changed" && state.number === number) state.notice = { text: `This ticket changed on GitHub. The button now says “${outcome.label}”. Nothing was done.` };
  refreshEnv();
  refreshTickets();
  if (state.number === number) {
    if (outcome?.kind === "ready" && terminal && state.detail?.session !== "live") closeTerminal();
    await loadDetail();
  } else renderTicket();
}
const ASK = {
  dirty: ({ files }, request) => ["Uncommitted changes", [
    el("p", {}, `Starting ${request.number} changes the branch. Commit these files or put them away first. Cockpit never does it for you.`),
    el("pre", {}, files.join("\n"))], [["Retry", request]]],
  other_sessions: ({ numbers }, request) => ["Claude is working on another ticket", [
    el("p", {}, `Starting ${request.number} changes the branch. Claude is open on: ${numbers.map((n) => `#${n}`).join(", ")}.`),
    el("p", {}, "All sessions share one code folder. If the branch changes here, it changes for them too.")],
    [["Change branch anyway", { ...request, allow_other_sessions: true }]]],
  choose_branch: ({ branches }, request) => ["Which branch?", [el("p", {}, `Several branches belong to ${request.number}.`)],
    branches.map((b) => [b, { ...request, branch: b }])],
  no_branch: (_, request) => ["No branch yet", [el("p", {}, `${request.number} is not assigned to you and has no branch, so there is nothing to check out.`)], []],
};
function ask(outcome, request) {
  if (!ASK[outcome.kind]) return;
  const [title, body, choices] = ASK[outcome.kind](outcome, request);
  dialog(title, body, choices.map(([label, next]) => [label, () => start(next)]));
}
function dialog(title, body, choices = []) {
  const box = $("dialog");
  box.replaceChildren(el("h2", {}, title), ...body, el("div", { class: "choices" },
    button(choices.length ? "Cancel" : "Close", () => box.close()), choices.map(([label, run]) => button(label, () => { box.close(); run(); }, { class: "main" }))));
  if (!box.open) box.showModal();
}
const showFiles = (git) => dialog(git.branch || "No branch", [git.dirty.length ? el("pre", {}, git.dirty.join("\n")) : el("p", {}, "No uncommitted change.")]);

// ---- boot ----
/** Repeats `work` after each run ends. The first run always happens; later ones only while the window is visible. */
function every(delay, work) {
  let timer;
  let first = true;
  const loop = async () => {
    clearTimeout(timer);
    if (first || !document.hidden) { first = false; await work(); }
    timer = setTimeout(loop, delay);
  };
  loop();
  return loop;
}
$("open-app").addEventListener("click", () => link("app", 0));
$("refresh").addEventListener("click", () => refreshTickets());
$("open-number").addEventListener("submit", (e) => {
  e.preventDefault();
  const number = Number($("number").value.trim().replace(/^#/, ""));
  if (!Number.isInteger(number) || number <= 0) return $("number").select();
  $("number").value = "";
  select(number);
});
renderEnv();
invoke("boot").then(({ missing, configError }) => {
  const problems = [missing.length && `Not found on this Mac: ${missing.join(", ")}. Install it, then restart Cockpit.`, configError && `Default prompts are used. ${configError}`];
  $("boot-error").replaceChildren(...problems.filter(Boolean).map((p) => errorBox(p)));
});
loadStatuses();
const environment = every(ENV_EVERY, () => Promise.all([refreshEnv(), refreshSessions()]));
const tickets = every(TICKETS_EVERY, refreshTickets);
let last = Date.now();
function shown() {
  if (document.hidden) return;
  environment();
  if (Date.now() - last > 15_000) { last = Date.now(); tickets(); }
}
window.addEventListener("focus", shown);
document.addEventListener("visibilitychange", shown);
