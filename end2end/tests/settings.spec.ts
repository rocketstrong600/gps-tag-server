import { test, expect, type BrowserContext } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("settings the Gamemaster saves reach the game, and unsaved ones don't go unnoticed", async ({ browser }) => {
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../curse_shop_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({input: server.stdout});
    const { url, game, routes, admin, red } = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const open = async (cookies: Parameters<BrowserContext["addCookies"]>[0], route: string) => {
      const context = await browser.newContext({ viewport: { width: 375, height: 667 }, reducedMotion: "reduce" });
      contexts.push(context);
      await context.addCookies(cookies);
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.setDefaultTimeout(15000);
      await page.goto(url + route, { timeout: 30000 });
      return page;
    };
    const shot = async (page: typeof gm, name: string) => {
      if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${name}.png` });
    };

    const gm = await open(admin, `/admin/game/${game}?tab=setup`);
    const settings = gm.locator("#settings");
    const save = settings.getByRole("button", { name: "Save settings" });
    const saved = settings.getByRole("button", { name: "Saved" });
    const dialog = gm.getByRole("dialog", { name: "Start the game?" });
    const start = gm.getByRole("button", { name: "Start game" }).first();
    const limit = settings.getByLabel("Challenge hand limit");
    await expect(saved).toBeDisabled();

    // Putting a value back leaves nothing to save.
    await limit.fill("4");
    await expect(save).toBeEnabled();
    await save.scrollIntoViewIfNeeded();
    await shot(gm, "unsaved");
    await limit.fill("5");
    await expect(saved).toBeDisabled();
    await saved.scrollIntoViewIfNeeded();
    await shot(gm, "saved");

    // A gap in the closed Curse Shop section would stop the save without a word.
    const shop = settings.locator("details");
    const heading = settings.getByText("Curse Shop", { exact: true });
    await heading.click();
    await settings.getByRole("button", { name: "Add a step" }).click();
    await heading.click();
    await expect(shop).not.toHaveAttribute("open");
    await save.click();
    await expect(shop).toHaveAttribute("open");
    await expect(settings.getByLabel("Spend ($), step 5")).toBeFocused();
    await shot(gm, "gap");
    await settings.getByRole("button", { name: "Remove step 5" }).click();
    await expect(saved).toBeDisabled();

    const values = {
      "Challenge hand limit": "4", "Curse hand limit": "1", "Power-up limit": "2", "Time zone": "Australia/Perth",
      "Starting challenges": "2", "Challenge discard fee ($)": "15", "Curse discard fee ($)": "35",
    };
    for (const [label, value] of Object.entries(values)) await settings.getByLabel(label).fill(value);
    const channel = gm.locator("#packs details").filter({ has: gm.locator("summary", { hasText: "Box Movement" }) });
    await channel.locator("summary").click();
    await channel.getByLabel("Cooldown (minutes)").fill("0:30");

    // Starting says what it would leave out, whatever else it has to check.
    await gm.route("**" + routes.admin_start_check + "*", route => route.abort());
    await start.click();
    await expect(dialog).toContainText("Not saved: Box Movement, Game settings.");
    await shot(gm, "start");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await gm.unroute("**" + routes.admin_start_check + "*");

    // On a slow line, a change made after pressing Save isn't lost to it.
    const slowly = async (route: any) => {
      const response = await route.fetch();
      await new Promise(resolve => setTimeout(resolve, 700));
      await route.fulfill({ response });
    };
    await gm.route("**" + routes.admin_update_game_settings, slowly);
    const answered = gm.waitForResponse(r => r.url().endsWith(routes.admin_update_game_settings));
    await settings.getByLabel("Curse hand limit").fill("2");
    const refetched = gm.waitForResponse(r => r.url().includes(routes.get_admin_game));
    await save.click();
    await settings.getByLabel("Curse hand limit").fill("1");
    await Promise.all([answered, refetched]);
    await expect(settings.getByLabel("Curse hand limit")).toHaveValue("1");
    await expect(settings.getByLabel("Challenge hand limit")).toHaveValue("4");
    await save.click();
    await expect(saved).toBeDisabled();
    await start.click();
    await expect(dialog).toContainText("Not saved: Box Movement.");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await gm.route("**" + routes.admin_save_game_channel_override, slowly);
    await channel.getByRole("button", { name: "Save", exact: true }).click();
    await channel.getByLabel("At a time").fill("2");
    await expect(channel.locator("summary")).toContainText("Everyone · 1 at a time · 30 s cooldown");
    await expect(channel.getByRole("button", { name: "Save", exact: true })).toBeEnabled();
    await expect(channel.getByLabel("At a time")).toHaveValue("2");
    await channel.getByRole("button", { name: "Save", exact: true }).click();
    await expect(channel.locator("summary")).toContainText("Everyone · 2 at a time · 30 s cooldown");
    await expect(channel.getByRole("button", { name: "Saved" })).toBeDisabled();
    await channel.getByRole("button", { name: "Reset to pack default" }).click();
    await expect(channel.locator("summary")).toContainText("Everyone · 1 at a time · 3 min cooldown");
    await expect(channel.getByLabel("Cooldown (minutes)")).toHaveValue("3");
    await expect(channel.getByRole("button", { name: "Reset to pack default" })).toBeHidden();

    await gm.reload();
    for (const [label, value] of Object.entries(values)) await expect(settings.getByLabel(label)).toHaveValue(value);
    await expect(saved).toBeDisabled();
    await start.click();
    await expect(dialog.getByRole("listitem").or(dialog.locator(".alert-success")).first()).toBeVisible();
    await expect(dialog).not.toContainText("Not saved");
    await dialog.getByRole("button", { name: "Start game" }).click();
    await expect(settings.locator(".setting-tile").filter({ visible: true })).toHaveText([
      "Challenge hand limit4", "Curse hand limit1", "Power-up limit2", "Time zoneAustralia/Perth",
      "Starting challenges2", "Challenge discard fee$15", "Curse discard fee$35",
    ]);

    // A player's table goes by them.
    const phone = await open(red.cookies, "/");
    await expect(phone.locator(".pile-action").nth(0)).toContainText("2/4");
    await expect(phone.locator(".pile-action").nth(1)).toContainText("0/1");
    await expect(phone.locator(".pile-action").nth(2)).toContainText("0/2");
  } finally {
    for (const context of contexts) await context.close().catch(() => {});
    server.stdin.end();
  }
});
