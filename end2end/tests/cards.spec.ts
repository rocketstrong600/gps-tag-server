import { test, expect, type BrowserContext } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("live shops, handoff, mandatory cards and GM approval", async ({ browser }) => {
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../card_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({input: server.stdout});
    const fixture = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const { url, routes, game, buyer, other, holder, admin, code } = fixture;
    type Cookies = Parameters<BrowserContext["addCookies"]>[0];
    const open = async (cookies: Cookies, route = "/", motion = false, width = 375, height = 667) => {
      const context = await browser.newContext({
        viewport: { width, height }, hasTouch: true, reducedMotion: motion ? "no-preference" : "reduce",
      });
      contexts.push(context);
      await context.addCookies(cookies);
      // Count the card flights each page load starts, to tell an arrival from a replay.
      await context.addInitScript(() => {
        (window as any).flights = 0;
        new MutationObserver(records => {
          for (const record of records)
            for (const node of record.addedNodes)
              if (node instanceof Element && node.classList.contains("card-flight")) (window as any).flights++;
        }).observe(document, { childList: true, subtree: true });
      });
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.on("console", m => { if (m.type() === "error") console.error(route, m.text().slice(0, 650)); });
      page.setDefaultTimeout(10000);
      await page.goto(url + route, { timeout: 30000 });
      return page;
    };
    const red = await open(buyer.cookies);
    const green = await open(other.cookies);
    // A laptop, so the dev-only SSE badge stays clear of the hand.
    const gm = await open(admin, "/admin/game/" + game, false, 1280, 800);
    // The buyer's teammate watches on a narrow phone with motion on.
    const mate = await open(buyer.mate, "/", true, 320, 568);
    const flights = () => mate.evaluate(() => (window as any).flights as number);
    const settled = async (page: typeof mate, cards: number) => {
      await expect(page.locator(".card-slot")).toHaveCount(cards);
      // Long enough for a replayed deal to start.
      await page.waitForTimeout(1000);
    };
    const call = async (action: string, form: Record<string, string | number> = {}) => {
      const response = await gm.request.post(url + routes[action], {form: {game_id: game, ...form}});
      expect(response.ok(), await response.text()).toBeTruthy();
      return response.json();
    };
    const changeHolder = (team_id: number) => call("admin_set_hunted", {team_id});
    const shop = red.locator(".pile-action").nth(1);
    const draw = red.locator(".wager button");
    await expect(shop).toBeEnabled();
    await settled(mate, 1);
    expect(await flights()).toBe(0);
    await expect(mate.locator(".fan-nav")).toBeInViewport({ ratio: 0.95 });
    await expect(mate.locator(".pile-action").nth(1)).toBeEnabled();
    await red.getByLabel("Account", {exact: true}).tap();
    await expect(red.getByText("Log out")).toBeVisible();
    await red.keyboard.press("Escape");
    await expect(red.getByText("Log out")).toBeHidden();
    const claim = await green.request.post(url + routes.claim_box_with_code, { form: { code } });
    expect(claim.ok(), await claim.text()).toBeTruthy();
    await expect(red.locator(".claim-lock-notice")).toBeVisible();
    await changeHolder(holder);
    await expect(red.locator(".hud-claim")).toHaveText("No tag immunity");
    await green.getByRole("button", {name: "Choose", exact: true}).tap();
    await green.getByRole("button", {name: "Details", exact: true}).tap();
    await expect(green.locator(".card-reading")).toContainText(/\$50.*risk-free curse.*risk-free curse/);
    await green.getByText("Make mandatory").tap();
    await expect(green.locator(".claim-lock-notice")).toContainText("Good Boy");
    await shop.tap();
    await expect(draw).toBeEnabled();
    await red.getByLabel("Dollar amount").fill("253");
    await expect(draw).toHaveText("Draw for $253");
    await expect(draw).toBeEnabled();
    await expect(red.locator(".odds")).toContainText("No backfire risk");

    // Hold the submitted request until the new role has committed.
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    await red.route("**" + routes.buy_curse, async route => { await gate; await route.continue(); }, { times: 1 });
    const sent = red.waitForRequest(req => req.url().endsWith(routes.buy_curse));
    await draw.tap();
    await sent;
    await changeHolder(buyer.team);
    release();
    await expect(red.locator(".wager [role=alert]")).toContainText("shop changed");
    await expect(red.locator(".hud-cash")).toContainText("$900");
    await expect(red.locator(".odds")).not.toContainText("No backfire risk");
    await expect(draw).toBeEnabled();
    await draw.tap();
    await expect(red.locator(".hud-cash")).toContainText("$647");
    await expect(red.locator(".card-slot .active-curse")).toHaveCount(1);
    await expect(mate.locator(".card-slot .active-curse")).toHaveCount(1);
    await expect.poll(flights).toBeGreaterThan(0);
    await changeHolder(holder);
    await expect(red.locator(".card-slot .active-curse")).toHaveCount(0);
    await expect(mate.locator(".card-slot .active-curse")).toHaveCount(0);

    await red.setViewportSize({width: 844, height: 390});
    await expect(red.locator(".fan-nav")).toBeInViewport({ ratio: 0.95 });
    await expect.poll(() => red.locator(".card-leaf").first().evaluate(el => el.clientWidth)).toBeGreaterThan(145);
    await red.setViewportSize({width: 375, height: 667});
    await red.getByRole("button", {name: "Choose", exact: true}).tap();
    await red.getByText("Make mandatory").tap();
    await red.locator(".inspect-actions").getByText("Checkpoints").tap();
    const rows = red.locator(".checkpoint-list button");
    await expect(rows).toHaveCount(6);
    await expect(rows.nth(1)).toBeDisabled();
    expect(await rows.first().evaluate(el => el.clientHeight)).toBeGreaterThanOrEqual(44);
    await mate.locator(".claim-lock-notice").getByRole("button", {name: "Show card"}).tap();
    await mate.locator(".inspect-actions").getByText("Checkpoints").tap();
    const mateRows = mate.locator(".checkpoint-list button");
    await expect(mateRows).toHaveCount(6);
    await expect(mateRows.first()).toBeEnabled();
    await expect(mateRows.nth(1)).toBeDisabled();
    await gm.getByRole("tab", {name: buyer.name, exact: true}).click();
    await gm.getByRole("button", {name: /^Rainbows\./}).click();
    await gm.locator(".inspect-actions").getByText("Checkpoints").click();
    await gm.locator(".checkpoint-list button").first().click();
    await expect(rows.first()).toBeEnabled();
    await gm.locator(".choice-form").getByText("Approve", {exact: true}).click();
    await expect(rows.first()).toBeDisabled();
    await expect(rows.nth(1)).toBeEnabled();
    await expect(mateRows.first()).toBeDisabled();
    await expect(mateRows.nth(1)).toBeEnabled();
    await red.keyboard.press("Escape");
    await red.getByLabel("Shop for power-ups").tap();
    const market = red.getByRole("dialog");
    const power = market.getByRole("button", {name: /^Buy Dowsing/});
    await power.focus();
    await power.press("Enter");
    await expect(market.locator(".confirm-power button")).toContainText("Buy · $");
    await changeHolder(buyer.team);
    await expect(market.locator(".confirm-power")).toHaveCount(0);
    await expect(market.locator(".card-fan")).not.toHaveClass(/locked/);
    await red.keyboard.press("Escape");
    await expect(red.locator(".claim-lock-notice")).toContainText("next claim");
    await call("admin_pause_game");
    await red.reload();
    await expect(shop).toBeDisabled();
    await expect(red.locator(".claim-lock-notice")).toContainText("Rainbows");
    await expect(red.locator(".card-flight")).toHaveCount(0);
    await mate.reload();
    await settled(mate, 1);
    expect(await flights()).toBe(0);
    await call("admin_resume_game");
    await expect(shop).toBeEnabled();
    await red.locator(".pile-action").first().tap();
    await expect(red.locator(".card-slot")).toHaveCount(2);
    await red.locator(".card-slot").last().locator(".hand-pick").press("Enter");
    await red.getByRole("button", {name: /^Discard/}).tap();
    await red.locator(".inspect-actions .confirm").tap();
    await expect(red.locator(".card-slot")).toHaveCount(1);
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});
