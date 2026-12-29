import { expect, test, type Locator, type Page } from "@playwright/test";

test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

const LAB_URL = process.env.CARD_LAB_URL ?? "http://127.0.0.1:3004/";

test.beforeEach(async ({ page }) => {
  await page.goto(LAB_URL);
  await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "true");
  await expect(page.locator(".card-slot")).toHaveCount(3);
});

/** Drag `card` up past the commit line, as a finger throws it. */
async function swipeUp(page: Page, card: Locator) {
  const box = (await card.boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height * 0.6;
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let step = 1; step <= 8; step++) {
    await page.mouse.move(x, y - step * box.height * 0.06);
  }
  await page.mouse.up();
}

async function controls(page: Page, action: string) {
  const tools = page.locator("dialog[open]").locator(".lab-controls").or(
    page.locator("body:not(:has(dialog[open])) .lab-top .lab-controls")
  );
  await tools.locator("summary").tap();
  await tools.getByRole("button", { name: action, exact: true }).tap();
}

test("Studio labels, lock and checkpoint symbols stay on the card", async ({ page }) => {
  const triangle = page.locator(".card-slot").nth(1);
  await expect(triangle.locator('[data-region="title"]')).toHaveText("City Triangle");
  await expect(triangle.locator('[data-region="category"]')).toHaveText("Treasure Hunt");
  await expect(triangle.locator(".game-card-back")).toHaveCSS("opacity", "0");
  await expect(triangle.locator(".done")).toHaveCount(2);
  await triangle.locator("button").tap();
  const dialog = page.getByRole("dialog");
  await dialog.locator(".hand-pick").tap();
  await expect(dialog.locator(".card-extra")).toHaveAttribute("aria-hidden", "false");
  await expect(dialog.locator(".card-extra")).toContainText("Footbridge");
  await expect(dialog.getByRole("button", { name: "Footbridge, Video · 3–10 s", exact: true })).toBeEnabled();
  await expect(dialog.getByRole("button", { name: "Public clock, done", exact: true })).toBeDisabled();
  await expect(dialog.getByText("Finish to unlock claims")).toBeVisible();
  await controls(page, "Toggle claim lock");
  await expect(dialog.getByText("Finish to unlock claims")).toHaveCount(0);
  await expect(dialog.locator(".card-lock")).toBeHidden();
  await expect(dialog.locator(".checkpoint-list .complete")).toHaveCount(2);
  await controls(page, "Teammate update");
  await expect(dialog.locator(".complete")).toHaveCount(1);
  await expect(dialog.locator(".complete")).toContainText("Library");
  await controls(page, "Incoming curse");
  await expect(dialog).toHaveAccessibleName("City Triangle");
  await dialog.getByText(/View incoming curse/).tap();
  await expect(dialog).toHaveCount(0);
  await expect(triangle.locator(".done")).toHaveCount(1);
  await expect(page.locator(".fan-track .active-hostile")).toHaveCount(1);
});

