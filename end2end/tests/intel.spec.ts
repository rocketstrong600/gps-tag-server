import { test, expect, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createInterface } from "node:readline";
import path from "node:path";

// The answers depend on where The Box is, so a test Box has to say: see
// live_box.py for building it.
const BOX = process.env.TEST_BOX ?? path.join(__dirname, "../../../gps-tag-box/target/debug/examples/test_box");
type Place = { latitude: number, longitude: number };

/** What the fixture can do besides Red's phone. */
type Rest = {
  /** `team` sends the proof `card` asks it for, and it's approved. */
  answer: (team: string, card: string) => Promise<void>,
  /** Another team's phone. */
  open: (team: "blue" | "green") => Promise<Page>,
};

/** Run `body` with Red's phone, 600 m south-west of The Box. */
async function hunting(newContext: (at: Place) => Promise<BrowserContext>,
  body: (page: Page, context: BrowserContext, rest: Rest) => Promise<void>, before?: () => void) {
  const server = spawn("python3", [path.join(__dirname, "../intel_game.py")],
    { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, TEST_BOX: BOX } });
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
    const open = async (team: "red" | "blue" | "green") => {
      const context = await newContext({ latitude: -16.9226, longitude: 145.7741 });
      contexts.push(context);
      await context.addCookies(fixture[team].cookies);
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
      await page.goto(fixture.url + "/", { timeout: 30000 });
      await page.locator(".card-slot").first().waitFor();
      return page;
    };
    const answer = (team: string, card: string) => new Promise<void>((resolve, reject) => {
      lines.once("line", line => line === "ANSWERED" ? resolve() : reject(new Error(line)));
      server.once("exit", code => reject(new Error("Test server exited " + code)));
      server.stdin.write(`answer ${team} ${card}\n`);
    });
    const page = await open("red");
    await body(page, contexts[0], { answer, open });
  } finally {
    for (const context of contexts) await context.close();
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
    await page.locator(".intel-row", { hasText: "Coral Diner" }).click();
    card = page.getByRole("dialog", { name: "Take-Out" });
    await expect(card.locator(".reading-name")).toHaveText("Coral Diner");
    await card.getByRole("button", { name: "Close" }).click();
    await page.locator(".intel-row", { hasText: "Scrying" }).click();
    card = page.getByRole("dialog", { name: "Scrying" });
    await expect(card.getByRole("img", { name: "Their photo" })).toBeVisible();
    // The starter pack's card is dark and has no face for readings.
    await expect(card.locator(".card-reading.on-sheet")).toHaveAttribute("data-tone", "dark");
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Farsighted/ }).click();
    await expect(page.getByRole("dialog", { name: "Farsighted" }).locator(".range")).toBeVisible();
  });
});

test("a place from Google Maps is credited, and its name is asked for again", async ({ browser, browserName }) => {
  await hunting(phone(browser, browserName), async page => {
    let card = await play(page, "Take-Out");
    await expect(card.locator(".reading-name")).toHaveText("Reef Grill");
    await expect(card.locator(".reading-text")).toHaveText(/^The nearest restaurant to The Box\. Based on/);
    await expect(card.locator(".reading-credit")).toHaveText("Google Maps");
    await card.getByRole("button", { name: "Close" }).click();

    // The Log doesn't have the name, and the first try at getting it fails.
    await page.locator(".drawer-handle.right").click();
    const row = page.locator(".intel-row", { hasText: "Take-Out" }).filter({ hasNotText: "Coral Diner" });
    await expect(row).toHaveCount(1);
    await expect(row).not.toContainText("Reef Grill");
    await row.click();
    card = page.getByRole("dialog", { name: "Take-Out" });
    await expect(card.locator(".reading-text")).toHaveText("Google Maps isn't answering.");
    await card.getByRole("button", { name: "Try again" }).click();
    await expect(card.locator(".reading-name")).toHaveText("Reef Grill");
    await expect(card.locator(".reading-credit")).toHaveText("Google Maps, Reef Guide");
    await expect(card.getByRole("button", { name: "Try again" })).toHaveCount(0);
  });
});

