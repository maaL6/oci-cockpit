// The real page in a hidden Chrome, with a fake Rust side. No server, no network.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { readFile, mkdir } from "node:fs/promises";
import { extname, join } from "node:path";
import { chromium } from "playwright-core";

const UI = new URL("../ui/", import.meta.url).pathname;
const OUT = new URL("./out/", import.meta.url).pathname;
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css" };
let browser;
before(async () => {
  await mkdir(OUT, { recursive: true });
  browser = await chromium.launch({ channel: "chrome", headless: true });
});
after(() => browser.close());

const ticket = (number, status, extra = {}) => ({ number, title: `Sample ticket ${number}`, status, mine: true, item_id: "I", prs: [], ...extra });
const detail = (number, extra = {}) => ({
  ticket: ticket(number, "🏃 In progress", extra.ticket), branches: [`${number}-sample`], label: "Start", effects: [], session: "none", ...extra, ...(extra.ticket ? { ticket: ticket(number, "🏃 In progress", extra.ticket) } : {}),
});
const SECTIONS = [
  { status: "🥊 To check KO", primary: true, tickets: [ticket(6301, "🥊 To check KO")] },
  { status: "🏃 In progress", primary: true, tickets: [ticket(6202, "🏃 In progress")] },
  { status: "🎁 Anybody can take", primary: false, tickets: [ticket(6151, "🎁 Anybody can take", { mine: false }), ticket(6071, "🎁 Anybody can take", { mine: false })] },
];
const ENV = { docker: true, container: true, app: true, git: { branch: "6202-sample", dirty: [] } };

/** `answers[cmd]`: list of replies used in order, the last one repeats. `{ fail }` rejects, `{ steps, value }` sends steps. */
async function open(answers = {}, viewport = { width: 1440, height: 900 }) {
  const page = await browser.newPage({ viewport, colorScheme: answers.scheme ?? "light" });
  if (answers.clock) await page.clock.install();
  if (answers.hidden) await page.addInitScript(() => {
    window.pageHidden = true;
    Object.defineProperty(document, "hidden", { get: () => window.pageHidden });
  });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.addInitScript((answers) => {
    window.calls = [];
    window.channels = {};
    class Channel { onmessage = () => {}; }
    const invoke = async (cmd, args = {}) => {
      window.calls.push({ cmd, args: JSON.parse(JSON.stringify(args)) });
      for (const [name, value] of Object.entries(args)) if (value instanceof Channel) window.channels[name] = value;
      const list = answers[cmd] ?? [null];
      const reply = list.length > 1 ? list.shift() : list[0];
      if (reply?.wait) await new Promise((done) => setTimeout(done, reply.wait));
      if (reply?.fail) throw { command: "gh api graphql", message: reply.fail };
      if (reply?.steps) {
        for (const s of reply.steps) args.onStep.onmessage(s);
        if (reply.stepFail) throw { command: "docker exec git pull", message: reply.stepFail };
        return reply.value;
      }
      return reply;
    };
    window.__TAURI__ = { core: { invoke, Channel } };
  }, {
    boot: [{ missing: [], configError: null }], list_tickets: [SECTIONS], live_sessions: [[[6202, false]]], env_status: [ENV],
    status_options: [["▶ Todo", "🥊 To check KO", "🏃 In progress", "👤👤 Pair review", "🔍 To check", "🎩 PO check"]],
    ticket_detail: [detail(6202)], term_attach: [1], ...answers,
  });
  await page.route("http://cockpit.test/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    const file = join(UI, path === "/" ? "index.html" : path);
    const body = await readFile(file).catch(() => null);
    return body ? route.fulfill({ body, contentType: TYPES[extname(file)] ?? "text/plain" }) : route.fulfill({ status: 404 });
  });
  await page.goto("http://cockpit.test/");
  page.done = async () => { assert.deepEqual(errors, []); await page.close(); };
  page.calls = (cmd) => page.evaluate((c) => window.calls.filter((x) => x.cmd === c).map((x) => x.args), cmd);
  return page;
}
const pick = (page, number) => page.locator(`[data-ticket="${number}"]`).click();
const see = (page, text) => page.getByText(text, { exact: false }).first().waitFor({ timeout: 3000 });

