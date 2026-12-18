import { expect, test, type Locator } from "@playwright/test";

test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

async function expectSeparateFaces(fan: Locator) {
  const leaves = fan.locator(".card-leaf");
  await expect(leaves).toHaveCount(3);
  const gaps = await leaves.evaluateAll(cards => {
    const boxes = cards.map(card => card.getBoundingClientRect());
    return boxes.slice(1).map((box, index) => box.left - boxes[index].right);
  });
  expect(Math.min(...gaps)).toBeGreaterThanOrEqual(0);
}

test("reduced motion keeps the whole hand card and shop price visible", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(process.env.CARD_LAB_URL ?? "http://127.0.0.1:3004/");
  await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "true");
  await expectSeparateFaces(page.getByRole("region", { name: "Hand" }));
  // WebKit can paint the mirrored back on top of a face-up pile.
  await expect(page.locator("#power-shop .game-card-back").last()).toHaveCSS("opacity", "0");
  await page.getByLabel("Shop for power-ups").tap();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Next card").tap();
  await dialog.getByRole("button", { name: /Buy Echo/ }).tap();
  await expect(dialog.getByRole("button", { name: "Buy", exact: true })).toBeVisible();
  await expectSeparateFaces(dialog);
});
