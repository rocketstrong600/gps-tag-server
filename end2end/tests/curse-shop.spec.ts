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
    await expect(gm.locator(".setting-tile", { hasText: "Curse discard fee" })).toContainText("$20");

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
    await phone.keyboard.press("Escape");

    // A hand full of curses shuts the shop, until one is thrown away.
    const catalog = await (await gm.request.post(url + routes.admin_list_game_cards, { form: { game_id: game } })).json();
    for (const key of ["fragile-box", "stranded", "speed-limit"]) {
      const { game_card_id } = catalog.find((row: any) => row.card.id === key);
      const granted = await gm.request.post(url + routes.admin_grant_card,
        { form: { game_id: game, team_id: red.team, game_card_id } });
      expect(granted.ok(), await granted.text()).toBeTruthy();
    }
    const pile = phone.locator(".pile-action").nth(1);
    await expect(pile).toContainText("Full");
    await expect(pile).toBeDisabled();
    await phone.getByRole("button", { name: /^Fragile Box/ }).click();
    const card = phone.getByRole("dialog", { name: "Fragile Box" });
    await card.getByRole("button", { name: "Discard · $20" }).click();
    await shot(phone, "discard-curse");
    await card.getByRole("button", { name: "Pay $20 to discard" }).click();
    await expect(card).toHaveCount(0);
    await expect(phone.locator(".hud-cash")).toContainText("$530");
    await expect(phone.getByRole("button", { name: /^Fragile Box/ })).toHaveCount(0);
    await expect(pile).toContainText("Curse");
    await expect(pile).toBeEnabled();
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
});

test("whoever buys a curse sees it drawn, on a slow line and as the keyboard closes", async ({ browser }) => {
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../card_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  let context: BrowserContext | undefined;
  try {
    const lines = createInterface({input: server.stdout});
    const { url, routes, buyer } = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    context = await browser.newContext({ viewport: { width: 412, height: 840 }, reducedMotion: "no-preference" });
    await context.addCookies(buyer.cookies);
    // Note whether the shop is still over the table when the card sets off.
    await context.addInitScript(() => {
      const flights: string[] = (window as any).flights = [];
      new MutationObserver(records => {
        for (const node of records.flatMap(r => [...r.addedNodes]))
          if (node instanceof Element && node.classList.contains("card-flight"))
            flights.push(document.querySelector("dialog[open]") ? "behind the shop" : "in view");
      }).observe(document, { childList: true, subtree: true });
    });
    const phone = await context.newPage();
    phone.on("pageerror", error => console.error(error.message));
    phone.setDefaultTimeout(15000);
    await phone.goto(url + "/", { timeout: 30000 });
    await phone.locator(".pile-action").nth(1).click();
    const amount = phone.getByLabel("Dollar amount");
    await amount.click();
    // The keyboard takes the bottom of the screen until the draw.
    await phone.setViewportSize({ width: 412, height: 540 });
    await amount.fill("120");
    const draw = phone.getByRole("button", { name: "Draw for $120" });
    await expect(draw).toBeEnabled();
    // The news of the purchase gets here well before its reply.
    await phone.route("**" + routes.buy_unseen, async route => {
      const response = await route.fetch();
      await new Promise(resolve => setTimeout(resolve, 700));
      await route.fulfill({ response });
    });
    await draw.click();
    const flight = phone.locator(".card-flight");
    await expect(flight).toHaveCount(1);
    expect(await phone.evaluate(() => (window as any).flights)).toEqual(["in view"]);
    await phone.setViewportSize({ width: 412, height: 840 });
    // It carries on, pauses in the middle of the taller screen, and lands on
    // the card's own place in the hand.
    const off = (from: "screen" | "slot") => phone.evaluate(from => {
      const middle = (r: DOMRect) => [r.x + r.width / 2, r.y + r.height / 2];
      const card = document.querySelector(".card-flight");
      const slot = document.querySelector(".card-slot.in-flight .game-card-stage");
      if (!card || !slot) return null;
      const [x, y] = middle(card.getBoundingClientRect());
      const [tx, ty] = from === "slot" ? middle(slot.getBoundingClientRect()) : [innerWidth / 2, innerHeight / 2];
      return Math.round(Math.hypot(x - tx, y - ty));
    }, from);
    await expect.poll(() => off("screen"), { intervals: [50] }).toBeLessThan(3);
    await expect(phone.locator("dialog[open]")).toHaveCount(0);
    await expect.poll(() => off("slot"), { intervals: [16] }).toBeLessThan(12);
    await expect(flight).toHaveCount(0);
    await expect(phone.locator(".card-slot.centred")).toHaveAttribute("data-arrival", "lottery");
  } finally {
    await context?.close();
    server.stdin?.end();
  }
});