test("groups_and_collapsed_sections", async () => {
  const page = await open();
  await page.locator('[data-ticket="6301"]').waitFor();
  assert.equal(await page.locator('[data-ticket="6151"]').isVisible(), false);
  await page.getByText("🎁 Anybody can take").click();
  assert.equal(await page.locator('[data-ticket="6151"]').isVisible(), true);
  assert.match(await page.locator('[data-ticket="6202"]').getAttribute("class"), /live/);
  await page.done();
});

test("title_is_text_not_html", async () => {
  const title = '<img src=x onerror="window.hacked=1">';
  const evil = [{ status: "▶ Todo", primary: true, tickets: [ticket(1, "▶ Todo", { title })] }];
  const page = await open({ list_tickets: [evil], ticket_detail: [detail(1, { ticket: { title } })] });
  await pick(page, 1);
  await page.locator("h1", { hasText: title }).waitFor();
  assert.equal(await page.evaluate(() => window.hacked), undefined);
  await page.done();
});

test("keeps_list_when_refresh_fails", async () => {
  const page = await open({ list_tickets: [SECTIONS, { fail: "HTTP 401: Bad credentials" }, SECTIONS] });
  await page.locator('[data-ticket="6301"]').waitFor();
  await page.getByRole("button", { name: "Refresh tickets" }).click();
  await see(page, "HTTP 401: Bad credentials");
  assert.equal(await page.locator('[data-ticket="6301"]').isVisible(), true);
  await page.getByRole("button", { name: "Retry" }).click();
  await page.getByText("HTTP 401").waitFor({ state: "detached" });
  await page.done();
});

test("open_any_number", async () => {
  const page = await open({ ticket_detail: [detail(6205, { ticket: { mine: false } })] });
  await page.getByLabel("Open ticket number").fill("#6205");
  await page.keyboard.press("Enter");
  await see(page, "Sample ticket 6205");
  assert.deepEqual(await page.calls("ticket_detail"), [{ number: 6205 }]);
  await page.done();
});

