import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

// Each browser's fake camera and microphone. Headless Chromium grants media
// only with its fake prompt, and Firefox's fake devices skip the prompt.
// Playwright's Linux WebKit can't run media here (its GStreamer pipeline kills
// the page as soon as the camera view opens) and has no MediaRecorder, so it
// runs only the flows without a camera.
test.use({
  launchOptions: [async ({ browserName }, use) => {
    await use(browserName === "chromium"
      ? { args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"] }
      : browserName === "firefox"
        ? { firefoxUserPrefs: {
            "media.navigator.streams.fake": true,
            "media.navigator.permission.disabled": true,
          } }
        : {});
  }, { scope: "worker" }],
});

// About 400 m north of the card's spot.
const AWAY = { latitude: -16.9154, longitude: 145.7781, accuracy: 10 };

test("photo, clip, answer and location proofs, an appeal and the review queue", async ({ browser, browserName }) => {
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../camera_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({ input: server.stdout });
    const fixture = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const { url, red, blue, admin, game } = fixture;
    const open = async (permissions: string[], refuse = false, team = red, cards = 5) => {
      const context = await browser.newContext({
        viewport: { width: 375, height: 667 }, hasTouch: true, reducedMotion: "reduce",
        geolocation: AWAY,
        permissions: browserName === "chromium"
          ? permissions
          : permissions.filter(p => p === "geolocation"),
      });
      contexts.push(context);
      await context.addCookies(team.cookies);
      // The fake devices can't be refused, so a refusal is the browser's own error.
      if (refuse) await context.addInitScript(() => {
        navigator.mediaDevices.getUserMedia = () =>
          Promise.reject(new DOMException("Permission denied", "NotAllowedError"));
      });
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.on("console", m => { if (m.type() === "error") console.error(m.text().slice(0, 650)); });
      page.setDefaultTimeout(10000);
      await page.goto(url, { timeout: 30000 });
      await expect(page.locator(".card-slot")).toHaveCount(cards);
      return page;
    };
    // Hold a card up, and tap what the tab on its edge asks for.
    const hold = (page: Page, title: string) =>
      page.getByRole("button", { name: new RegExp(`^${title}\\.`) }).press("Enter");
    const tab = (page: Page) => page.locator(".card-inspection[open] .swipe-cue");
    const prove = async (page: Page, title: string, asks: string) => {
      await hold(page, title);
      await expect(tab(page)).toHaveText(asks);
      await tab(page).tap();
      await expect(page.locator(".evidence-sheet")).toBeVisible();
    };
    const rejection = (page: Page) => page.locator(".rejection");
    const putAway = async (page: Page) => {
      await page.keyboard.press("Escape");
      await expect(page.locator(".card-inspection")).toHaveCount(0);
    };

    const phone = await open(["camera", "microphone", "geolocation"]);
    const sheet = phone.locator(".evidence-sheet");

    if (browserName !== "webkit") {
      // A photo: shutter, review, send. Nobody can check it but the Gamemaster.
      // The card is swiped up to its camera. Pulled back down, it opens nothing.
      await hold(phone, "Historian");
      await expect(tab(phone)).toHaveText("Photo");
      const card = (await phone.locator(".swipe-up").boundingBox())!;
      const [x, y] = [card.x + card.width / 2, card.y + card.height / 2];
      const drag = async (...heights: number[]) => {
        await phone.mouse.move(x, y);
        await phone.mouse.down();
        for (const up of heights) await phone.mouse.move(x, y - up);
      };
      await drag(20, 60, 120);
      await expect(phone.locator(".swipe-up")).toHaveClass(/will-commit/);
      for (const up of [80, 30, 0]) await phone.mouse.move(x, y - up);
      await phone.waitForTimeout(100);
      await phone.mouse.move(x, y + 1);
      await phone.mouse.up();
      await expect(phone.locator(".swipe-up")).not.toHaveClass(/dragging/);
      await expect(sheet).toBeHidden();
      await drag(20, 60, 120, 180);
      await phone.mouse.up();
      await expect(sheet).toBeVisible();
      await expect(sheet.getByRole("heading")).toHaveText("Historian");
      const shutter = sheet.getByRole("button", { name: "Take photo" });
      await expect(shutter).toBeVisible();
      await expect.poll(() => sheet.locator("video.viewfinder")
        .evaluate(v => (v as HTMLVideoElement).videoWidth)).toBeGreaterThan(0);
      await shutter.tap();
      await expect(sheet.locator("img.take")).toBeVisible();
      await sheet.getByRole("button", { name: "Retake" }).tap();
      await expect(sheet.locator("img.take")).toHaveCount(0);
      await shutter.tap();
      // The card asks the team to label the photo before it can go.
      const sendPhoto = sheet.getByRole("button", { name: "Send" });
      await expect(sendPhoto).toBeDisabled();
      await sheet.getByLabel("Which monument is it?").fill("The Cenotaph");
      await sendPhoto.tap();
      await expect(sheet).toBeHidden();
      // The card stays in the hand, and says so there too.
      await expect(tab(phone)).toHaveText("With the Gamemaster");
      await expect(phone.locator(".swipe-commit")).toBeDisabled();
      await putAway(phone);
      const waiting = phone.getByRole("button", { name: /^Historian\..*With the Gamemaster/ });
      await expect(phone.locator(".card-slot").filter({ has: waiting }).locator(".check-mark.waiting")).toHaveCount(1);

      // A clip stops by itself at its three-second limit.
      await prove(phone, "Pedestrian", "Clip");
      await sheet.getByRole("button", { name: "Start recording" }).tap();
      await expect(sheet.getByRole("timer")).toHaveClass(/recording/);
      await expect(sheet.locator("video.take")).toBeVisible({ timeout: 8000 });
      await sheet.getByRole("button", { name: "Send" }).tap();
      await expect(sheet).toBeHidden({ timeout: 15000 });
      await expect(tab(phone)).toHaveText("With the Gamemaster");
      await putAway(phone);
    }

    // A typed answer.
    await prove(phone, "The Holy Mouth", "Answer");
    const send = sheet.getByRole("button", { name: "Send answer" });
    await expect(send).toBeDisabled();
    await sheet.getByLabel("Your answer").fill("The Trinity Inlet");
    await send.tap();
    await expect(sheet).toBeHidden();
    await expect(tab(phone)).toHaveText("With the Gamemaster");
    await putAway(phone);

    // A location the rule refuses at once, and the appeal it allows.
    await prove(phone, "Lagoon Dip", "Location");
    await sheet.getByRole("button", { name: "Send my location" }).tap();
    await expect(sheet).toBeHidden();
    await expect(rejection(phone)).toContainText("Location wasn't accepted");
    await expect(rejection(phone).locator(".rejection-reason")).toHaveText(/You were about 4\d0 m from the spot/);
    // The tab sends it again, and it's turned down again.
    await expect(tab(phone)).toHaveText("Retry");
    await tab(phone).tap();
    await sheet.getByRole("button", { name: "Send my location" }).tap();
    await expect(sheet).toBeHidden();
    await expect(tab(phone)).toHaveText("Retry");
    // Opened again later, the card opens at the reason.
    await putAway(phone);
    await expect(phone.locator(".check-mark.refused")).toHaveCount(1);
    await hold(phone, "Lagoon Dip");
    await rejection(phone).getByRole("button", { name: "Appeal to the Gamemaster" }).tap();
    await expect(tab(phone)).toHaveText("Appealed to the Gamemaster");
    await expect(phone.getByRole("button", { name: "Appeal to the Gamemaster" })).toHaveCount(0);
    await putAway(phone);

    // A phone that refused the camera hears why, rather than an error.
    if (browserName !== "webkit") {
      const refused = await open(["geolocation"], true);
      await prove(refused, "Bird Watcher", "Photo");
      await expect(refused.locator(".camera-blocked"))
        .toContainText("Access to the camera is blocked");
      await refused.getByRole("button", { name: "Close the camera" }).tap();
      await expect(refused.locator(".evidence-sheet")).toBeHidden();
    }

    // The Gamemaster's queue: each attempt with its evidence and why it's there.
    const desk = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    contexts.push(desk);
    await desk.addCookies(admin);
    const gm = await desk.newPage();
    gm.on("pageerror", error => console.error(error.message));
    gm.setDefaultTimeout(10000);
    await gm.goto(url + "/admin/game/" + game, { timeout: 30000 });
    const queue = gm.locator("section[aria-labelledby=review-queue]");
    // One attempt is open at a time.
    const entry = async (title: string) => {
      const article = queue.getByRole("article", { name: title });
      const head = article.locator(".review-head");
      if (await head.getAttribute("aria-expanded") !== "true") await head.click();
      await expect(article.locator(".review-body")).toBeVisible();
      return article;
    };
    await expect(queue.getByRole("article")).toHaveCount(browserName === "webkit" ? 2 : 4);
    if (browserName !== "webkit") {
      const photo = await entry("Historian");
      await expect(photo).toContainText("Which monument is it? The Cenotaph");
      await expect.poll(() => photo.locator(".review-photo img")
        .evaluate(img => (img as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
      await expect(photo.locator(".team-reference")).toHaveCount(2);
      if (process.env.SHOTS) await photo.screenshot({ path: `${process.env.SHOTS}/review.png` });
      await expect(photo.locator(".team-reference").first()).toContainText("Red");
      await expect(photo.locator(".team-reference").last()).toContainText("Blue");
      await expect(photo.locator(".team-reference").filter({ hasText: "Hunted" })).toHaveCount(1);
      await expect((await entry("Pedestrian")).locator("video.review-media")).toHaveCount(1);
    }
    const riddle = await entry("The Holy Mouth");
    // The card sits beside the proof, drawn from the queue's own catalog.
    await expect(riddle.locator(".review-asked .game-card-stage")).toBeVisible();
    await expect(riddle).toContainText("Answer: The Trinity Inlet");
    await expect(riddle.getByLabel("Gamemaster notes")).toContainText("Check the proposed Cairns venue");
    const lagoon = await entry("Lagoon Dip");
    await expect(lagoon).toContainText("The team appealed");
    await expect(lagoon).toContainText(/Rejected automatically: You were about 4\d0 m from the spot/);
    await expect(lagoon).toContainText(/They were 4\d\d m from the target, which allows 50 m/);
    await expect(lagoon.locator(".sector-map")).toBeVisible();

    // Upholding the rejection is final; approving pays and finishes the card.
    await lagoon.getByRole("button", { name: "Reject…" }).click();
    await lagoon.getByLabel("Reason for the team (optional)").fill("Still too far away");
    await lagoon.getByRole("button", { name: "Reject", exact: true }).click();
    await expect(lagoon).toHaveCount(0);
    await (await entry("The Holy Mouth")).getByRole("button", { name: "Approve" }).click();
    await expect(riddle).toHaveCount(0);
    await expect(phone.locator(".card-slot")).toHaveCount(4);
    // The verdict opens the card at the reason by itself.
    await expect(phone.locator(".card-inspection .card-details.shown")).toBeVisible();
    await expect(phone.locator(".inspect-actions").getByText("Front", { exact: true })).toBeVisible();
    await expect(rejection(phone).locator(".rejection-reason")).toHaveText("Still too far away");
    await expect(phone.getByRole("button", { name: "Appeal to the Gamemaster" })).toHaveCount(0);
    await putAway(phone);

    // Steps in any order: the tab offers the list, and each row its own form.
    const other = await open(["camera", "microphone", "geolocation"], false, blue, 2);
    await hold(other, "City Loop");
    await expect(tab(other)).toHaveText("Steps");
    await expect(other.locator(".inspect-actions").getByText("Checkpoints")).toHaveCount(0);
    await tab(other).tap();
    await expect(tab(other)).toBeHidden();
    const plaque = other.getByRole("button", { name: /^Plaque, / });
    await plaque.tap();
    const form = other.locator(".evidence-sheet");
    await expect(form.locator(".camera-title")).toHaveText("City LoopPlaque");
    await expect(form.locator(".camera-brief")).toHaveText("$30");
    await form.getByLabel("Your answer").fill("1926");
    await form.getByRole("button", { name: "Send answer" }).tap();
    await expect(form).toBeHidden();
    await expect(plaque).toBeDisabled();
    await expect(other.getByRole("button", { name: /^Library, / })).toBeEnabled();
    // A silent clip. Firefox never stops one whose format names an audio codec.
    if (browserName !== "webkit") {
      const bridge = other.getByRole("button", { name: /^Bridge, / });
      await bridge.tap();
      await expect(form).toBeVisible();
      await expect.poll(() => form.locator("video.viewfinder")
        .evaluate(v => (v as HTMLVideoElement).videoWidth)).toBeGreaterThan(0);
      const record = async () => {
        await form.getByRole("button", { name: "Start recording" }).tap();
        await expect(form.getByRole("timer")).toHaveClass(/recording/);
        await other.waitForTimeout(800);
        await form.getByRole("button", { name: "Stop recording" }).tap();
      };
      // A recorder that ignores Stop gives the camera back, ready to try again.
      await other.evaluate(() => {
        const stop = MediaRecorder.prototype.stop;
        MediaRecorder.prototype.stop = () => { MediaRecorder.prototype.stop = stop; };
      });
      await record();
      await expect(form.getByRole("alert")).toHaveText("Couldn't finish the recording. Try again.");
      await record();
      await expect(form.locator("video.take")).toBeVisible();
      await expect(form.getByRole("alert")).toBeEmpty();
      await form.getByRole("button", { name: "Send" }).tap();
      await expect(form).toBeHidden({ timeout: 15000 });
      await expect(bridge).toBeDisabled();
      const reviewBridge = queue.getByRole("article", { name: "City Loop" }).filter({ hasText: "Bridge" });
      await reviewBridge.locator(".review-head").click();
      await expect(reviewBridge.locator("video.review-media")).toHaveCount(1);
    }
    await putAway(other);

    // Steps in order: the tab holds the next one, once the last is approved.
    if (browserName !== "webkit") {
      await prove(other, "Rainbows", "Red");
      await expect.poll(() => form.locator("video.viewfinder")
        .evaluate(v => (v as HTMLVideoElement).videoWidth)).toBeGreaterThan(0);
      await form.getByRole("button", { name: "Take photo" }).tap();
      await form.getByRole("button", { name: "Send" }).tap();
      await expect(form).toBeHidden();
      await expect(tab(other)).toHaveText("With the Gamemaster");
      const rings = other.locator(".card-inspection .card-lock .check-mark");
      await expect(rings.first()).toHaveClass(/waiting/);
      await (await entry("Rainbows")).getByRole("button", { name: "Approve" }).click();
      await expect(tab(other)).toHaveText("Orange");
      await expect(rings.first()).toHaveClass(/done/);
      await expect(rings.nth(2)).toHaveClass(/locked/);
    }
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});

test("a team takes a lobby photo, and the Gamemaster and players see it through the start", async ({ browser, browserName }) => {
  test.skip(browserName === "webkit", "No working camera in Linux WebKit");
  test.setTimeout(60000);
  const server = spawn("python3", [path.join(__dirname, "../curse_shop_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({ input: server.stdout });
    const { url, game, admin, red } = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const open = async (cookies: Parameters<BrowserContext["addCookies"]>[0], route: string) => {
      const context = await browser.newContext({
        viewport: { width: 375, height: 667 }, reducedMotion: "reduce",
        permissions: browserName === "chromium" ? ["camera"] : [],
      });
      contexts.push(context);
      await context.addCookies(cookies);
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.setDefaultTimeout(12000);
      await page.goto(url + route, { timeout: 30000 });
      return page;
    };
    const gm = await open(admin, "/admin/game/" + game + "?tab=setup");
    const player = await open(red.cookies, "/");
    const camera = player.getByRole("dialog", { name: "Team photo" });
    const shoot = async () => {
      await expect.poll(() => camera.locator("video").evaluate(v => (v as HTMLVideoElement).videoWidth))
        .toBeGreaterThan(0);
      await camera.getByRole("button", { name: "Take photo" }).click();
      await expect(camera.locator("img.take")).toBeVisible();
    };
    if (process.env.SHOTS) await player.screenshot({ path: `${process.env.SHOTS}/lobby.png` });
    await player.getByRole("button", { name: "Take team photo" }).click();
    await expect(camera.locator("video")).toHaveClass(/mirror/);
    await shoot();
    await camera.getByRole("button", { name: "Retake" }).click();
    await shoot();
    await camera.getByRole("button", { name: "Send" }).click();
    await expect(camera).toBeHidden();
    await expect(player.getByRole("button", { name: "Retake team photo" })).toBeVisible();
    const preview = gm.locator("#teams .team-photo img");
    await preview.scrollIntoViewIfNeeded();
    await expect.poll(() => preview.evaluate(img => (img as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
    const src = (await preview.getAttribute("src"))!;
    // Everyone playing sees who's on the team, in the lobby and once it starts.
    const picture = player.getByRole("button", { name: /^Team photo of Red/ });
    await expect(picture.locator("img")).toHaveAttribute("src", src + "/small");
    await gm.getByRole("button", { name: "Start game" }).first().click();
    const start = gm.getByRole("dialog", { name: "Start the game?" });
    await expect(start).toContainText("Missing team photos for Blue.");
    await start.getByRole("button", { name: "Start game" }).click();
    await player.getByRole("button", { name: "Scoreboard", exact: true }).click();
    await expect(picture).toBeVisible();
    await gm.getByRole("tab", { name: "Live" }).click();
    await gm.locator(".row-button").filter({ hasText: "Red" }).click();
    const photo = gm.locator(".team-sheet .team-photo");
    await expect(photo.locator("img")).toHaveAttribute("src", src);
    if (process.env.SHOTS) await gm.screenshot({ path: `${process.env.SHOTS}/team-sheet.png` });
    await photo.click();
    await expect(gm.locator(".photo-view[open]")).toBeVisible();
    await gm.keyboard.press("Escape");
    await expect(gm.locator(".team-sheet[open]")).toBeVisible();
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});
