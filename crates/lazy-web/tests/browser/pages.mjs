// Pages in spaces (D55, D56) and the page editor (D57) in headless Chromium against a real server:
// what scripts/test-web.sh runs after flow.mjs. Four people: ada makes a private space with bob as
// an editor and carol as a viewer; dave is outside it. Each step prints ok or FAIL; the exit code
// is the number that failed.
import { chromium } from "playwright";
import { mkdirSync } from "node:fs";
const base = process.env.LAZY_WEB_URL ?? "http://127.0.0.1:18080";
const shots = process.env.LAZY_WEB_SHOTS ?? "/tmp/lazy-web-shots";
mkdirSync(shots, { recursive: true });
let failed = 0;
const browser = await chromium.launch({ channel: process.env.LAZY_WEB_BROWSER ?? "chromium" });
const logs = [];
async function person(name) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  page.on("console", (m) => { if (m.type() === "error") logs.push(`${name} ${m.type()}: ${m.text()}`); });
  page.on("pageerror", (e) => logs.push(`${name} pageerror: ${e.message}`));
  // Confirmations (trash, leaving with unsaved edits) are accepted.
  page.on("dialog", (d) => d.accept());
  await page.goto(base + "/web/");
  await page.waitForLoadState("networkidle");
  await page.waitForTimeout(500);
  await page.fill("input[name=username]", name);
  await page.fill("input[name=password]", "correct horse battery");
  await page.click("#signin-submit");
  await page.waitForSelector("#sidebar .conv.active", { timeout: 15000 });
  return page;
}
const step = async (label, fn) => {
  try { await fn(); console.log("ok  ", label); }
  catch (e) { failed += 1; console.log("FAIL", label, "-", e.message.split("\n")[0]); }
};
const editor = ".page-editor .cm-content";
// Chooses the option whose text names the person, whatever the case of their display name.
const pick = async (page, select, who) => {
  const value = await page.$eval(select, (el, who) =>
    [...el.options].find((o) => o.text.toLowerCase().includes(who))?.value, who);
  if (!value) throw new Error(`no ${who} in ${select}`);
  await page.selectOption(select, value);
};
// Saved after an edit: the status leaves "Saved" (unsaved, saving) and comes back to it.
const saved = async (page) => {
  await page.waitForSelector(".save-state:not(.ok)", { timeout: 2000 }).catch(() => {});
  await page.waitForSelector(".save-state.ok", { timeout: 8000 });
};
const text = (page) => page.locator(editor).innerText();
const ada = await person("ada");
const bob = await person("bob");
const carol = await person("carol");
const dave = await person("dave");
let pageUrl = "";