test("dirty_dialog_lists_files", async () => {
  const page = await open({ start_ticket: [{ kind: "dirty", files: [" M server/a.js", "?? notes.txt"] }] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Start" }).click();
  await see(page, "server/a.js");
  await see(page, "notes.txt");
  await page.screenshot({ path: join(OUT, "dirty.png") });
  await page.done();
});

test("other_sessions_dialog_retries_with_flag", async () => {
  const page = await open({ start_ticket: [{ kind: "other_sessions", numbers: [620] }, { kind: "ready" }] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Start" }).click();
  await see(page, "#620");
  await page.getByRole("button", { name: "Change branch anyway" }).click();
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "start_ticket").length === 2);
  const [first, second] = await page.calls("start_ticket");
  assert.equal(first.request.allow_other_sessions, false);
  assert.equal(second.request.allow_other_sessions, true);
  await page.done();
});

test("choose_branch_retries_with_branch", async () => {
  const page = await open({ start_ticket: [{ kind: "choose_branch", branches: ["6202-a", "6202-b"] }, { kind: "ready" }] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Start" }).click();
  await page.getByRole("button", { name: "6202-b" }).click();
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "start_ticket").length === 2);
  assert.equal((await page.calls("start_ticket"))[1].request.branch, "6202-b");
  await page.done();
});

test("failed_step_shows_message_and_retry", async () => {
  const steps = [{ step: "container", state: "done", note: "" }, { step: "branch", state: "failed", note: "fatal: Not possible to fast-forward" }];
  const page = await open({ start_ticket: [{ steps, stepFail: "fatal: Not possible to fast-forward" }, { kind: "ready" }] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Start" }).click();
  await see(page, "Not possible to fast-forward");
  await page.screenshot({ path: join(OUT, "failed.png") });
  await page.getByRole("button", { name: "Retry" }).click();
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "start_ticket").length === 2);
  await page.done();
});

test("status_change_sends_what_was_shown", async () => {
  const page = await open({ change_status: [{ kind: "changed" }] });
  await pick(page, 6202);
  await page.getByLabel("Move to").selectOption("👤👤 Pair review");
  await page.waitForFunction(() => window.calls.some((c) => c.cmd === "change_status"));
  assert.deepEqual(await page.calls("change_status"), [{ number: 6202, expected: "🏃 In progress", target: "👤👤 Pair review" }]);
  await page.done();
});

test("status_conflict_shows_current_status", async () => {
  const page = await open({ change_status: [{ kind: "conflict", current: "🔍 To check" }] });
  await pick(page, 6202);
  await page.getByLabel("Move to").selectOption("👤👤 Pair review");
  await see(page, "already moved to 🔍 To check");
  await page.done();
});

test("switching_ticket_disposes_previous_terminal", async () => {
  const page = await open({ ticket_detail: [detail(6202, { session: "live" }), detail(6301, { session: "live" })], term_attach: [1, 2] });
  await pick(page, 6202);
  await page.waitForFunction(() => window.calls.some((c) => c.cmd === "term_attach"));
  await pick(page, 6301);
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "term_attach").length === 2);
  assert.deepEqual(await page.calls("term_close"), [{ id: 1 }]);
  assert.equal(await page.locator(".xterm").count(), 1);
  await page.done();
});

test("keys_reach_the_session", async () => {
  const page = await open({ ticket_detail: [detail(6202, { session: "live" })] });
  await pick(page, 6202);
  await page.locator(".xterm").click();
  await page.keyboard.type("hé");
  await page.keyboard.press("Shift+Enter");
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "term_write").map((c) => c.args.data).join("").endsWith("\u001b\r"));
  assert.equal((await page.calls("term_write")).map((c) => c.data).join(""), "hé\u001b\r");
  await page.done();
});

test("ended_session_offers_resume", async () => {
  const page = await open({ ticket_detail: [detail(6202, { session: "live" }), detail(6202, { session: "resumable" })], open_session: [null] });
  await pick(page, 6202);
  await page.waitForFunction(() => window.channels.onExit);
  await page.evaluate(() => window.channels.onExit.onmessage(null));
  await page.getByRole("button", { name: "Resume" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.cmd === "open_session"));
  assert.deepEqual(await page.calls("open_session"), [{ number: 6202, fresh: false }]);
  await page.done();
});

test("warns_when_code_is_on_another_branch", async () => {
  const page = await open({ env_status: [{ ...ENV, git: { branch: "6301-other", dirty: [" M a.js"] } }], ticket_detail: [detail(6202, { session: "live" })] });
  await pick(page, 6202);
  await see(page, "The code is on 6301-other");
  await page.getByRole("button", { name: "Start" }).waitFor();
  await page.done();
});

test("missing_tool_is_named", async () => {
  const page = await open({ boot: [{ missing: ["tmux"], configError: null }] });
  await see(page, "tmux");
  await page.done();
});

