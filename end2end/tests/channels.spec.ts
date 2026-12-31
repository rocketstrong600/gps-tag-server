import { test, expect, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

type Table = {
  /** Photo challenges nobody holds, by key and title. */
  spare: [string, string][];
  tell: (line: string) => Promise<void>;
  open: (team: string, tab?: string) => Promise<Page>;
  held: (within: Page | Locator, title: string) => Locator;
  inspect: (page: Page, title: string) => Promise<void>;
  close: (page: Page) => Promise<void>;
};

/** Runs `check` against the disposable game in `channel_game.py`. */
async function withGame(browser: Browser, check: (table: Table) => Promise<void>) {
  test.setTimeout(120000);
  const server = spawn("python3", [path.join(__dirname, "../channel_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({input: server.stdout});
    let done = () => {}, gone = (_: Error) => {};
    const fixture = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
        if (line === "DONE") done();
      });
      gone = reject;
      server.on("exit", code => gone(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const tell = (line: string) => new Promise<void>((resolve, reject) => {
      [done, gone] = [resolve, reject];
      server.stdin!.write(line + "\n");
    });
    /** The team's page, or a tab of the Gamemaster's for `admin`. */
    const open = async (team: string, tab?: string) => {
      const context = await browser.newContext({ viewport: { width: 375, height: 667 }, reducedMotion: "reduce" });
      contexts.push(context);
      await context.addCookies(fixture[team].cookies);
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.setDefaultTimeout(15000);
      await page.goto(fixture.url + (tab ? `/admin/game/${fixture.game}?tab=${tab}` : "/"), { timeout: 30000 });
      return page;
    };
    const held = (within: Page | Locator, title: string) =>
      within.getByRole("button", { name: new RegExp(`^${title.replace(/\W/g, "\\$&")}\\. `) });
    const inspect = async (page: Page, title: string) => {
      await held(page, title).press("Enter");
      await expect(page.getByRole("dialog")).toBeVisible();
    };
    const close = async (page: Page) => {
      await page.keyboard.press("Escape");
      await expect(page.locator(".card-inspection")).toHaveCount(0);
    };
    await check({ spare: fixture.spare, tell, open, held, inspect, close });
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
}

test("a card that has to wait says what for and how long", ({ browser }) =>
  withGame(browser, async ({ spare, tell, open, held, inspect, close }) => {
    const red = await open("red");
    const [tab, swipe, pill] = [".swipe-cue", ".swipe-commit", ".card-lock.wait"].map(c => red.locator(c));

    // Nothing to wait for: the tab is the way to play it, and the fan is clean.
    await inspect(red, "Don't Move");
    await expect(tab).toHaveText("Play");
    await expect(pill).toHaveCount(0);

    // Another team gets in first. The open card says so in place, counting the
    // curse and the cooldown behind it.
    await tell("play Green fragile-box Blue");
    await tell("play Green take-this Blue");
    await expect(tab).toHaveText(/^Box MovementBusy · about 0[5-9]:\d\d$/);
    await expect(swipe).toBeDisabled();
    await expect(swipe).toHaveText(/^Play · Box Movement · Busy · about /);
    await expect(tab.locator(".way")).toBeHidden();
    await close(red);

    await red.getByRole("button", { name: "Scoreboard", exact: true }).click();
    const scores = red.getByRole("dialog", { name: "Scoreboard" });
    await expect(scores).toBeVisible();
    // Only one team has a photo. It fills the screen when it's tapped.
    const picture = scores.locator(".team-picture");
    await expect(picture).toHaveCount(1);
    const small = picture.locator("img");
    await expect.poll(() => small.evaluate(img => (img as HTMLImageElement).naturalHeight)).toBe(256);
    const src = await small.getAttribute("src");
    if (process.env.SHOTS) await red.screenshot({ animations: "disabled", path: `${process.env.SHOTS}/scores.png` });
    await picture.click();
    const full = red.getByRole("dialog", { name: "Team photo of Blue" });
    await expect(full.getByRole("img")).toHaveAttribute("src", src!.replace("/small", ""));
    if (process.env.SHOTS) await red.screenshot({ animations: "disabled", path: `${process.env.SHOTS}/team-photo.png` });
    await full.click();
    await expect(full).toBeHidden();
    await expect(scores).toBeVisible();
    await scores.getByRole("button", { name: "Close Scoreboard" }).click();

    await red.getByRole("button", { name: "Log", exact: true }).click();
    const log = red.getByRole("dialog", { name: "Log" });
    await expect(log.locator(".log-list .team-bubble").first()).toHaveAttribute("src", src!);
    if (process.env.SHOTS) await red.screenshot({ animations: "disabled", path: `${process.env.SHOTS}/log.png` });
    await log.getByRole("button", { name: "Close Log" }).click();

    // In the fan only the card in front shows its wait.
    await held(red, "Don't Move").evaluate(card => card.closest(".card-slot")!.scrollIntoView({ inline: "center" }));
    await expect(pill.filter({ visible: true })).toHaveText(/^~0[5-9]:\d\d$/);
    await expect(held(red, "Don't Move")).toHaveAccessibleName(/Box Movement is busy · about /);

    // A standing card waits the same way, with no camera to tap.
    await inspect(red, "Photo Tag");
    await expect(tab).toHaveText(/^Box MovementBusy/);
    await expect(tab.locator(".capture")).toHaveCount(0);
    await close(red);

    // While any team can take a curse it's playable, and the tray says who
    // has to wait. Blue haven't seen theirs, so nobody can say how long.
    await tell(`grant Red ${spare[0][0]}`);
    await inspect(red, "Not It");
    await expect(tab).toHaveText("Play");
    await swipe.press("Enter");
    const tray = red.locator(".play-teams");
    await expect(tray.getByRole("button", { name: "Blue" })).toBeDisabled();
    await expect(tray.getByRole("button", { name: "Blue" }).locator(".team-bubble")).toHaveAttribute("src", src!);
    await expect(tray.getByRole("button", { name: "Green" }).locator(".team-bubble")).toHaveCount(0);
    if (process.env.SHOTS) await red.screenshot({ animations: "disabled", path: `${process.env.SHOTS}/picker.png` });
    await expect(tray.getByRole("button", { name: "Blue" })).toHaveText("BlueBusy for now");
    await expect(tray.getByRole("button", { name: "Green" })).toBeEnabled();
    await red.getByRole("button", { name: "Cancel" }).click();
    await close(red);

    // The curse ends early and the open card turns to the cooldown's own clock.
    await inspect(red, "Don't Move");
    await tell("end fragile-box");
    await expect(tab).toHaveText(/^Box MovementCooldown · 0[23]:\d\d$/);
    // A pause, which closes the card, freezes it.
    await tell("pause");
    await expect(red.locator(".card-inspection")).toHaveCount(0);
    await inspect(red, "Don't Move");
    await expect(tab).toHaveText(/^Box MovementPaused · 0[23]:\d\d$/);
    const frozen = await tab.textContent();
    await red.waitForTimeout(1500);
    await expect(tab).toHaveText(frozen!);
    // Once it runs out the tab is the way to play again, with nothing to reload.
    await tell("leave 6");
    await tell("resume");
    await expect(red.locator(".card-inspection")).toHaveCount(0);
    await inspect(red, "Don't Move");
    await expect(tab).toHaveText(/^Box MovementCooldown · 00:0\d$/);
    await expect(tab).toHaveText("Play", { timeout: 10000 });
    await expect(swipe).toBeEnabled();

    // No wait helps the team it can't be played by.
    const blue = await open("blue");
    await inspect(blue, "Stranded");
    await expect(blue.locator(".swipe-cue")).toHaveText("Your team holds The Box");
    await close(blue);
    await expect(blue.locator(".card-lock.wait")).toHaveCount(0);
  }));

test("the Gamemaster can say a curse was broken, which runs its penalty", ({ browser }) =>
  withGame(browser, async ({ tell, open }) => {
    await tell("take Blue stranded");
    await tell("grant Red stranded");
    await tell("play Red stranded Blue");
    const gm = await open("admin", "log");
    const effect = gm.locator(".panel-row", { hasText: "Stranded" });
    await effect.getByRole("button", { name: "Broken" }).click();
    const dialog = gm.getByRole("dialog", { name: "Did Blue break Stranded?" });
    if (process.env.SHOTS) await gm.screenshot({ path: `${process.env.SHOTS}/broken-dialog.png` });
    await dialog.getByRole("button", { name: "They broke it" }).click();
    await expect(effect.getByRole("button", { name: "Broken" })).toHaveCount(0);
    await expect(gm.getByText("Crossed a road while Stranded")).toBeVisible();
    if (process.env.SHOTS) await gm.screenshot({ path: `${process.env.SHOTS}/broken.png`, fullPage: true });

    // Not It sets no rule to break.
    await tell("grant Red gym");
    await tell("play Red not-it Blue gym");
    await expect(gm.locator(".panel-row", { hasText: "Not It" }).getByRole("button", { name: "End now" }).first()).toBeVisible();
    await expect(gm.getByRole("button", { name: "Broken" })).toHaveCount(0);
  }));

test("a challenge is passed on by swiping it up, and says what missing it costs", ({ browser }) =>
  withGame(browser, async ({ spare, tell, open, held, inspect, close }) => {
    const [[taken], [first], [second, title]] = spare;
    const red = await open("red"), green = await open("green");
    const tab = red.locator(".swipe-cue").filter({ visible: true });

    // With nothing to pass on, the card says so before it's swiped.
    await inspect(red, "Not It");
    await expect(tab).toHaveText("No challenge to pass on");
    await expect(red.locator(".swipe-commit")).toBeDisabled();
    await tell(`grant Red ${taken}`);
    await expect(tab).toHaveText("Play");

    // It says so again if the last one goes while the player's choosing.
    const teams = red.locator(".play-teams"), fan = red.locator(".pass-on");
    const aim = async () => {
      await red.locator(".swipe-commit").press("Enter");
      await teams.getByRole("button", { name: "Green" }).click();
    };
    await aim();
    await expect(fan.locator(".card-slot")).toHaveCount(1);
    await tell(`take Red ${taken}`);
    await expect(fan).toHaveCount(0);
    await expect(teams).toHaveCount(0);
    await expect(tab).toHaveText("No challenge to pass on");
    for (const card of [first, second]) await tell(`grant Red ${card}`);
    await expect(tab).toHaveText("Play");

    // The team first, then the card itself. Escape goes back a step at a time.
    await aim();
    await expect(fan.locator(".pass-on-head")).toHaveText("‹Not It→Green");
    await expect(fan.locator(".card-slot")).toHaveCount(2);
    await red.keyboard.press("Escape");
    await expect(fan).toHaveCount(0);
    await expect(teams).toBeVisible();
    await teams.getByRole("button", { name: "Green" }).click();
    await fan.getByRole("button", { name: "Next card" }).click();
    const front = fan.locator(".card-slot.centred");
    await expect(held(front, title)).toBeVisible();
    await expect(tab).toHaveText("Pass on");

    const box = (await front.locator(".swipe-up").boundingBox())!;
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await red.mouse.move(x, y);
    await red.mouse.down();
    await red.mouse.move(x, y - box.height / 2, { steps: 8 });
    await red.mouse.up();
    await expect(red.locator(".card-inspection")).toHaveCount(0);
    await expect(red.locator(".table-note")).toHaveText(`Passed ${title} to Green. Their clock starts once they've seen it.`);
    await expect(held(red, "Not It")).toHaveCount(0);
    await expect(held(red, title)).toHaveCount(0);

    // Green sees whose doing it is, short of a name, and the stakes.
    const hint = green.locator(".inspect-hint"), discard = green.getByRole("button", { name: /^Discard/ });
    await inspect(green, title);
    await expect(green.locator(".card-inspection .active-seal")).toHaveText(/^ϟ Not It 0[23]:\d\d$/);
    await expect(hint).toHaveText("Another team passed you this. Miss it and you lose 5 min.");
    await expect(discard).toHaveCount(0);
    await close(green);

    // Missed, it's an ordinary challenge again and says what happened. Green
    // had no time to lose.
    await tell("pause");
    await tell("leave 2");
    await tell("resume");
    await expect(green.locator(".table-note")).toHaveText(`Time's up on ${title}. You can still finish it.`);
    await inspect(green, title);
    await expect(green.locator(".card-inspection .active-seal")).toHaveCount(0);
    await expect(hint).toHaveText("Not It ran out. You can still finish this.");
    await expect(green.locator(".swipe-commit")).toBeEnabled();
    await expect(discard).toHaveText("Discard · $20");
  }));

test("a choice of mandatory challenge is for one handoff, and starts no clock out of sight", ({ browser }) =>
  withGame(browser, async ({ spare, tell, open, held }) => {
    const [[first, title], [second], [passed, incoming]] = spare;
    for (const card of [first, second]) await tell(`grant Red ${card}`);
    // Green gets the only Not It, and a challenge to pass on with it.
    await tell("take Red not-it");
    for (const card of ["not-it", passed]) await tell(`grant Green ${card}`);
    await tell("owe Red");

    const red = await open("red");
    const choice = red.getByRole("dialog", { name: "Mandatory challenge" });
    const notice = red.locator(".claim-lock-notice");
    const slots = choice.locator(".card-slot"), chosen = choice.locator(".swipe-up.chosen");
    let seen = 0;
    red.on("request", req => { if (req.url().includes("acknowledge_card")) seen++; });
    await notice.getByRole("button").click();
    await expect(slots).toHaveCount(2);
    await held(choice, title).click();
    await expect(chosen).toHaveCount(1);

    // One passed to the team lands off the side of the card it has chosen, so
    // its clock waits until it's brought to the front.
    await tell(`play Green not-it Red ${passed}`);
    await expect(slots).toHaveCount(3);
    await red.waitForTimeout(2500);
    await expect(held(choice, incoming)).toHaveAccessibleName(/03:00 remaining$/);
    expect(seen).toBe(0);
    await held(choice, title).click();
    await expect(chosen).toHaveCount(0);
    await choice.getByRole("button", { name: "Next card" }).click();
    await choice.getByRole("button", { name: "Next card" }).click();
    await expect(held(choice, incoming)).toHaveAccessibleName(/02:5\d remaining$/);
    expect(seen).toBe(1);

    // While this phone hears nothing, a teammate answers with another card,
    // finishes it, and The Box changes hands again.
    await choice.getByRole("button", { name: "Previous card" }).click();
    await choice.getByRole("button", { name: "Previous card" }).click();
    await held(choice, title).click();
    await expect(chosen).toHaveCount(1);
    let hear = () => {};
    const quiet = new Promise<void>(resolve => { hear = resolve; });
    await red.route(/get_team_table/, async route => { await quiet; await route.continue(); });
    await tell(`pick Red ${second}`);
    await tell(`finish Red ${second}`);
    await tell("box Green");
    await expect(chosen).toHaveCount(1);
    hear();
    // It asks again, with nothing carried over.
    await expect(choice).toHaveCount(0);
    await expect(notice).toContainText("Choose the challenge that unlocks claims");
    await notice.getByRole("button").click();
    await expect(slots).toHaveCount(2);
    await expect(chosen).toHaveCount(0);
  }));