await step("Ada makes a private space with an editor and a viewer", async () => {
  await ada.click("[data-action=wiki][data-place=spaces]");
  await ada.click("[data-action=new-space]");
  await ada.fill("#space-form input[name=name]", "Leads");
  await ada.check("#space-form input[value=private]");
  await ada.click("#space-form button[type=submit]");
  await ada.waitForSelector("[data-form=add-member]", { timeout: 8000 });
  for (const [who, role] of [["bob", "editor"], ["carol", "viewer"]]) {
    await pick(ada, "[data-form=add-member] select[name=user]", who);
    await ada.selectOption("[data-form=add-member] select[name=role]", role);
    await ada.click("[data-form=add-member] button[type=submit]");
    await ada.locator(".member-row", { hasText: new RegExp(who, "i") }).waitFor({ timeout: 8000 });
  }
});
await step("Ada writes a page in it with the editor", async () => {
  await ada.click("[data-action=wiki][data-place=spaces]");
  await ada.locator(".space-row .space-open", { hasText: "Leads" }).click();
  await ada.locator(".hd-title", { hasText: "Leads" }).waitFor({ timeout: 8000 });
  await ada.click(".hd-side [data-action=wiki-new-page]");
  await ada.waitForSelector(editor, { timeout: 10000 });
  await ada.fill("#page-title", "Plan");
  await ada.click(editor);
  await ada.keyboard.insertText("## Steps\n\n- [ ] Draft the **plan**\n- [ ] Ship it\n\nNotes go here.");
  await saved(ada);
  if ((await ada.locator(".cm-task-box").count()) !== 2) throw new Error("no task boxes");
  if ((await text(ada)).includes("**plan**")) throw new Error("marks show off the caret line");
  pageUrl = ada.url();
  if (!pageUrl.includes("/p/")) throw new Error("no page address: " + pageUrl);
  await ada.screenshot({ path: `${shots}/40-page-editor.png` });
});
await step("Bob, an editor, opens it by its address and writes", async () => {
  await bob.goto(pageUrl);
  await bob.waitForSelector(editor, { timeout: 10000 });
  await bob.locator(editor).getByText("Notes go here").click();
  await bob.keyboard.press("End");
  await bob.keyboard.insertText(" Bob was here.");
  await saved(bob);
});
await step("Carol, a viewer, reads it but cannot write", async () => {
  await carol.goto(pageUrl);
  await carol.locator(".page-note", { hasText: "make you an editor" }).waitFor({ timeout: 10000 });
  if (!(await carol.locator(".save-state", { hasText: "Read only" }).count())) throw new Error("not read only");
  await carol.screenshot({ path: `${shots}/43-viewer.png` });
  await carol.locator("#page-preview").getByText("Bob was here").waitFor({ timeout: 5000 });
});
await step("Dave, outside the space, cannot open it", async () => {
  await dave.goto(pageUrl);
  await dave.locator(".page-note.bad", { hasText: "could not be opened" }).waitFor({ timeout: 10000 });
  await dave.click("[data-action=wiki][data-place=spaces]");
  await dave.waitForSelector(".space-list", { timeout: 5000 });
  if (await dave.locator(".space-row", { hasText: "Leads" }).count()) throw new Error("Dave sees the space");
});
await step("A save from a stale copy is a conflict, and loading theirs recovers", async () => {
  await ada.reload();
  await ada.waitForSelector(editor, { timeout: 10000 });
  await bob.reload();
  await bob.waitForSelector(editor, { timeout: 10000 });
  await ada.locator(editor).getByText("Notes go here").click();
  await ada.keyboard.press("End");
  await ada.keyboard.insertText(" Ada first.");
  await saved(ada);
  await bob.locator(editor).getByText("Notes go here").click();
  await bob.keyboard.press("End");
  await bob.keyboard.insertText(" Bob second.");
  await bob.locator(".page-note.bad", { hasText: "changed this page" }).waitFor({ timeout: 8000 });
  await bob.screenshot({ path: `${shots}/41-conflict.png` });
  await bob.click("[data-action=reload-page]");
  await bob.waitForFunction(() => !document.querySelector(".page-note.bad"), null, { timeout: 8000 });
  await saved(bob);
  const now = await text(bob);
  if (!now.includes("Ada first") || now.includes("Bob second")) throw new Error("got " + now);
});
await step("Edits not yet saved come back after a reload", async () => {
  await ada.locator(editor).getByText("Notes go here").click();
  await ada.keyboard.press("End");
  await ada.keyboard.insertText(" Kept in the browser.");
  // Before the save goes: the browser asks (accepted), and the edits stay in the browser.
  await ada.reload();
  await ada.waitForSelector(editor, { timeout: 10000 });
  await ada.locator(editor).getByText("Kept in the browser").waitFor({ timeout: 5000 });
  await saved(ada);
});
await step("A task box ticks, and stays ticked", async () => {
  await ada.locator(".cm-task-box").first().click();
  await saved(ada);
  await ada.reload();
  await ada.waitForSelector(".cm-task-box", { timeout: 10000 });
  if ((await ada.locator(".cm-task-box.on").count()) !== 1) throw new Error("not ticked after reload");
});
await step("A note for Bob reaches his inbox", async () => {
  await ada.locator(editor).getByText("Notes go here").click();
  await ada.keyboard.press("Home");
  await ada.keyboard.press("Shift+End");
  await ada.click("[data-action=page-notes]");
  await ada.click("[data-action=start-note]");
  await ada.fill(".note-form textarea", "Can you check this?");
  await pick(ada, ".note-form select[name=assignee]", "bob");
  await ada.click(".note-form button[type=submit]");
  await ada.waitForSelector(".notes .note", { timeout: 8000 });
  await ada.waitForSelector(".cm-note-mark", { timeout: 5000 });
  await bob.reload();
  await bob.locator("#sidebar [data-place=inbox] .badge").waitFor({ timeout: 10000 });
  await bob.click("[data-action=wiki][data-place=inbox]");
  await bob.locator(".inbox-row", { hasText: "Can you check this?" }).waitFor({ timeout: 8000 });
});
await step("Trashed, listed in the trash, and restored", async () => {
  await ada.click("[data-action=page-menu]");
  await ada.click("#page-menu [data-action=trash-page]");
  await ada.waitForFunction(() => !location.pathname.includes("/p/"), null, { timeout: 8000 });
  await ada.click(".wiki-tabs [data-place=trash]");
  await ada.locator(".trash-row", { hasText: "Plan" }).waitFor({ timeout: 8000 });
  await ada.click(".trash-row [data-action=restore-page]");
  await ada.locator(".trash-row", { hasText: "Plan" }).waitFor({ state: "detached", timeout: 8000 });
  await ada.click(".wiki-tabs [data-place=pages]");
  await ada.locator(".page-row", { hasText: "Plan" }).waitFor({ timeout: 8000 });
  await ada.screenshot({ path: `${shots}/42-pages.png` });
});
console.log(logs.length ? "LOGS\n" + logs.join("\n") : "no console errors");
await browser.close();
process.exit(failed + (logs.some((line) => line.includes("pageerror")) ? 1 : 0));