test("sends_the_effects_that_were_shown", async () => {
  const page = await open({ ticket_detail: [detail(6202, { label: "Start (→ In progress)", effects: ["→ In progress"] })], start_ticket: [{ kind: "changed", label: "Start (create branch)" }] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Start (→ In progress)" }).click();
  await see(page, "changed on GitHub");
  assert.deepEqual((await page.calls("start_ticket"))[0].request.shown, ["→ In progress"]);
  await page.done();
});

test("status_failure_is_shown_after_leaving_the_ticket", async () => {
  const page = await open({ ticket_detail: [detail(6202), detail(6301)], change_status: [{ wait: 400, fail: "HTTP 502" }] });
  await pick(page, 6202);
  await page.getByLabel("Move to").selectOption("👤👤 Pair review");
  await pick(page, 6301);
  await page.locator("dialog", { hasText: "6202" }).waitFor({ timeout: 3000 });
  await page.locator("dialog", { hasText: "HTTP 502" }).waitFor({ timeout: 3000 });
  await page.done();
});

test("status_menu_comes_back_after_an_offline_start", async () => {
  const page = await open({ status_options: [{ fail: "offline" }, { fail: "offline" }, ["🏃 In progress", "👤👤 Pair review"]] });
  await pick(page, 6202);
  await page.getByRole("button", { name: "Refresh tickets" }).click();
  await page.getByLabel("Move to").waitFor({ timeout: 3000 });
  await page.done();
});

test("crashed_session_offers_resume_by_itself", async () => {
  const page = await open({ clock: true, live_sessions: [[[6202, false]], [[6202, false]], [[6202, true]]], ticket_detail: [detail(6202, { session: "live" }), detail(6202, { session: "dead" })] });
  await pick(page, 6202);
  await page.locator(".xterm").waitFor({ timeout: 3000 });
  for (let i = 0; i < 4; i++) await page.clock.runFor(10_100);
  await page.getByRole("button", { name: "Resume" }).waitFor({ timeout: 3000 });
  await page.done();
});

test("open_menu_survives_a_background_refresh", async () => {
  const page = await open({ clock: true });
  await pick(page, 6202);
  await page.getByLabel("Move to").evaluate((menu) => { menu.dataset.same = "yes"; });
  await page.clock.runFor(130_000);
  await page.waitForFunction(() => window.calls.filter((c) => c.cmd === "list_tickets").length >= 2, null, { timeout: 3000 });
  assert.equal(await page.getByLabel("Move to").getAttribute("data-same"), "yes");
  await page.done();
});

test("sessions_outside_the_groups_stay_reachable", async () => {
  const page = await open({ live_sessions: [[[6202, false], [5555, false]]] });
  await page.locator('[data-ticket="5555"]').waitFor({ timeout: 3000 });
  await page.done();
});

test("opened_behind_other_windows_loads_then_refreshes_when_shown", async () => {
  const page = await open({ hidden: true });
  await page.locator('[data-ticket="6301"]').waitFor({ timeout: 3000 });
  const before = (await page.calls("env_status")).length;
  await page.evaluate(() => { window.pageHidden = false; document.dispatchEvent(new Event("visibilitychange")); });
  await page.waitForFunction((n) => window.calls.filter((c) => c.cmd === "env_status").length > n, before, { timeout: 3000 });
  await page.done();
});

test("screenshots", async () => {
  for (const [name, scheme, viewport] of [["light", "light", undefined], ["dark", "dark", undefined], ["small", "dark", { width: 1000, height: 700 }]]) {
    const page = await open({ scheme, ticket_detail: [detail(6202, { session: "live", ticket: { prs: [{ number: 6566, branch: "6202-sample" }] } })] }, viewport);
    await pick(page, 6202);
    await page.waitForFunction(() => window.channels.onData);
    await page.evaluate(() => {
      const text = "\x1b[1;33m✻\x1b[0m Welcome to Claude Code\r\n\r\n> Đọc ticket #6202 cùng toàn bộ bình luận\r\n\r\n\x1b[32m●\x1b[0m I will read the ticket first.\r\n";
      window.channels.onData.onmessage(new TextEncoder().encode(text).buffer);
    });
    await page.waitForTimeout(200);
    await page.screenshot({ path: join(OUT, `${name}.png`) });
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight);
    assert.equal(overflow, false, `${name} overflows`);
    await page.done();
  }
});
