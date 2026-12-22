import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createInterface } from "node:readline";
import path from "node:path";

// The answers depend on where The Box is, so a test Box has to say: see
// live_box.py for building it.
const BOX = process.env.TEST_BOX ?? path.join(__dirname, "../../../gps-tag-box/target/debug/examples/test_box");
type Place = { latitude: number, longitude: number };

/** Run `body` with Red's phone, 600 m south-west of The Box. */
async function hunting(newContext: (at: Place) => Promise<BrowserContext>,
  body: (page: Page, context: BrowserContext) => Promise<void>, before?: () => void) {
  const server = spawn("python3", [path.join(__dirname, "../intel_game.py")],
    { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, TEST_BOX: BOX } });
  let context: BrowserContext | undefined;
  try {
    const lines = createInterface({ input: server.stdout });
    const { url, red } = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    context = await newContext({ latitude: -16.9226, longitude: 145.7741 });
    await context.addCookies(red.cookies);
    // The map's tiles come from the internet. A blank style keeps the test offline.
    await context.route("https://tiles.openfreemap.org/**", r => r.request().url().includes("/styles/")
      ? r.fulfill({ json: {
          version: 8,
          glyphs: "https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf",
          sources: {},
          layers: [{ id: "background", type: "background", paint: { "background-color": "#808080" } }],
        } })
      : r.fulfill({ status: 200, contentType: "application/x-protobuf", body: "" }));
    if (before) await context.addInitScript(before);
    const page = await context.newPage();
    page.on("pageerror", error => console.error(error.message));
    page.setDefaultTimeout(15000);
    await page.goto(url + "/", { timeout: 30000 });
    await page.locator(".card-slot").first().waitFor();
    await body(page, context);
  } finally {
    await context?.close();
    server.stdin?.end();
  }
}

/** Play `title` from the hand, with the button a keyboard reaches. */
async function play(page: Page, title: string) {
  await page.getByRole("button", { name: new RegExp(`^${title}\\.`) }).first().click({ force: true });
  await page.locator(".card-inspection[open] .swipe-commit").press("Enter");
  return page.getByRole("dialog", { name: title });
}

const phone = (browser: any, browserName: string) => (at: Place): Promise<BrowserContext> => browser.newContext({
  viewport: { width: 390, height: 780 },
  permissions: ["geolocation"],
  geolocation: { ...at, accuracy: 6 },
  // Firefox has no touch emulation to ask for.
  ...(browserName === "firefox" ? {} : { hasTouch: true }),
});

test.beforeEach(() => {
  test.skip(!existsSync(BOX), "Build the test Box first: see end2end/live_box.py");
  test.setTimeout(120000);
});

test("a power-up's answer is drawn on its card, in ink that suits it", async ({ browser, browserName }) => {
  await hunting(phone(browser, browserName), async page => {
    // One that answers at once leaves the hand and comes back with its answer.
    let card = await play(page, "Farsighted");
    await expect(card.locator(".reading-headline")).toHaveText("Yes");
    await expect(card.locator(".reading-text")).toContainText(/^The Box is within \d+ m of you\./);
    await expect(card.locator(".range")).toHaveAttribute("data-outcome", "inside");
    await expect(card.locator(".card-reading")).toHaveAttribute("data-tone", "light");
    // It turns to its front and back.
    await card.getByRole("button", { name: "Front" }).click();
    await expect(card.locator(".card-reading")).toHaveAttribute("aria-hidden", "true");
    await card.getByRole("button", { name: "Answer" }).click();
    await expect(card.locator(".card-reading")).toHaveAttribute("aria-hidden", "false");
    await card.getByRole("button", { name: "Close" }).click();
    await expect(page.getByRole("button", { name: /^Farsighted\./ })).toHaveCount(0);

    if (await page.evaluate(() => !!document.createElement("canvas").getContext("webgl2"))) {
      card = await play(page, "Echo");
      await expect(card.getByText("The Box is in Esplanade.")).toBeVisible();
      await expect(card.locator(".sector-map canvas")).toBeVisible();
      await card.getByRole("button", { name: "Close" }).click();
    }

    // The Log lists what the team has learned, and each opens its card.
    await page.locator(".drawer-handle.right").click();
    await page.getByRole("button", { name: /^Take-Out/ }).click();
    card = page.getByRole("dialog", { name: "Take-Out" });
    await expect(card.locator(".reading-name")).toHaveText("Coral Diner");
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Scrying/ }).click();
    card = page.getByRole("dialog", { name: "Scrying" });
    await expect(card.getByRole("img", { name: "Their photo" })).toBeVisible();
    // The starter pack's card is dark and has no face for readings.
    await expect(card.locator(".card-reading.on-sheet")).toHaveAttribute("data-tone", "dark");
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Farsighted/ }).click();
    await expect(page.getByRole("dialog", { name: "Farsighted" }).locator(".range")).toBeVisible();
  });
});