for (const [width, height] of [[375, 812], [320, 568]]) {
  test(`checkpoints fit the reading surface at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.locator(".card-slot").nth(1).locator("button").tap();
    const dialog = page.getByRole("dialog");
    await dialog.locator(".hand-pick").tap();
    const extra = dialog.locator(".card-extra");
    await expect(extra).toHaveCSS("opacity", "1");
    const fit = await extra.evaluate(el => {
      const face = el.closest(".inspection-face")!;
      const bounds = face.getBoundingClientRect();
      const sheet = el.getBoundingClientRect();
      return {
        top: sheet.top - bounds.top,
        bottom: bounds.bottom - sheet.bottom,
        open: [...el.querySelectorAll("button:not(:disabled)")].map(b => b.getBoundingClientRect().height),
      };
    });
    expect(fit.top).toBeGreaterThanOrEqual(0);
    expect(fit.bottom).toBeGreaterThanOrEqual(0);
    expect(fit.open.length).toBeGreaterThan(0);
    for (const h of fit.open) expect(h).toBeGreaterThanOrEqual(44);
  });
}

test("draws focus the new card, preserve both rolls and enforce challenge capacity", async ({ page }) => {
  const draw = page.locator(".pile-action").first();
  await expect(draw).toContainText("3/5");
  await expect(page.locator("#challenge-stack i")).toHaveCount(2);
  await draw.tap();
  await expect(page.locator(".fan-dots i").nth(3)).toHaveClass(/current/);
  await expect(page.locator("#challenge-stack i")).toHaveCount(1);
  await draw.tap();
  await expect(draw).toBeDisabled();
  await expect(draw).toContainText("5/5");
  for (const item of ["yellow umbrella", "red postbox"]) {
    const card = page.getByRole("button", { name: new RegExp(item) });
    await card.focus();
    await card.press("Enter");
    const dialog = page.getByRole("dialog");
    await expect(dialog.locator('[data-region="body"]')).toContainText(item);
    await expect(dialog.locator(".card-extra")).toHaveCount(0);
    await expect(dialog.getByText(/larger text/i)).toHaveCount(0);
    await dialog.getByRole("button", { name: "Flip" }).tap();
    await expect(dialog.locator(".game-card-flip")).toHaveClass(/is-flipped/);
    await expect(dialog.locator(".game-card-back")).toHaveCSS("opacity", "1");
    await expect(dialog.locator(".game-card-face").first()).toHaveCSS("opacity", "0");
    await page.keyboard.press("Escape");
    await expect(card).toBeFocused();
  }
  await controls(page, "Grant reward");
  await expect(draw).toContainText("Empty");
  await expect(draw).toContainText("6/5");
  await expect(page.locator(".card-slot")).toHaveCount(6);
});

test("decline leaves stock intact, backfire only applies one active curse", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const settings = page.locator(".lab-top summary");
  const curse = page.locator(".pile-action").nth(1);
  for (const outcome of ["fail", "backfire"]) {
    await settings.tap();
    await page.getByLabel("Purchase result").selectOption(outcome);
    await settings.tap();
    await curse.tap();
    await page.getByLabel("Spend").press("ArrowRight");
    await page.locator(".purchase button").tap();
    if (outcome === "fail") {
      await expect(page.getByRole("alert")).toContainText("declined");
      await expect(page.locator(".wallet")).toHaveText("$220");
      await expect(page.locator("#curse-stack i")).toHaveCount(3);
      await page.keyboard.press("Escape");
    }
  }
  await expect(page.locator(".wallet")).toHaveText("$168");
  await expect(page.locator("#curse-stack i")).toHaveCount(2);
  await expect(page.locator(".card-slot")).toHaveCount(4);
  await expect(page.locator(".fan-track .active-hostile")).toHaveCount(1);
  await expect(page.locator(".fan-track")).not.toContainText("Stranded");
  await expect(page.locator(".fan-track")).toContainText("Slow Down");
  await expect(page.locator(".pile-action").first()).toContainText("3/5");
  await expect(page.locator(".card-flight")).toHaveCount(0);
});

test("a slow incoming reveal ends in the lit slot", async ({ page }) => {
  await controls(page, "Incoming curse");
  const flight = page.locator(".card-flight");
  await expect(flight).toHaveCount(1);
  await expect(flight).toHaveAttribute("aria-hidden", "true");
  await expect(flight).toHaveCSS("box-shadow", "none");
  for (const face of await flight.locator(".game-card-face").all()) {
    await expect(face).toHaveCSS("box-shadow", /255, 115, 134/);
  }
  await expect.poll(() => flight.evaluateAll(cards => {
    const rect = cards[0]?.getBoundingClientRect();
    return !!rect && rect.width > innerWidth * .8 &&
      Math.abs(rect.left + rect.width / 2 - innerWidth / 2) < 5 &&
      Math.abs(rect.top + rect.height / 2 - innerHeight / 2) < 5;
  }), { intervals: [100, 150, 200] }).toBe(true);
  await expect(flight).toHaveCount(0);
  await expect(page.locator(".fan-dots .lit.current")).toHaveCount(1);
  await page.locator(".card-slot").last().locator("button").tap();
  await expect(page.getByRole("dialog")).toHaveAccessibleName("Slow Down");
});

test("a narrow hand survives a burst, rotation and reset mid-deal", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 740 });
  await controls(page, "Replay pair");
  await expect(page.locator(".card-slot")).toHaveCount(5);
  await expect(page.locator(".card-flight")).toHaveCount(2);
  await page.setViewportSize({ width: 740, height: 320 });
  await expect(page.locator(".card-flight")).toHaveCount(0);
  await page.setViewportSize({ width: 320, height: 740 });
  await controls(page, "Reset");
  await expect(page.locator(".card-slot")).toHaveCount(3);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  await page.getByRole("button", { name: "Shop for power-ups" }).tap();
  await page.getByRole("button", { name: /Choose Dowsing/ }).tap();
  await swipeUp(page, page.locator(".swipe-up.chosen"));
  await expect(page.locator(".wallet")).toHaveText("$155");
  await expect(page.locator(".card-slot").last()).toContainText("Dowsing");
});

test("scrolling the fan moves the focus marker without opening a card", async ({ page }) => {
  const track = page.locator(".fan-track");
  const current = page.locator(".fan-dots i");
  await expect(current.nth(1)).toHaveClass(/current/);
  await track.evaluate(el => el.scrollTo({ left: el.scrollWidth }));
  await expect(current.last()).toHaveClass(/current/);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.getByRole("button", { name: "Previous card" }).tap();
  await expect(current.nth(1)).toHaveClass(/current/);
  await page.keyboard.press("ArrowLeft");
  await expect(current.first()).toHaveClass(/current/);
});

test("a normal curse purchase gives a playable card", async ({ page }) => {
  await page.locator(".pile-action").nth(1).tap();
  await page.locator(".purchase button").tap();
  await expect(page.locator(".wallet")).toHaveText("$170");
  await expect(page.locator(".card-slot")).toHaveCount(4);
  await expect(page.locator(".card-slot").last()).toContainText("Stranded");
  await expect(page.locator(".card-slot .active-hostile")).toHaveCount(0);
  await expect(page.locator("#curse-stack i")).toHaveCount(2);
});

test("the hand fits the visible viewport as phone height and orientation change", async ({ page }) => {
  for (const [width, height] of [[320, 480], [320, 568], [375, 630], [393, 690], [430, 740], [568, 320], [740, 320], [390, 844]]) {
    await page.setViewportSize({ width, height });
    const geometry = await page.evaluate(() => {
      const root = document.documentElement;
      const nav = document.querySelector(".fan-nav")!.getBoundingClientRect();
      const pile = document.querySelector(".table-piles")!.getBoundingClientRect();
      const track = document.querySelector(".fan-track")!;
      return {
        header: document.querySelector(".lab-top")!.getBoundingClientRect().top,
        overflow: root.scrollHeight - innerHeight,
        bottom: Math.ceil(nav.bottom),
        pileBottom: Math.ceil(pile.bottom),
        trackOverflow: track.scrollHeight - track.clientHeight,
      };
    });
    expect(geometry.overflow, `${width}×${height}`).toBeLessThanOrEqual(0);
    expect(geometry.header).toBe(0);
    expect(geometry.bottom).toBeLessThanOrEqual(height);
    expect(geometry.bottom).toBeGreaterThan(height - 20);
    expect(geometry.pileBottom).toBeLessThanOrEqual(height);
    expect(geometry.trackOverflow).toBeLessThanOrEqual(1);
  }
});

test("power-ups share a shop fan, require confirmation and keep independent timers", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const shop = page.getByRole("button", { name: "Shop for power-ups" });
  const dialog = page.getByRole("dialog");
  await shop.tap();
  await expect(dialog.locator(".card-slot")).toHaveCount(3);
  await dialog.getByLabel("Next card").tap();
  await dialog.getByRole("button", { name: /Choose Echo/ }).tap();
  await expect(dialog.locator(".swipe-up.chosen .swipe-cue")).toBeVisible();
  await page.touchscreen.tap(4, 15);
  await expect(dialog).toBeVisible();
  await expect(dialog.locator(".swipe-up.chosen")).toHaveCount(0);
  await expect(page.locator(".wallet")).toHaveText("$220");
  await dialog.getByRole("button", { name: /Choose Echo/ }).tap();
  await swipeUp(page, dialog.locator(".swipe-up.chosen"));
  await expect(page.locator(".wallet")).toHaveText("$175");
  await expect(page.locator(".card-slot").last()).toContainText("Echo");
  for (let i = 0; i < 2; i++) {
    await shop.tap();
    await dialog.getByRole("button", { name: /Choose Dowsing/ }).tap();
    await swipeUp(page, dialog.locator(".swipe-up.chosen"));
  }
  await expect(page.locator(".wallet")).toHaveText("$45");
  await page.locator(".card-slot").last().locator("button").tap();
  await swipeUp(page, dialog.locator(".swipe-up"));
  await expect(dialog.getByRole("timer")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".fan-track .benefit")).toHaveCount(1);
  await expect(page.locator(".card-slot").filter({ hasText: "Dowsing" })).toHaveCount(2);
});

test("approval pays once, frees a challenge slot and leaves the next draw intact", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.locator(".card-slot").nth(1).locator("button").tap();
  const dialog = page.getByRole("dialog");
  await dialog.locator(".hand-pick").tap();
  await expect(dialog.getByRole("button", { name: /Library/ })).toBeDisabled();
  await dialog.getByRole("button", { name: /Footbridge/ }).tap();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".wallet")).toHaveText("$340");
  const draw = page.locator(".pile-action").first();
  await expect(draw).toContainText("2/5");
  await draw.tap();
  await expect(page.locator(".card-slot").last()).toContainText("red postbox");
  await page.locator(".card-slot").last().locator("button").tap();
  await dialog.getByText("Submit photo").tap();
  await expect(page.locator(".wallet")).toHaveText("$380");
  await expect(page.locator(".card-slot").last()).toContainText("Stranded");
  await expect(draw).toContainText("2/5");
});

test("a removed card's space closes and the focused card ends centred", async ({ page }) => {
  const slots = page.locator(".card-slot");
  const dots = page.locator(".fan-dots i");
  const offCentre = (i: number) => slots.nth(i).locator(".card-leaf").evaluate(el => {
    const rect = el.getBoundingClientRect();
    return Math.abs(rect.left + rect.width / 2 - innerWidth / 2);
  });
  const settled = page.locator(".fan-track.settling, .fan-track.lead, .card-slot.closing, .card-flight");
  // Completing the focused card brings its right-hand neighbour to the centre.
  await slots.nth(1).locator("button").tap();
  const dialog = page.getByRole("dialog");
  await dialog.locator(".hand-pick").tap();
  await dialog.getByRole("button", { name: /Footbridge/ }).tap();
  await expect(slots).toHaveCount(2);
  await expect(settled).toHaveCount(0);
  await expect(slots.nth(1)).toContainText("Public Gym");
  await expect.poll(() => offCentre(1)).toBeLessThan(2);
  await expect(dots.nth(1)).toHaveClass(/current/);
  // An expiry left of the focused card closes towards it without moving it.
  await controls(page, "Not It curse");
  await controls(page, "Incoming curse");
  await expect(slots).toHaveCount(4);
  await expect(settled).toHaveCount(0);
  await expect(dots.last()).toHaveClass(/current/);
  for (let i = 0; i < 3; i++) await controls(page, "+1 minute");
  await expect(slots).toHaveCount(3);
  await expect(settled).toHaveCount(0);
  await expect(slots.last()).toContainText("Slow Down");
  await expect.poll(() => offCentre(2)).toBeLessThan(2);
  await expect(dots.last()).toHaveClass(/current/);
});

test("Public Gym awards time with no acceptance deadline", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.getByLabel("Next card").tap();
  await page.locator(".card-slot").last().locator("button").tap();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("timer")).toHaveCount(0);
  await expect(dialog.getByText(/Accept/)).toHaveCount(0);
  await dialog.getByText("Submit video").tap();
  await expect(page.locator(".time-bonus")).toHaveText("+02:00");
  await expect(page.locator(".card-slot")).toHaveCount(2);
});

test("accepting Quick Snap starts a timer independent of its cash reward", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await controls(page, "Timed challenge");
  await page.locator(".card-slot").last().locator("button").tap();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toHaveAccessibleName("Quick Snap");
  await expect(dialog.getByRole("timer")).toHaveCount(0);
  const slot = page.locator(".card-slot").last();
  await expect(slot.locator(".hand-pick")).not.toHaveAccessibleName(/street sign/i);
  await expect(dialog.locator('[data-region="body"]')).toContainText("3 minutes");
  await expect(dialog.locator('[data-region="badge"]')).toHaveText("$60");
  await expect(page.locator(".card-lab")).not.toContainText("street sign");
  await dialog.getByRole("button", { name: "Accept", exact: true }).tap();
  await expect(dialog.locator('[data-region="body"]')).toHaveText("Photograph a street sign.");
  await expect(slot.locator(".hand-pick")).toHaveAccessibleName(/street sign/i);
  await expect(dialog.getByRole("timer")).toHaveText(/03:00|02:59/);
  await controls(page, "Pause");
  await expect(dialog.getByText("Submit photo")).toBeDisabled();
  await controls(page, "Resume");
  await controls(page, "+1 minute");
  await expect(dialog.getByRole("timer")).toHaveText(/02:00|01:5\d/);
  await dialog.getByText("Submit photo").tap();
  await expect(page.locator(".wallet")).toHaveText("$280");
  await expect(page.locator(".time-bonus")).toHaveCount(0);
});

test("assigned deadline and incoming curse expire independently during inspection", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await controls(page, "Incoming curse");
  await controls(page, "Not It curse");
  await expect(page.locator(".fan-track .active-seal")).toHaveCount(2);
  await page.locator(".card-slot").last().locator("button").tap();
  await expect(page.locator("dialog .active-seal")).toContainText("Not It");
  for (let i = 0; i < 3; i++) await controls(page, "+1 minute");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".lab-toast")).toContainText("deadline missed");
  await expect(page.locator(".fan-track .active-seal")).toHaveCount(1);
  await expect(page.locator(".fan-dots .lit.current")).toHaveCount(1);
  await controls(page, "+1 minute");
  await controls(page, "+1 minute");
  await expect(page.locator(".fan-track .active-seal")).toHaveCount(0);
  await expect(page.locator(".card-slot")).toHaveCount(3);
  await expect(page.locator("#curse-stack i")).toHaveCount(3);
});

test("the wager clears the art and the draw shuffles only backs", async ({ page }) => {
  await page.locator(".pile-action").nth(1).tap();
  const odds = page.locator(".odds");
  await expect(odds).toContainText("Common");
  await page.getByLabel("Spend").press("End");
  await expect(odds).toContainText("Very rare");
  await expect(odds).not.toContainText(/%|R\d/);
  for (const [width, height] of [[320, 480], [568, 320], [375, 630]]) {
    await page.setViewportSize({ width, height });
    await expect.poll(() => page.evaluate(() => {
      const back = document.querySelector(".mystery")!.getBoundingClientRect();
      const wager = document.querySelector(".wager")!.getBoundingClientRect();
      return (back.bottom <= wager.top || back.right <= wager.left) &&
        wager.bottom <= innerHeight && wager.right <= innerWidth && back.top >= 0;
    })).toBe(true);
  }
  await page.locator(".purchase button").tap();
  await expect(page.locator("img.lottery-back").first()).toBeAttached();
  await expect(page.locator(".wallet")).toHaveText("$0");
  await page.keyboard.press("Space");
  await expect(page.locator(".lottery-back, .card-flight")).toHaveCount(0);
});

test("a mandatory challenge is chosen first, then swiped up to lock it in", async ({ page }) => {
  await controls(page, "Box claimed");
  const choice = page.getByRole("dialog", { name: "Mandatory challenge" });
  const first = choice.locator(".card-slot").first();
  const chosen = choice.locator(".swipe-up.chosen");
  await expect(choice.locator(".card-slot")).toHaveCount(3);
  await expect(choice.locator(".swipe-cue").first()).toBeHidden();
  // One stray swipe only chooses the card; it can't bind the team to it.
  await swipeUp(page, first.locator(".swipe-up"));
  await expect(chosen.locator(".swipe-cue")).toHaveText("Lock in");
  await expect(choice).toBeVisible();
  // A tap beside the cards lets go of it, and the next one closes.
  await page.touchscreen.tap(8, 790);
  await expect(chosen).toHaveCount(0);
  await expect(choice).toBeVisible();
  await first.locator(".hand-pick").tap();
  await swipeUp(page, chosen);
  // It stays up, now with its padlock.
  await expect(choice).toHaveCount(0);
  await expect(page.getByRole("dialog").locator(".card-lock:not([hidden]) > svg")).toHaveCount(1);
});

test("a swipe beside the centre brings the card there before it can be locked in", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await controls(page, "Box claimed");
  const choice = page.getByRole("dialog", { name: "Mandatory challenge" });
  const next = choice.locator(".card-slot").nth(1);
  await expect(choice.locator(".card-slot").first()).toHaveClass(/centred/);
  const box = (await next.boundingBox())!;
  // The strip of it that shows past the card in front.
  const [x, y] = [300, box.y + box.height * 0.5];
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let step = 1; step <= 8; step++) await page.mouse.move(x, y - step * 24);
  await page.mouse.up();
  await expect(next).toHaveClass(/centred/);
  await expect(next.locator(".swipe-up")).toHaveClass(/chosen/);
  await expect(next.locator(".swipe-cue")).toBeInViewport({ ratio: 1 });
  await expect(choice.locator(".swipe-up.chosen")).toHaveCount(1);
});

test("the Tab key can't scroll the chosen card out of its row", async ({ page }) => {
  for (const open of [() => controls(page, "Box claimed"), () => page.getByLabel("Shop for power-ups").tap()]) {
    await open();
    const dialog = page.getByRole("dialog");
    const first = dialog.locator(".card-slot").first();
    await first.locator(".hand-pick").press("Enter");
    await expect(first.locator(".swipe-up")).toHaveClass(/chosen/);
    for (let press = 0; press < 5; press++) await page.keyboard.press("Tab");
    await page.waitForTimeout(300);
    await expect(first).toHaveClass(/centred/);
    expect(await dialog.locator(".fan-track").evaluate(el => el.scrollLeft)).toBe(0);
    // Once nothing is chosen, every card can be reached again.
    await first.locator(".hand-pick").press("Enter");
    await expect(dialog.locator('.hand-pick[tabindex="-1"]')).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  }
});

test("animated shop follows each snap and shows a bottom swipe cue until cancelled", async ({ page }) => {
  await page.getByLabel("Shop for power-ups").tap();
  const dialog = page.getByRole("dialog");
  const dots = dialog.locator(".fan-dots i");
  await dialog.getByLabel("Next card").tap();
  await expect(dots.nth(1)).toHaveClass(/current/);
  const track = dialog.locator(".fan-track");
  await track.evaluate(el => el.scrollTo({ left: el.scrollWidth }));
  await expect(dots.last()).toHaveClass(/current/);
  await dialog.getByLabel("Previous card").tap();
  await expect(dots.nth(1)).toHaveClass(/current/);
  await dialog.getByRole("button", { name: /Choose Echo/ }).tap();
  const echo = dialog.locator(".card-leaf").filter({ hasText: "Echo" });
  const buy = echo.locator(".swipe-up.chosen .swipe-cue");
  await expect(buy).toBeVisible();
  await expect(echo.locator('[data-region="body"]')).toHaveCSS("opacity", "1");
  await expect(echo.locator('[data-region="badge"]')).toHaveText("$45");
  await expect.poll(() => echo.evaluate(el => {
    const card = el.getBoundingClientRect();
    const action = el.querySelector(".swipe-cue")!.getBoundingClientRect();
    const price = el.querySelector('[data-region="badge"]')!.getBoundingClientRect();
    const trackRect = el.closest(".fan-track")!.getBoundingClientRect();
    return Math.abs(card.left + card.width / 2 - innerWidth / 2) < 2 &&
      Math.abs(action.left + action.width / 2 - (card.left + card.width / 2)) < 2 &&
      Math.abs(action.top - card.bottom) < 2 &&
      action.top >= price.bottom &&
      action.bottom <= trackRect.bottom;
  })).toBe(true);
  // Tapping off cancels without closing the shop or shifting the selected card.
  await page.touchscreen.tap(10, 400);
  await expect(dialog).toBeVisible();
  await expect(buy).toHaveCount(0);
  await expect(dots.nth(1)).toHaveClass(/current/);
  await dialog.getByLabel("Previous card").tap();
  await expect(dots.first()).toHaveClass(/current/);
  // Tapping the backdrop with nothing armed closes the shop.
  await page.touchscreen.tap(4, 15);
  await expect(dialog).toHaveCount(0);
});

test("tapping the backdrop returns the inspected card to its slot", async ({ page }) => {
  const pick = page.locator(".card-slot").nth(1).locator("button");
  await pick.tap();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await dialog.evaluate(el => Promise.all(el.querySelector(".inspection-face")!.getAnimations().map(a => a.finished)));
  await page.touchscreen.tap(4, 15);
  await expect.poll(() => page.locator(".inspection-face").evaluateAll(els =>
    els.some(el => el.getAnimations().some(a => a.playState === "running"))
  ), { intervals: [20, 40] }).toBe(true);
  await expect(dialog).toHaveCount(0);
  await expect(pick).toBeFocused();
});

test("a WebView top inset does not push the wallet down again", async ({ page }) => {
  // Supply the same inset values to both engines, including WebKit without CDP.
  await page.route("**/*.css", async route => {
    const response = await route.fetch();
    const body = (await response.text())
      .replace(/env\(safe-area-inset-top\)/g, "64px")
      .replace(/env\(safe-area-inset-bottom\)/g, "32px");
    await route.fulfill({ response, body });
  });
  await page.reload();
  await expect(page.locator(".card-lab")).toHaveCSS("padding-bottom", "32px");
  expect(await page.locator(".lab-top").evaluate(el => el.getBoundingClientRect().top)).toBe(0);
});

// Rotation in degrees of an element's computed transform.
const turn = (el: Element) => {
  const m = new DOMMatrixReadOnly(getComputedStyle(el).transform);
  return Math.atan2(m.b, m.a) * 180 / Math.PI;
};

test("a fresh hand is posed and swipeable before the app finishes loading", async ({ page }) => {
  let resume!: () => void;
  const hold = new Promise<void>(resolve => { resume = resolve; });
  await page.route("**/*.wasm", async route => {
    await hold;
    await route.continue();
  });
  await page.reload({ waitUntil: "domcontentloaded" });
  const dots = page.locator(".fan-dots i");
  const leaves = page.locator(".card-slot .card-leaf");
  try {
    await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "false");
    // The pose is CSS tied to the scroll position, so it needs no script.
    if (await page.evaluate(() => CSS.supports("scroll-initial-target: nearest"))) {
      await expect.poll(() => leaves.nth(1).evaluate(el => {
        const rect = el.getBoundingClientRect();
        return Math.abs(rect.left + rect.width / 2 - innerWidth / 2);
      })).toBeLessThan(2);
      expect(Math.abs(await leaves.first().evaluate(turn))).toBeGreaterThan(10);
    }
    // A native swipe brings the last card upright before the app arrives.
    await page.locator(".fan-track").evaluate(el => el.scrollTo({ left: el.scrollWidth }));
    await expect.poll(() => leaves.last().evaluate(turn)).toBeCloseTo(0, 1);
    expect(Math.abs(await leaves.nth(1).evaluate(turn))).toBeGreaterThan(10);
  } finally {
    resume();
  }
  await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "true");
  await expect(dots).toHaveCount(3);
  await expect(dots.last()).toHaveClass(/current/);
  await page.locator(".card-slot").last().locator("button").tap();
  await expect(page.getByRole("dialog")).toHaveAccessibleName("Public Gym");
});

test("a timed deal and duplicate copies only reveal the accepted task", async ({ page }) => {
  await controls(page, "Timed challenge");
  await expect(page.locator(".card-flight [data-region=body]")).toContainText("Accept to reveal");
  const copies = page.locator(".card-slot").filter({ hasText: "Quick Snap" });
  await controls(page, "Timed challenge");
  await expect(copies).toHaveCount(2);
  await copies.last().locator("button").tap();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Accept", exact: true }).tap();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(copies.first()).not.toContainText("street sign");
  await expect(copies.first().locator(".hand-pick")).not.toHaveAccessibleName(/street sign/i);
  await expect(copies.last()).toContainText("street sign");
  await copies.last().locator("button").tap();
  await expect(dialog.getByRole("timer")).toBeVisible();
  await expect(dialog.getByText("Submit photo")).toBeVisible();
});
