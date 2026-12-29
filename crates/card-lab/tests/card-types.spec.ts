import { expect, test } from "@playwright/test";

test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

const LAB_URL = process.env.CARD_LAB_URL ?? "http://127.0.0.1:3004/";

// The Trap type is only in the lab's own card-types.toml. No code names it.
test("a type the file adds has its own pile, limit and play", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(LAB_URL);
  await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "true");
  const pile = page.locator(".pile").filter({ has: page.locator("#trap-stack") });
  const draw = pile.locator(".pile-action");
  await expect(draw).toHaveAccessibleName("Trap · 0 of 2 traps, 3 left");

  await draw.tap();
  await expect(page.locator(".card-slot").last()).toContainText("Tripwire");
  await expect(draw).toHaveAccessibleName("Trap · 1 of 2 traps, 2 left");
  await draw.tap();
  await expect(draw).toHaveAccessibleName("Full · 2 of 2 traps, 1 left");
  await expect(draw).toBeDisabled();
  // Its cards don't fill the other piles' places.
  await expect(page.locator(".pile-action").first()).toContainText("3/5");

  await page.locator(".card-slot").last().locator("button").tap();
  const card = (await page.getByRole("dialog").locator(".swipe-up").boundingBox())!;
  const [x, y] = [card.x + card.width / 2, card.y + card.height * 0.6];
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let step = 1; step <= 8; step++) await page.mouse.move(x, y - step * card.height * 0.06);
  await page.mouse.up();
  await expect(page.getByText("Tripwire played on another team.")).toBeAttached();
  await expect(draw).toHaveAccessibleName("Trap · 1 of 2 traps, 1 left");
  await draw.tap();
  await expect(page.locator(".card-slot").last()).toContainText("False Trail");
});

test("four piles fit side by side on the narrowest phone", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.goto(LAB_URL);
  await expect(page.locator(".card-lab")).toHaveAttribute("data-ready", "true");
  const boxes = await page.locator(".table-piles > .pile").evaluateAll(piles =>
    piles.map(pile => pile.getBoundingClientRect()).map(({ left, right }) => ({ left, right })));
  expect(boxes).toHaveLength(4);
  expect(boxes[0].left).toBeGreaterThanOrEqual(0);
  expect(boxes[3].right).toBeLessThanOrEqual(320);
  boxes.slice(1).forEach((box, i) => expect(box.left).toBeGreaterThanOrEqual(boxes[i].right));
});
