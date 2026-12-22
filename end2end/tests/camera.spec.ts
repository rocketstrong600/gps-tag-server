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
    const { url, red, admin, game } = fixture;
    const open = async (permissions: string[], refuse = false) => {
      const context = await browser.newContext({
        viewport: { width: 375, height: 667 }, hasTouch: true, reducedMotion: "reduce",
        geolocation: AWAY,
        permissions: browserName === "chromium"
          ? permissions
          : permissions.filter(p => p === "geolocation"),
      });
      contexts.push(context);
      await context.addCookies(red.cookies);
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
      await expect(page.locator(".card-slot")).toHaveCount(5);
      return page;
    };
    // Open a held card's proof and tap its row.
    const prove = async (page: Page, title: string) => {
      await page.getByRole("button", { name: new RegExp(`^${title}\\.`) }).press("Enter");
      await page.locator(".inspect-actions").getByText("Proof", { exact: true }).tap();
      await page.locator(".checkpoint-list li > button").first().tap();
      await expect(page.locator(".evidence-sheet")).toBeVisible();
    };
    const attempt = (page: Page) => page.locator(".checkpoint-list .attempt");
    const rejection = (page: Page) => page.locator(".rejection");
    const putAway = async (page: Page) => {
      await page.keyboard.press("Escape");
      await expect(page.locator(".card-inspection")).toHaveCount(0);
    };

    const phone = await open(["camera", "microphone", "geolocation"]);
    const sheet = phone.locator(".evidence-sheet");

    if (browserName !== "webkit") {
      // A photo: shutter, review, send. Nobody can check it but the Gamemaster.
      await prove(phone, "Historian");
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
      await expect(attempt(phone)).toHaveText("With the Gamemaster");
      await expect(phone.locator(".checkpoint-list li > button").first()).toBeDisabled();
      await putAway(phone);

      // A clip stops by itself at its three-second limit.
      await prove(phone, "Pedestrian");
      await sheet.getByRole("button", { name: "Start recording" }).tap();
      await expect(sheet.getByRole("timer")).toHaveClass(/recording/);
      await expect(sheet.locator("video.take")).toBeVisible({ timeout: 8000 });
      await sheet.getByRole("button", { name: "Send" }).tap();
      await expect(sheet).toBeHidden({ timeout: 15000 });
      await expect(attempt(phone)).toHaveText("With the Gamemaster");
      await putAway(phone);
    }

    // A typed answer.
    await prove(phone, "The Holy Mouth");
    const send = sheet.getByRole("button", { name: "Send answer" });
    await expect(send).toBeDisabled();
    await sheet.getByLabel("Your answer").fill("The Trinity Inlet");
    await send.tap();
    await expect(sheet).toBeHidden();
    await expect(attempt(phone)).toHaveText("With the Gamemaster");
    await putAway(phone);

    // A location the rule refuses at once, and the appeal it allows.
    await prove(phone, "Lagoon Dip");
    await sheet.getByRole("button", { name: "Send my location" }).tap();
    await expect(sheet).toBeHidden();
    await expect(phone.locator(".checkpoint-list")).toBeHidden();
    await expect(rejection(phone)).toContainText("wasn't accepted");
    await expect(rejection(phone).locator(".rejection-reason")).toHaveText(/You were about 4\d0 m from the spot/);
    await rejection(phone).getByRole("button", { name: "Appeal to the Gamemaster" }).tap();
    await expect(attempt(phone)).toHaveText("Appealed to the Gamemaster");
    await expect(phone.getByRole("button", { name: "Appeal to the Gamemaster" })).toHaveCount(0);
    await putAway(phone);

    // A phone that refused the camera hears why, rather than an error.
    if (browserName !== "webkit") {
      const refused = await open(["geolocation"], true);
      await prove(refused, "Bird Watcher");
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
      await expect((await entry("Pedestrian")).locator("video.review-media")).toHaveCount(1);
    }
    const riddle = await entry("The Holy Mouth");
    // The card sits beside the proof, drawn from the queue's own catalog.
    await expect(riddle.locator(".review-card .game-card-stage")).toBeVisible();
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
    // The verdict opens the card at its checkpoints by itself.
    await expect(phone.locator(".card-inspection .card-details.shown")).toBeVisible();
    await expect(phone.locator(".inspect-actions").getByText("Front", { exact: true })).toBeVisible();
    await expect(phone.locator(".checkpoint-list")).toBeHidden();
    await expect(rejection(phone).locator(".rejection-reason")).toHaveText("Still too far away");
    await expect(phone.getByRole("button", { name: "Appeal to the Gamemaster" })).toHaveCount(0);
    await putAway(phone);
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});
