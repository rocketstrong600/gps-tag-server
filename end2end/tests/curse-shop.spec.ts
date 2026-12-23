import { test, expect, type BrowserContext } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("the Gamemaster sets what each spend is worth and a team sees the risk fall", async ({ browser }) => {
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

    const gm = await open(admin, `/admin/game/${game}?tab=setup`);
    const table = gm.getByRole("table", { name: "Curse Shop odds" });
    const values = () => table.getByRole("spinbutton").evaluateAll(cells => cells.map(c => (c as HTMLInputElement).value));
    const shot = async (page: typeof gm, name: string) => {
      if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${name}.png` });
    };
    const fill = async (step: number, spend: string, rarity: string, backfire: string) => {
      await table.getByLabel(`Spend ($), step ${step}`).fill(spend);
      await table.getByLabel(`Rarity, step ${step}`).fill(rarity);
      await table.getByLabel(`Backfire (%), step ${step}`).fill(backfire);
    };
    const save = async () => {
      const sent = gm.waitForResponse(r => r.url().endsWith(routes.admin_update_game_settings));
      await gm.getByRole("button", { name: "Save settings" }).click();
      expect((await sent).ok()).toBeTruthy();
    };
    const openShop = async () => {
      await gm.getByText("Curse Shop", { exact: true }).click();
      await expect(table).toBeVisible();
    };
    await openShop();
    // By default a dearer curse is the safer one.
    expect(await values()).toEqual(["50", "20", "40", "100", "50", "25", "200", "80", "10", "350", "95", "5"]);
    await table.scrollIntoViewIfNeeded();
    await shot(gm, "setup");

    // Two steps go, and one added last still lands in order.
    await table.getByRole("button", { name: "Remove step 3" }).click();
    await table.getByRole("button", { name: "Remove step 2" }).click();
    await gm.getByRole("button", { name: "Add a step" }).click();
    await fill(1, "60", "20", "45");
    await fill(3, "150", "60", "7");
    await save();
    await expect.poll(values).toEqual(["60", "20", "45", "150", "60", "7", "350", "95", "5"]);
    await gm.reload();
    await openShop();
    await expect.poll(values).toEqual(["60", "20", "45", "150", "60", "7", "350", "95", "5"]);

    // Two steps can't share a spend.
    await fill(2, "60", "60", "7");
    await gm.getByRole("button", { name: "Save settings" }).click();
    await expect(gm.getByText("Each Curse Shop step needs a different spend")).toBeVisible();
    await gm.reload();

    const started = await gm.request.post(url + routes.admin_start_game, { form: { game_id: game } });
    expect(started.ok(), await started.text()).toBeTruthy();
    await gm.reload();
    await openShop();
    await expect(table.getByRole("row")).toHaveText(["SpendRarityBackfire", "$602045%", "$150607%", "$350955%"]);
    await table.scrollIntoViewIfNeeded();
    await shot(gm, "locked");

    const phone = await open(red.cookies, "/");
    await phone.locator(".pile-action").nth(1).click();
    const odds = phone.locator(".odds");
    await expect(phone.locator(".spend-amount")).toContainText("Available $900 · $60 to $350");
    await expect(odds).toContainText("High backfire risk");
    await shot(phone, "shop-low");
    // The slider stops where paying more buys nothing.
    await phone.getByLabel("Spend").press("End");
    await expect(phone.getByRole("button", { name: "Draw for $350" })).toBeEnabled();
    await expect(odds).toContainText("Low backfire risk");
    await shot(phone, "shop-high");
    await phone.getByLabel("Dollar amount").fill("400");
    await expect(phone.getByRole("button", { name: "The most is $350" })).toBeDisabled();

    // The shop keeps the last price, until the team can't meet it.
    const pay = async (delta: number) => {
      const paid = await gm.request.post(url + routes.admin_adjust_team_ledger,
        { form: { game_id: game, team_id: red.team, currency: "cash", delta, reason: "Test" } });
      expect(paid.ok(), await paid.text()).toBeTruthy();
    };
    const amount = phone.getByLabel("Dollar amount");
    const slider = phone.getByLabel("Spend");
    const reopen = () => phone.locator(".pile-action").nth(1).click();
    await amount.fill("300");
    await phone.keyboard.press("Escape");
    await expect(amount).toBeHidden();
    await reopen();
    await expect(amount).toHaveValue("300");
    await phone.keyboard.press("Escape");
    await pay(-750);
    await expect(phone.locator(".hud-cash")).toContainText("$150");
    await reopen();
    await expect(phone.getByRole("button", { name: "Draw for $150" })).toBeEnabled();
    await expect(amount).toHaveValue("150");
    await expect(slider).toHaveValue("150");
    await expect(slider).toBeEnabled();
    await shot(phone, "shop-lowered");
    // It follows with the shop open, down to the least a curse costs.
    await pay(-90);
    await expect(phone.getByRole("button", { name: "Draw for $60" })).toBeEnabled();
    await expect(amount).toHaveValue("60");
    await pay(-10);
    await expect(phone.getByRole("button", { name: "Not enough cash" })).toBeDisabled();
    // More cash leaves the price where it is.
    await pay(500);
    await expect(phone.getByRole("button", { name: "Draw for $60" })).toBeEnabled();
    await expect(slider).toBeEnabled();
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
});
