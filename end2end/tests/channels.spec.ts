import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("a card that has to wait says what for and how long", async ({ browser }) => {
  test.setTimeout(120000);
  const server = spawn("python3", [path.join(__dirname, "../channel_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({input: server.stdout});
    let done = () => {};
    const fixture = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
        if (line === "DONE") done();
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const tell = (line: string) => new Promise<void>(resolve => {
      done = resolve;
      server.stdin!.write(line + "\n");
    });
    const open = async (team: string) => {
      const context = await browser.newContext({ viewport: { width: 375, height: 667 }, reducedMotion: "reduce" });
      contexts.push(context);
      await context.addCookies(fixture[team].cookies);
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.setDefaultTimeout(15000);
      await page.goto(fixture.url + "/", { timeout: 30000 });
      return page;
    };
    const held = (page: Page, title: string) => page.getByRole("button", { name: new RegExp(`^${title}\\.`) });
    const inspect = async (page: Page, title: string) => {
      await held(page, title).press("Enter");
      await expect(page.getByRole("dialog")).toBeVisible();
    };
    const close = async (page: Page) => {
      await page.keyboard.press("Escape");
      await expect(page.locator(".card-inspection")).toHaveCount(0);
    };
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
    await inspect(red, "Not It");
    await expect(tab).toHaveText("Play");
    await swipe.press("Enter");
    const tray = red.locator(".play-teams");
    await expect(tray.getByRole("radio", { name: "Blue" })).toBeDisabled();
    await expect(tray.getByRole("radio", { name: "Blue" })).toHaveText("BlueBusy for now");
    await expect(tray.getByRole("radio", { name: "Green" })).toBeEnabled();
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
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
});
