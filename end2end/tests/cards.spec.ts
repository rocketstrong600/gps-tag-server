import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("live shops, handoff, mandatory cards and GM approval", async ({ browser, browserName }) => {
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
    const gm = await open(admin, "/admin/game/" + game + "?tab=cards", false, 1280, 800);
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
    // A finger on a touch screen. A touch starts captured to whatever is
    // under it, which a mouse never is. Chromium only: it goes through CDP.
    const finger = async (page: Page, x: number, y: number) => {
      const cdp = await page.context().newCDPSession(page);
      const send = (type: string, dx = 0, dy = 0) => cdp.send("Input.dispatchTouchEvent",
        { type, touchPoints: type === "touchEnd" ? [] : [{ x: x + dx, y: y + dy, id: 1 }] });
      await send("touchStart");
      return {
        move: async (...path: [number, number][]) => { for (const [dx, dy] of path) await send("touchMove", dx, dy); },
        up: async () => { await send("touchEnd"); await cdp.detach(); },
      };
    };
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
    await expect(red.locator(".hud-claim")).toHaveText("Claim locked");
    // The notice opens the team's challenges with none chosen, and one has to
    // be tapped before it can be locked in.
    const choice = (page: Page) => page.getByRole("dialog", {name: "Mandatory challenge"});
    const lockIn = async (page: Page, title: string) => {
      await page.locator(".claim-lock-notice button").tap();
      const card = choice(page).getByRole("button", {name: new RegExp("^" + title)});
      await expect(card).toHaveAttribute("aria-pressed", "false");
      await expect(choice(page).getByRole("button", {name: "Lock in"})).toHaveCount(0);
      await expect(choice(page).locator(".swipe-cue")).toBeHidden();
      await card.tap();
      await expect(choice(page).locator(".swipe-cue")).toBeVisible();
      await choice(page).getByRole("button", {name: "Lock in"}).press("Enter");
      // It stays up, now as the team's mandatory challenge.
      await expect(page.getByRole("dialog", {name: title}).locator(".card-lock")).toBeVisible();
      await expect(page.locator(".claim-lock-notice")).toContainText(title);
    };
    await expect(green.locator(".claim-lock-notice")).toContainText("Choose the challenge that unlocks claims");
    // Until then, a challenge held up says it won't count.
    await green.locator(".hand-pick").first().tap();
    await expect(green.getByText("won't unlock claims unless you lock it in")).toBeVisible();
    await green.keyboard.press("Escape");
    await expect(green.getByRole("dialog")).toHaveCount(0);
    await lockIn(green, "Good Boy");
    await shop.tap();
    await expect(draw).toBeEnabled();
    await red.getByLabel("Dollar amount").fill("253");
    await expect(draw).toHaveText("Draw for $253");
    await expect(draw).toBeEnabled();
    // Nothing in this deck can hit a Hunter, and the shop doesn't let on.
    await expect(red.locator(".odds")).toContainText("Very high backfire risk");

    // Hold the submitted request until the new role has committed.
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    await red.route("**" + routes.buy_unseen, async route => { await gate; await route.continue(); }, { times: 1 });
    const sent = red.waitForRequest(req => req.url().endsWith(routes.buy_unseen));
    await draw.tap();
    await sent;
    await changeHolder(buyer.team);
    release();
    await expect(red.locator(".wager [role=alert]")).toContainText("shop changed");
    await expect(red.locator(".hud-cash")).toContainText("$900");
    await expect(red.locator(".odds")).toContainText("Very high backfire risk");
    await expect(draw).toBeEnabled();
    await draw.tap();
    await expect(red.locator(".hud-cash")).toContainText("$647");
    await expect(red.locator(".card-slot .active-hostile")).toHaveCount(1);
    await expect(mate.locator(".card-slot .active-hostile")).toHaveCount(1);
    await expect.poll(flights).toBeGreaterThan(0);
    await changeHolder(holder);
    await expect(red.locator(".card-slot .active-hostile")).toHaveCount(0);
    await expect(mate.locator(".card-slot .active-hostile")).toHaveCount(0);

    await red.setViewportSize({width: 844, height: 390});
    await expect(red.locator(".fan-nav")).toBeInViewport({ ratio: 0.95 });
    await expect.poll(() => red.locator(".card-leaf").first().evaluate(el => el.clientWidth)).toBeGreaterThan(145);
    await red.setViewportSize({width: 375, height: 667});
    // A teammate choosing at the same time is taken back to the hand.
    await mate.locator(".claim-lock-notice button").tap();
    await expect(choice(mate)).toBeVisible();
    // A refusal is on screen however the phone is held, and the card can go again.
    await red.setViewportSize({width: 568, height: 320});
    await red.route(/pick_mandatory_challenge/, route => route.abort(), { times: 1 });
    await red.locator(".claim-lock-notice button").tap();
    await choice(red).getByRole("button", {name: /^Rainbows/}).tap();
    await choice(red).getByRole("button", {name: "Lock in"}).press("Enter");
    await expect(choice(red).getByRole("alert")).not.toBeEmpty();
    await expect(choice(red).getByRole("alert")).toBeInViewport({ ratio: 1 });
    if (process.env.SHOTS) await red.screenshot({ path: `${process.env.SHOTS}/refused.png` });
    await expect(choice(red).getByRole("button", {name: "Lock in"})).toBeEnabled();
    await red.keyboard.press("Escape");
    await red.setViewportSize({width: 375, height: 667});
    await lockIn(red, "Rainbows");
    await expect(choice(mate)).toHaveCount(0);
    await expect(mate.locator(".claim-lock-notice button")).toBeFocused();
    await red.locator(".inspect-actions").getByText("Checkpoints").tap();
    const rows = red.locator(".checkpoint-list button");
    await expect(rows).toHaveCount(6);
    await expect(rows.nth(1)).toBeDisabled();
    expect(await rows.first().evaluate(el => el.clientHeight)).toBeGreaterThanOrEqual(44);
    await mate.locator(".claim-lock-notice").getByRole("button", {name: /^Show card\. .*Rainbows/}).tap();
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
    const track = market.locator(".fan-track");
    const scrolled = () => track.evaluate(el => el.scrollLeft);
    const grip = market.locator(".swipe-cue:visible");
    await expect(grip).toHaveCount(1);
    await expect(grip).toHaveText("Buy");
    if (browserName === "chromium") {
      // A card swipes without a tap first. Lifted, it follows the finger;
      // brought back down, it settles without being bought or chosen.
      const card = market.locator(".swipe-up").first();
      const box = (await card.boundingBox())!;
      const lift = () => card.evaluate(el => parseFloat((el as HTMLElement).style.getPropertyValue("--lift")) || 0);
      const cash = await red.locator(".hud-cash").textContent();
      const touch = await finger(red, box.x + box.width / 2, box.y + box.height / 2);
      await touch.move([0, -10], [0, -20], [0, -40], [0, -90]);
      await expect(card).toHaveClass(/dragging/);
      await expect(grip.locator(".release-mark")).toBeVisible();
      // Moves reach the page a frame later.
      await expect.poll(lift).toBeGreaterThan(50);
      await touch.move([0, -40], [0, -20], [0, 0]);
      await touch.up();
      await expect(card).not.toHaveClass(/dragging/);
      expect(await lift()).toBe(0);
      await expect(grip.locator(".lift-arrow")).toBeVisible();
      await expect(red.locator(".hud-cash")).toHaveText(cash!);
      await expect(market.locator(".swipe-up.chosen")).toHaveCount(0);
      // A sideways flick on a card still scrolls the fan.
      const flick = await finger(red, box.x + box.width * 0.75, box.y + box.height / 2);
      await flick.move(...[1, 2, 3, 4, 5, 6, 7, 8].map(i => [-25 * i, 0] as [number, number]));
      await expect.poll(scrolled).toBeGreaterThan(0);
      await flick.up();
      // Let the fling and its snap finish.
      let last = -1;
      await expect.poll(async () => last === (last = await scrolled()), { intervals: [200] }).toBe(true);
    }
    const power = market.getByRole("button", {name: /^Choose Dowsing/});
    await power.focus();
    await power.press("Enter");
    await expect(market.locator(".swipe-up.chosen .swipe-commit")).toHaveText("Buy");
    if (browserName === "chromium") {
      // A swipe can start on the cue below the chosen card.
      await expect.poll(scrolled).toBe(0);
      const card = market.locator(".swipe-up.chosen");
      const cue = (await card.locator(".swipe-cue").boundingBox())!;
      const touch = await finger(red, cue.x + cue.width / 2, cue.y + cue.height * 0.8);
      await touch.move([0, -10], [0, -30], [0, -50]);
      await expect(card).toHaveClass(/dragging/);
      await touch.move([0, 0]);
      await touch.up();
      await expect(card).not.toHaveClass(/dragging/);
    }
    await changeHolder(buyer.team);
    await expect(market.locator(".swipe-up.chosen")).toHaveCount(0);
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
    // The fan scrolls far enough to centre its last card.
    const reach = await red.locator(".fan-track").evaluate(track => {
      const last = [...track.querySelectorAll(".card-slot")].pop()!.getBoundingClientRect();
      const box = track.getBoundingClientRect();
      const centre = last.left - box.left + track.scrollLeft + last.width / 2 - track.clientWidth / 2;
      return { centre, max: track.scrollWidth - track.clientWidth };
    });
    expect(reach.max).toBeGreaterThanOrEqual(reach.centre - 1);
    await red.locator(".card-slot").last().locator(".hand-pick").press("Enter");
    await red.getByRole("button", {name: /^Discard/}).tap();
    await red.locator(".inspect-actions .confirm").tap();
    await expect(red.locator(".card-slot")).toHaveCount(1);

    // The Gamemaster acts on one team from its sheet on the Live tab. The
    // buyer holds the Box now, so it's the other team's to take.
    await gm.goto(url + "/admin/game/" + game + "?tab=live");
    await gm.locator(".row-button", {hasText: other.name}).first().click();
    const sheet = gm.getByRole("dialog", {name: other.name});
    await expect(sheet).toBeVisible();
    await expect(sheet.getByText(`To ${other.name}, ${other.name} 2.`)).toBeVisible();
    await sheet.getByLabel("Text message").fill("Meet at the fountain");
    await sheet.getByRole("button", {name: "Text 2 phones"}).click();
    await expect(sheet.getByText("2 texts on the way.")).toBeVisible();
    await expect(sheet.locator("li", {hasText: "Meet at the fountain"}).getByText(/· waiting$/)).toHaveCount(2);
    await sheet.getByRole("tab", {name: "Cash & time"}).click();
    await sheet.getByLabel("Dollars").fill("25");
    await sheet.getByLabel("Reason").fill("Bonus");
    await sheet.getByRole("button", {name: "Add"}).click();
    await expect(sheet.getByText("Added $25.")).toBeVisible();
    await sheet.getByRole("radio", {name: "Time"}).click();
    await sheet.getByLabel("Minutes").fill("1:30");
    await sheet.getByLabel("Reason").fill("Bonus time");
    await sheet.getByRole("button", {name: "Add"}).click();
    await expect(sheet.getByText("Added 01:30.")).toBeVisible();
    await sheet.getByRole("button", {name: "Give them The Box", exact: true}).click();
    await sheet.getByRole("button", {name: "Yes, give them The Box"}).click();
    await expect(sheet.getByText("Hunted", {exact: true})).toBeVisible();
    await expect(sheet.getByRole("button", {name: "Give them The Box", exact: true})).toHaveCount(0);
    await sheet.getByRole("button", {name: /Hand & grant/}).click();
    await expect(sheet).toBeHidden();
    await expect(gm).toHaveURL(new RegExp(`tab=cards&team=${other.team}$`));
    await expect(gm.getByRole("tablist", {name: "Teams"}).getByRole("tab", {name: other.name}))
      .toHaveAttribute("aria-selected", "true");
    // Switching sections keeps the team.
    const sections = gm.getByRole("tablist", {name: "Game sections"});
    await sections.getByRole("tab", {name: "Log"}).click();
    await sections.getByRole("tab", {name: "Cards"}).click();
    await expect(gm).toHaveURL(new RegExp(`tab=cards&team=${other.team}$`));

    if (browserName === "chromium") {
      // Hunting again, the buyer buys a power-up with one swipe, no tap.
      await red.getByLabel("Shop for power-ups").tap();
      const card = red.getByRole("dialog").locator(".swipe-up").first();
      const box = (await card.boundingBox())!;
      const cash = await red.locator(".hud-cash").textContent();
      const bought = red.waitForResponse(r => r.url().endsWith(routes.buy_card));
      const touch = await finger(red, box.x + box.width / 2, box.y + box.height / 2);
      await touch.move([0, -30], [0, -80], [0, -140]);
      await touch.up();
      expect((await bought).ok()).toBeTruthy();
      await expect(red.locator(".hud-cash")).not.toHaveText(cash!);
    }
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});