test("Thermometer keeps its readings on the card", async ({ browser, browserName }) => {
  // Its simulated locations carry a time far in the future, so the page never
  // asks for a newer one.
  test.skip(browserName === "webkit", "Playwright's WebKit can't walk");
  await hunting(phone(browser, browserName), async (page, context) => {
    const card = await play(page, "Thermometer");
    const headline = card.locator(".reading-headline");
    const lit = card.locator(".gauge .lit");
    // Each card rolls its own scale, so 600 m is one or the other.
    await expect(headline).toHaveText(/^(Lukewarm|Warm)$/);
    await expect(lit).toHaveText(await headline.innerText());
    await expect(card.locator(".reading-text")).toContainText("Reading 1 of 4.");
    await expect(card.locator(".reading-mark")).toHaveCount(1);
    const move = async (latitude: number, longitude: number) => {
      await context.setGeolocation({ latitude, longitude, accuracy: 6 });
      // The page may reuse a location up to 5 seconds old.
      await page.waitForTimeout(5500);
      await card.getByRole("button", { name: /Take a reading/ }).click();
    };
    await move(-16.9187, 145.7781);
    await expect(headline).toHaveText("You're on fire");
    await expect(card.locator(".reading-text")).toContainText("warmer than the last one");
    await expect(card.locator(".reading-mark.newest .flame")).toBeVisible();
    await move(-16.9586, 145.7781);
    await expect(headline).toHaveText("Really cold");
    await expect(lit).toHaveText("Really cold");
    await expect(card.locator(".reading-text")).toContainText("colder than the last one");
    await expect(card.locator(".reading-mark")).toHaveCount(3);
    await expect(card.locator(".reading-mark.newest")).toHaveClass(/really-cold/);
    // Tapping the card turns it to its front, and it opens at its readings again.
    await card.getByRole("button", { name: "Front" }).click();
    await expect(card.getByRole("button", { name: "Readings", exact: true }).last()).toBeVisible();
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Thermometer\./ }).first().click({ force: true });
    await expect(headline).toHaveText("Really cold");
  });
});

// From where Red stands The Box is 44° from true north, and a compass there
// points 7° east of it.

/** Turn an Android phone lying flat to `heading`, from magnetic north. */
const turn = (page: Page, heading: number) => page.evaluate(heading => {
  const angles = { alpha: (360 - heading) % 360, beta: 0, gamma: 0, absolute: true };
  window.dispatchEvent(Object.assign(new Event("deviceorientationabsolute"), angles));
}, heading);

test("Dowsing's compass turns with the phone", async ({ browser, browserName }) => {
  await hunting(phone(browser, browserName), async (page, context) => {
    let reads = 0;
    page.on("request", r => { if (r.url().includes("read_bearing")) reads += 1; });
    const card = await play(page, "Dowsing");
    const headline = card.locator(".reading-headline");
    await expect(card.locator(".reading-text")).toHaveText(/^The Box is 44° NE from you\./);
    await expect(card.locator(".compass .needle")).toBeVisible();
    await turn(page, 0);
    await expect(headline).toHaveText("Turn right 35°");
    await expect(card.locator(".compass")).not.toHaveAttribute("data-facing");
    await expect(card.getByText("Hold your phone flat and away from metal.")).toBeVisible();
    // A turn takes a moment to settle, so the last events land after it.
    const face = async (heading: number, words: string) => {
      await expect(async () => {
        await turn(page, heading);
        await expect(headline).toHaveText(words, { timeout: 100 });
      }).toPass({ timeout: 5000 });
    };
    await face(37, "Straight ahead");
    await expect(card.locator(".compass")).toHaveAttribute("data-facing", "");
    await face(217, "Behind you");
    // Past north the short way: the dial goes on under 0 rather than back round.
    await face(37, "Straight ahead");
    await face(300, "Turn right 95°");
    const style = await card.locator(".compass").getAttribute("style");
    expect(Math.abs(Number(/--heading: (-?[\d.]+)deg/.exec(style!)![1]))).toBeLessThan(360);

    // It reads on its own while it shows, and stops while it doesn't.
    const before = reads;
    await expect.poll(() => reads, { timeout: 10000 }).toBeGreaterThan(before);
    await card.getByRole("button", { name: "Front" }).click();
    await page.waitForTimeout(500);
    const turned = reads;
    await page.waitForTimeout(6000);
    expect(reads).toBe(turned);
    await card.getByRole("button", { name: "Compass", exact: true }).last().click();
    await expect.poll(() => reads).toBeGreaterThan(turned);

    // The first bearing stays in the Log, with north at the top.
    await card.getByRole("button", { name: "Close" }).click();
    await page.locator(".drawer-handle.right").click();
    await page.getByRole("button", { name: /^Dowsing.*NE from you/ }).click();
    await expect(page.getByRole("dialog", { name: "Dowsing" }).getByText("North is at the top.")).toBeVisible();
  });
});

test("an iPhone is asked for its compass, and a phone without one says so", async ({ browser, browserName }) => {
  await hunting(phone(browser, browserName), async page => {
    const card = await play(page, "Dowsing");
    // The swipe's own question was refused, so the card asks again.
    await expect(card.getByText("Until then, north is at the top.")).toBeVisible();
    await page.evaluate(() => { (window as any).tapped = true; });
    await card.getByRole("button", { name: "Turn on compass" }).click();
    await expect(card.getByText("Your phone isn't giving a direction, so north is at the top.")).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(Object.assign(new Event("deviceorientation"),
      { webkitCompassHeading: 37, webkitCompassAccuracy: 10, alpha: 12, beta: 0, gamma: 0, absolute: false })));
    await expect(card.locator(".reading-headline")).toHaveText("Straight ahead");
  }, () => {
    // Asks from a tap only, as Safari does.
    (window as any).DeviceOrientationEvent = { requestPermission: () => (window as any).tapped
      ? Promise.resolve("granted") : Promise.reject(new DOMException("Needs a gesture", "NotAllowedError")) };
  });
});