/** Swipe up across `on` with a mouse, as a finger would. */
async function swipeUp(page: Page, on: Locator) {
  const box = (await on.boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(x, y - i * 25);
  await page.mouse.up();
}

test("a card that asks another team for something comes back with it", async ({ browser, browserName }) => {
  await hunting(phone(browser, browserName), async (page, _, { answer, open }) => {
    const held = (page: Page, title: string) => page.getByRole("button", { name: new RegExp(`^${title}\\.`) });
    // Cards overlap in the fan, so each is picked with the keyboard.
    // It leaves the hand when it's played, and isn't back until there's an answer.
    await held(page, "Scrying").first().press("Enter");
    await page.locator(".card-inspection[open] .swipe-commit").press("Enter");
    await expect(held(page, "Scrying")).toHaveCount(0);
    // The deadline stays on the card while the other team opens its proof.
    const blue = await open("blue");
    await held(blue, "Scrying").first().press("Enter");
    const request = blue.getByRole("dialog", { name: "Scrying" });
    await expect(request.getByRole("timer")).toBeVisible();
    await expect(request.locator(".swipe-cue")).toHaveText("Photo");
    // Playwright's WebKit can't open a camera: see camera.spec.ts.
    if (browserName !== "webkit") {
      await request.locator(".swipe-cue").click();
      const camera = blue.locator(".evidence-sheet");
      await expect(camera.getByRole("timer")).toHaveText(/^Due in 0?1:\d\d/);
      await expect(camera).toContainText("shared with the team that played it");
      await camera.getByRole("button", { name: "Close the camera" }).click();
      await expect(request.locator(".swipe-cue")).toHaveText("Photo");
    }
    await answer("Blue", "Scrying");
    // The photo is on the card in the fan.
    await expect(held(page, "Scrying")).toHaveAttribute("aria-label", /Back with an answer/);
    // It arrives like any new card, so the fan turns to it.
    const slot = page.locator(".card-slot").filter({ has: held(page, "Scrying") });
    await expect(slot).toHaveAttribute("data-arrival", "returned");
    await expect(slot.locator(".reading-media img")).toBeVisible();
    await expect(slot.getByText("Answered")).toHaveCount(0);

    // Held up, it turns to its front and back, and there's nothing to play.
    await held(page, "Scrying").press("Enter");
    const card = page.getByRole("dialog", { name: "Scrying" });
    const photo = card.getByRole("img", { name: "Their photo" });
    await expect(photo).toBeVisible();
    await expect.poll(() => photo.evaluate(i => (i as HTMLImageElement).naturalWidth)).toBe(240);
    // The cue isn't a button: tapped, it only has the card hop.
    const cue = card.locator(".swipe-cue");
    await expect(cue).toHaveText("Trash");
    await cue.click();
    await expect(card.locator(".swipe-up")).toHaveClass(/hop/);
    await expect(card.locator(".swipe-up")).not.toHaveClass(/hop/);
    await expect(card.getByText("A copy stays in your Log.")).toBeVisible();
    await expect(card.getByText("Answered")).toHaveCount(0);
    await card.getByRole("button", { name: "Front" }).click();
    await expect(card.getByText("Answered")).toBeVisible();
    const flip = card.getByRole("button", { name: "Flip" });
    await flip.click();
    await expect(card.locator(".swipe-commit")).toBeHidden();
    await card.locator(".game-card-back").click();
    await expect(flip).toHaveAttribute("aria-pressed", "false");
    await card.getByRole("button", { name: "Photo", exact: true }).last().click();

    // The photo fills the screen, and a button or a tap anywhere leaves it.
    const full = page.locator(".photo-view");
    await photo.click();
    await expect(full.getByRole("img", { name: "Their photo" })).toBeVisible();
    await full.getByRole("button", { name: "Close" }).click();
    await expect(full).toHaveCount(0);
    await photo.click();
    await page.mouse.click(195, 700);
    await expect(full).toHaveCount(0);
    await photo.click();
    await expect(full).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(full).toHaveCount(0);
    // It leaves the card as it was, held up and showing the photo.
    await expect(photo).toBeVisible();

    // Swiping up trashes it, from the photo too, without opening the photo.
    await swipeUp(page, photo);
    await expect(held(page, "Scrying")).toHaveCount(0);
    await expect(page.locator(".card-inspection[open]")).toHaveCount(0);
    await expect(full).toHaveCount(0);
    await page.reload();
    await page.locator(".card-slot").first().waitFor();
    await expect(held(page, "Scrying")).toHaveCount(0);
    await page.locator(".drawer-handle.right").click();
    // The other one is from the start of the game.
    await expect(page.locator(".intel-row", { hasText: "Scrying" })).toHaveCount(2);

    // Played on every Hunter, it comes back once, with each team as it answers.
    await held(blue, "Radar").first().press("Enter");
    await blue.locator(".card-inspection[open] .swipe-commit").press("Enter");
    await expect(held(blue, "Radar")).toHaveCount(0);
    await answer("Red", "Radar");
    await expect(held(blue, "Radar")).toHaveCount(1);
    await expect(blue.locator(".card-slot").getByText("Answered")).toBeVisible();
    await held(blue, "Radar").press("Enter");
    const radar = blue.getByRole("dialog", { name: "Radar" });
    await expect(radar.locator(".reading-text")).toHaveText("From Red. Located to within 9 m.");
    await answer("Green", "Radar");
    await expect(radar.locator(".reading-text")).toHaveText("From Red and Green.");
    await radar.locator(".swipe-commit").press("Enter");
    await expect(held(blue, "Radar")).toHaveCount(0);
  });
});

test("Thermometer keeps its readings on the card", async ({ browser, browserName }) => {
  // Its simulated locations carry a time far in the future, so the page never
  // asks for a newer one.
  test.skip(browserName === "webkit", "Playwright's WebKit can't walk");
  await hunting(phone(browser, browserName), async (page, context) => {
    const card = await play(page, "Thermometer");
    const gauge = card.locator(".gauge");
    const lit = card.locator(".gauge .lit");
    // Each card rolls its own scale, so 600 m is one or the other.
    await expect(lit).toHaveText(/^(Lukewarm|Warm)$/);
    await expect(gauge).toHaveAccessibleName((await lit.textContent())!);
    await expect(gauge.locator(".level")).toHaveCount(8);
    await expect(card.getByRole("button", { name: "Take a reading · 3 left" })).toBeVisible();
    await expect(card.locator(".reading-text")).toContainText("Reading 1 of 4.");
    await expect(card.locator(".reading-mark")).toHaveCount(1);
    const move = async (latitude: number, longitude: number) => {
      await context.setGeolocation({ latitude, longitude, accuracy: 6 });
      // The page may reuse a location up to 5 seconds old.
      await page.waitForTimeout(5500);
      await card.getByRole("button", { name: /Take a reading/ }).click();
    };
    await move(-16.9187, 145.7781);
    await expect(lit).toHaveText("You're on fire");
    await expect(card.locator(".reading-text")).toContainText("warmer than the last one");
    await expect(card.locator(".reading-mark.newest .flame")).toBeVisible();
    await move(-16.9586, 145.7781);
    await expect(lit).toHaveText("Really cold");
    await expect(gauge).toHaveAccessibleName("Really cold");
    await expect(card.locator(".reading-text")).toContainText("colder than the last one");
    await expect(card.locator(".reading-mark")).toHaveCount(3);
    await expect(card.locator(".reading-mark.newest")).toHaveClass(/really-cold/);
    // Tapping the card turns it to its front, and it opens at its readings again.
    await card.getByRole("button", { name: "Front" }).click();
    await expect(card.getByRole("button", { name: "Readings", exact: true }).last()).toBeVisible();
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: /^Thermometer\./ }).first().click({ force: true });
    await expect(lit).toHaveText("Really cold");

    // A refused fix leaves the explanation and the unused reading.
    await page.evaluate(() => {
      navigator.geolocation.getCurrentPosition = (_, reject) => reject?.({ code: 1 } as GeolocationPositionError);
    });
    const again = card.getByRole("button", { name: "Take a reading · 1 left" });
    await again.click();
    await expect(card.getByRole("alert")).toContainText("Location is blocked");
    await expect(card.locator(".inspect-note")).toBeEmpty();
    await expect(again).toBeEnabled();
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
    await expect(card.locator(".reading-hint")).toHaveCount(0);
    await expect(card.getByText("Hold your phone flat and away from metal.")).toHaveClass("sr-only");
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
    const expectedRay = browserName === "webkit" ? /Dowsing · 44° NE/ : /Dowsing · 270° W/;
    if (browserName !== "webkit") {
      // Move east of The Box so the live read_bearing updates the map ray's direction.
      await context.setGeolocation({ latitude: -16.9186, longitude: 145.7830, accuracy: 6 });
    }
    await expect.poll(() => reads).toBeGreaterThan(turned);
    if (browserName !== "webkit") {
      await expect(card.locator(".reading-text")).toHaveText(/^The Box is 270° W from you\./);
    }

    // The first bearing stays in the Log, with north at the top; the HUD map shows the live read_bearing ray.
    await card.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: "Map", exact: true }).click();
    const mapDialog = page.getByRole("dialog", { name: "Map", exact: true });
    await expect(mapDialog.getByRole("button", { name: expectedRay })).toBeVisible();
    await mapDialog.getByRole("button", { name: "Close map" }).click();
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
