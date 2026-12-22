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
  body: (page: Page, context: BrowserContext) => Promise<void>) {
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
    await expect(card.locator(".reading-text")).toContainText("Starting reading taken");
    await expect(card.locator(".reading-mark")).toHaveCount(1);
    const move = async (latitude: number, longitude: number) => {
      await context.setGeolocation({ latitude, longitude, accuracy: 6 });
      // The page may reuse a location up to 5 seconds old.
      await page.waitForTimeout(5500);
      await card.getByRole("button", { name: /Take a reading/ }).click();
    };
    await move(-16.9206, 145.7761);
    await expect(card.locator(".reading-headline")).toHaveText("Hotter");
    await move(-16.9236, 145.7731);
    await expect(card.locator(".reading-headline")).toHaveText("Colder");
    await expect(card.locator(".reading-mark")).toHaveCount(3);
    await expect(card.locator(".reading-mark.newest")).toHaveClass(/colder/);
    // Tapping the card turns it to its front, and it opens at its readings again.
    await card.getByRole("button", { name: "Front" }).click();
    await expect(card.getByRole("button", { name: "Readings", exact: true }).last()).toBeVisible();
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Thermometer\./ }).first().click({ force: true });
    await expect(card.locator(".reading-headline")).toHaveText("Colder");
  });
});
