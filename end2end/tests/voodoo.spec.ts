import { test, expect, type BrowserContext } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("Voodoo Doll picks a map spot, blocks claims, shows on map, and clears on GPS check-in", async ({ browser, browserName }) => {
  // Playwright's WebKit can't change geolocation mid-session (see intel.spec.ts).
  test.skip(browserName === "webkit", "Playwright's WebKit can't walk");
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../voodoo_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({ input: server.stdout });
    const waitForPrefix = (prefix: string) => new Promise<string>((resolve, reject) => {
      const onLine = (line: string) => {
        if (line.startsWith(prefix)) {
          lines.off("line", onLine);
          resolve(line.slice(prefix.length));
        }
      };
      lines.on("line", onLine);
      server.once("exit", code => reject(new Error("Test server exited " + code)));
      server.once("error", reject);
    });

    const fixture = JSON.parse(await waitForPrefix("FIXTURE "));
    const { url, claim_code, red, blue } = fixture;
    type Cookies = Parameters<BrowserContext["addCookies"]>[0];
    const open = async (cookies: Cookies, route: string) => {
      const context = await browser.newContext({ viewport: { width: 375, height: 667 } });
      contexts.push(context);
      await context.addCookies(cookies);
      await context.route("https://tiles.openfreemap.org/**", r => r.request().url().includes("/styles/")
        ? r.fulfill({ json: {
            version: 8,
            glyphs: "https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf",
            sources: {},
            layers: [{ id: "background", type: "background", paint: { "background-color": "#0c0c0c" } }],
          } })
        : r.fulfill({ status: 200, contentType: "application/x-protobuf", body: "" }));
      const page = await context.newPage();
      page.on("pageerror", error => console.error(error.message));
      page.setDefaultTimeout(15000);
      await page.goto(url + route, { timeout: 30000 });
      return page;
    };

    const redPage = await open(red.cookies, "/");
    test.skip(
      !await redPage.evaluate(() => !!document.createElement("canvas").getContext("webgl2")),
      "WebGL2 is unavailable in this browser",
    );

    // Red opens Voodoo Doll: sole eligible rival Blue is preselected, so picking
    // a spot on the map commits directly via "Play on Blue".
    await redPage.getByRole("button", { name: /Voodoo Doll/ }).first().click();
    const inspect = redPage.locator("dialog.card-inspection[open]");
    await expect(inspect).toBeVisible();
    await inspect.locator(".swipe-commit").press("Enter");

    const tray = inspect.locator(".play-tray");
    await expect(tray).toBeVisible();
    await expect(tray.getByRole("radio", { name: /Blue/ })).toHaveAttribute("aria-checked", "true");
    await expect(tray.getByRole("button", { name: /Confirm/ })).toBeDisabled();

    await tray.getByRole("button", { name: /Target location/ }).click();
    const picker = redPage.locator("dialog.location-picker[open]");
    await expect(picker.locator("canvas")).toBeVisible();
    await expect(picker.getByRole("button", { name: "Back" })).toBeVisible();
    await expect(picker.getByRole("button", { name: "Harbour" })).toBeEnabled();
    await expect(picker.getByRole("button", { name: "Pin centre" })).toBeEnabled();
    await expect(picker.getByText("Choose a spot inside a sector.")).toBeVisible();
    // Click near the centre of the framed Harbour sector.
    const box = (await picker.locator(".sector-map").boundingBox())!;
    await redPage.mouse.click(box.x + box.width * 0.48, box.y + box.height * 0.52);
    await expect(picker.getByText("Inside Harbour.")).toBeVisible();
    await picker.getByRole("button", { name: "Play on Blue" }).click();
    await expect(picker).toBeHidden();
    await expect(redPage.getByRole("button", { name: /Voodoo Doll/ })).toHaveCount(0);

    // Fetch the exact coordinates saved for Blue's incoming Voodoo Doll instance.
    const spotPromise = waitForPrefix("SPOT ");
    server.stdin?.write("SPOT\n");
    const spotStr = (await spotPromise).trim();
    const [lat, lon] = spotStr.split(",").map(Number);
    expect(Number.isFinite(lat) && Number.isFinite(lon)).toBe(true);

    // Blue sees the claim-lock notice (and no duplicate HUD active-card chip) and "Claim locked" in the Box row.
    const bluePage = await open(blue.cookies, "/");
    await bluePage.context().grantPermissions(["geolocation"]);
    await expect(bluePage.getByRole("button", { name: /Complete Voodoo Doll to claim The Box/ })).toBeVisible();
    await expect(bluePage.locator(".hud-claim")).toHaveText("Claim locked");
    await expect(bluePage.locator(".hud-card")).toHaveCount(0);

    await bluePage.getByRole("button", { name: "Map", exact: true }).click();
    const blueMap = bluePage.getByRole("dialog", { name: "Map", exact: true });
    await expect(blueMap.locator("canvas")).toBeVisible();
    await expect(blueMap.getByRole("button", { name: /Voodoo Doll/ })).toBeVisible();
    await blueMap.getByRole("button", { name: "Close map" }).click();
    await expect(blueMap).toBeHidden();

    // Blue cannot claim The Box yet.
    await bluePage.goto(`${url}/claim/${claim_code}`);
    await expect(bluePage.getByRole("heading", { name: "Claim locked" })).toBeVisible();
    await expect(bluePage.getByText(/Go to Harbour · 30 m to clear Voodoo Doll\./)).toBeVisible();
    await bluePage.getByRole("link", { name: /Complete Voodoo Doll/ }).click();

    // Blue is taken to the Voodoo Doll card, which shows its destination and opens the map on top.
    const blueInspect = bluePage.locator("dialog.card-inspection[open]");
    await expect(blueInspect).toBeVisible();
    const destBtn = blueInspect.getByRole("button", { name: /Show Harbour · 30 m on map/ });
    await expect(destBtn).toBeVisible();
    await destBtn.click();
    await expect(blueMap).toBeVisible();
    await expect(blueMap.locator("canvas")).toBeVisible();
    await blueMap.getByRole("button", { name: "Close map" }).click();
    await expect(blueMap).toBeHidden();
    // Closing the map returns straight to the card inspector, ready to swipe proof.
    await expect(blueInspect).toBeVisible();

    // First send GPS far away -> rejected.
    await bluePage.context().setGeolocation({ latitude: lat + 0.005, longitude: lon, accuracy: 8 });
    await blueInspect.locator(".swipe-commit").press("Enter");
    const sheet = bluePage.locator("dialog.evidence-sheet[open]");
    await expect(sheet).toBeVisible();
    await sheet.getByRole("button", { name: "Send my location" }).click();
    await expect(sheet).toBeHidden();
    await expect(blueInspect.getByText(/within 30 m/i)).toBeVisible();

    // Now move to the chosen spot -> auto-approved, curse clears, claim unlocks!
    await bluePage.context().setGeolocation({ latitude: lat, longitude: lon, accuracy: 8 });
    // `locate()` reuses a fix up to 5 seconds old.
    await bluePage.waitForTimeout(5500);
    await blueInspect.locator(".swipe-commit").press("Enter");
    await expect(sheet).toBeVisible();
    await sheet.getByRole("button", { name: "Send my location" }).click();
    await expect(sheet).toBeHidden();

    await expect(bluePage.getByRole("button", { name: /Complete Voodoo Doll to claim The Box/ })).toHaveCount(0);
    await bluePage.goto(`${url}/claim/${claim_code}`);
    await expect(bluePage.getByRole("button", { name: "Confirm claim" })).toBeVisible();
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
});
