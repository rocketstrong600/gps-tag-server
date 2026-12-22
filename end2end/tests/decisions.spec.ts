import { test, expect, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

// The Decision Model is a stub (see decisions_game.py) that answers by card:
// a confident pass, a confident fail, a coin toss, and one call that hangs
// until the server restarts. Chromium and Firefox use fake cameras for the
// photo; Playwright's Linux WebKit can't open the camera, so it sends only
// the typed answers.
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

test("the Decision Model approves, rejects and refers, and a restart resumes", async ({ browser, browserName }) => {
  test.setTimeout(120000);
  const server = spawn("python3", [path.join(__dirname, "../decisions_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: server.stdout });
  const waiting = new Map<string, { resolve: () => void, reject: (e: Error) => void }>();
  const seen = new Set<string>();
  // Resolves once the fixture prints `word` (now or already), and fails at
  // once if the fixture exits first.
  let exited: number | null | undefined;
  const gone = (word: string) => new Error(`Test server exited ${exited} before ${word}`);
  const heard = (word: string) => new Promise<void>((resolve, reject) => {
    if (seen.has(word)) resolve();
    else if (exited !== undefined) reject(gone(word));
    else waiting.set(word, { resolve, reject });
  });
  let fixture: any;
  const ready = new Promise<void>((resolve, reject) => {
    lines.on("line", line => {
      if (line.startsWith("FIXTURE ")) {
        fixture = JSON.parse(line.slice(8));
        resolve();
        return;
      }
      seen.add(line);
      waiting.get(line)?.resolve();
    });
    server.on("exit", code => {
      exited = code;
      reject(gone("FIXTURE"));
      waiting.forEach((wait, word) => wait.reject(gone(word)));
    });
    server.on("error", reject);
  });
  const contexts = [];
  try {
    await ready;
    const { url, red, admin, game } = fixture;
    const context = await browser.newContext({
      viewport: { width: 375, height: 667 }, hasTouch: true, reducedMotion: "reduce",
      permissions: browserName === "chromium" ? ["camera", "microphone"] : [],
    });
    contexts.push(context);
    await context.addCookies(red.cookies);
    const phone = await context.newPage();
    phone.on("pageerror", error => console.error(error.message));
    phone.setDefaultTimeout(10000);
    await phone.goto(url, { timeout: 30000 });
    const hand = phone.locator(".card-slot");
    await expect(hand).toHaveCount(4);
    const sheet = phone.locator(".evidence-sheet");
    const attempt = phone.locator(".checkpoint-list .attempt");
    const rejection = phone.locator(".rejection");
    const open = async (title: string) => {
      await phone.getByRole("button", { name: new RegExp(`^${title}\\.`) }).press("Enter");
      await phone.locator(".inspect-actions").getByText("Proof", { exact: true }).tap();
    };
    const prove = async (page: Page, title: string) => {
      await open(title);
      await page.locator(".checkpoint-list li > button").first().tap();
      await expect(sheet).toBeVisible();
    };
    const answer = async (title: string, text: string) => {
      await prove(phone, title);
      await sheet.getByLabel("Your answer").fill(text);
      await sheet.getByRole("button", { name: "Send answer" }).tap();
      await expect(sheet).toBeHidden();
    };
    const putAway = async () => {
      await phone.keyboard.press("Escape");
      await expect(phone.locator(".card-inspection")).toHaveCount(0);
    };

    let held = 4;
    if (browserName !== "webkit") {
      // A photo the model is sure of: approved, paid, and the card is done.
      await prove(phone, "Statue Spotter");
      await expect.poll(() => sheet.locator("video.viewfinder")
        .evaluate(v => (v as HTMLVideoElement).videoWidth)).toBeGreaterThan(0);
      await sheet.getByRole("button", { name: "Take photo" }).tap();
      await sheet.getByRole("button", { name: "Send" }).tap();
      await expect(sheet).toBeHidden();
      await heard("IMAGE");
      await expect(hand).toHaveCount(--held);
    }

    // A confident fail: rejected with a reason that doesn't give the answer
    // away, and the card allows an appeal.
    await answer("Riddle Me", "A door");
    await expect(phone.locator(".checkpoint-list")).toBeHidden();
    await expect(rejection).toContainText("wasn't accepted");
    await expect(rejection.locator(".rejection-reason")).toHaveText("That answer wasn't accepted.");
    await rejection.getByRole("button", { name: "Appeal to the Gamemaster" }).tap();
    await expect(rejection).toHaveCount(0);
    await expect(attempt).toHaveText("Appealed to the Gamemaster");
    await putAway();

    // A coin toss goes to the Gamemaster.
    await answer("Coin Toss", "Heads");
    await expect(attempt).toHaveText("With the Gamemaster");
    await putAway();

    // The server stops mid-call. Restarted, it asks again at once instead of
    // waiting out the lease, and the phone hears the result.
    await answer("Slow Proof", "Something");
    await heard("HUNG");
    await expect(attempt).toHaveText("Checking…");
    await putAway();
    server.stdin.write("restart\n");
    await heard("RESTARTED");
    await expect(hand).toHaveCount(--held, { timeout: 20000 });

    // The Gamemaster sees what the model said about each.
    const desk = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    contexts.push(desk);
    await desk.addCookies(admin);
    const gm = await desk.newPage();
    gm.on("pageerror", error => console.error(error.message));
    gm.setDefaultTimeout(10000);
    await gm.goto(url + "/admin/game/" + game, { timeout: 30000 });
    const queue = gm.locator("section[aria-labelledby=review-queue]");
    await expect(queue.getByRole("article")).toHaveCount(2);
    // One attempt is open at a time.
    const review = async (title: string) => {
      const article = queue.getByRole("article", { name: title });
      const head = article.locator(".review-head");
      if (await head.getAttribute("aria-expanded") !== "true") await head.click();
      await expect(article.locator(".review-body")).toBeVisible();
      return article;
    };
    const riddle = await review("Riddle Me");
    await expect(riddle).toContainText("The team appealed");
    await expect(riddle).toContainText("Answer: A door");
    await expect(riddle.getByRole("row", { name: /piano or a keyboard/ })).toContainText("2% Fail");
    const coin = await review("Coin Toss");
    await expect(coin).toContainText("The Decision Model wasn't sure");
    await expect(coin.getByRole("row", { name: /call it right/ })).toContainText("50% Unsure");

    // The appeal wins; the coin toss doesn't, and can't be appealed again.
    await (await review("Riddle Me")).getByRole("button", { name: "Approve" }).click();
    await expect(hand).toHaveCount(--held);
    // The next attempt opens by itself.
    await expect(queue.getByRole("article")).toHaveCount(1);
    await expect(coin.locator(".review-body")).toBeVisible();
    await coin.getByRole("button", { name: "Reject…" }).click();
    await coin.getByRole("button", { name: "Reject", exact: true }).click();
    await expect(queue.getByRole("article")).toHaveCount(0);
    // The verdict opens the card at its checkpoints by itself.
    await expect(phone.locator(".card-inspection .card-details.shown")).toBeVisible();
    await expect(phone.locator(".inspect-actions").getByText("Front", { exact: true })).toBeVisible();
    await expect(phone.locator(".checkpoint-list")).toBeHidden();
    await expect(rejection.locator(".rejection-reason")).toHaveText("The Gamemaster didn't accept this.");
    await expect(rejection.getByRole("button", { name: "Try again" })).toBeVisible();
    await expect(phone.getByRole("button", { name: "Appeal to the Gamemaster" })).toHaveCount(0);
  } finally {
    await Promise.all(contexts.map(context => context.close()));
    server.stdin.end();
  }
});
