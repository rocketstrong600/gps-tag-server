import { test, expect, type BrowserContext } from "@playwright/test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";

test("the Gamemaster draws Echo's sectors and a team sees an answer on the map", async ({ browser }) => {
  test.setTimeout(90000);
  const server = spawn("python3", [path.join(__dirname, "../sector_game.py")],
    { stdio: ["pipe", "pipe", "inherit"] });
  const contexts: BrowserContext[] = [];
  try {
    const lines = createInterface({input: server.stdout});
    const fixture = await new Promise<any>((resolve, reject) => {
      lines.on("line", line => {
        if (line.startsWith("FIXTURE ")) resolve(JSON.parse(line.slice(8)));
      });
      server.on("exit", code => reject(new Error("Test server exited " + code)));
      server.on("error", reject);
    });
    const { url, game, routes, admin, red, blue } = fixture;
    type Cookies = Parameters<BrowserContext["addCookies"]>[0];
    const open = async (cookies: Cookies, route: string, width: number, height: number) => {
      const context = await browser.newContext({ viewport: { width, height } });
      contexts.push(context);
      await context.addCookies(cookies);
      // The map's tiles come from the internet. A blank style keeps the test offline.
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
      page.on("console", m => { if (m.type() === "error") console.error(route, m.text().slice(0, 650)); });
      page.setDefaultTimeout(15000);
      await page.goto(url + route, { timeout: 30000 });
      return page;
    };

    const gm = await open(admin, `/admin/game/${game}?tab=setup`, 1280, 900);
    const map = gm.locator(".sector-map");
    const chips = gm.locator(".sector-chip");
    if (!await gm.evaluate(() => !!document.createElement("canvas").getContext("webgl2"))) {
      // Headless Firefox here has no WebGL2. MapLibre needs it, so the editor says so.
      await expect(gm.getByText("The map couldn't open: this browser can't draw maps (it needs WebGL2)")).toBeVisible();
      return;
    }
    await expect(map.locator("canvas")).toBeVisible();
    await expect(gm.getByText("No sectors yet, so Echo can't be played.")).toBeVisible();
    // Tap out an outline, closing it on its first corner. The map is measured
    // once the Draw button has scrolled it into view.
    const outline = async (corners: number[][]) => {
      await gm.getByRole("button", { name: "Draw a sector" }).click();
      const corner = (await map.boundingBox())!;
      for (const [x, y] of [...corners, corners[0]]) {
        await gm.mouse.click(corner.x + x, corner.y + y);
        await gm.waitForTimeout(300);
      }
    };
    const draw = async (name: string, left: number) => {
      await outline([[left, 120], [left + 160, 120], [left + 160, 260], [left, 260]]);
      await gm.getByLabel("Name the new sector").fill(name);
      await gm.getByRole("button", { name: "Save sector" }).click();
    };
    await draw("North", 200);
    await expect(chips).toHaveText(["North"]);
    await expect(gm.getByText("One sector so far. Echo needs at least two.")).toBeVisible();
    await draw("south", 500);
    await expect(chips).toHaveText(["North", "south"]);

    // Names are unique whatever their case.
    await outline([[300, 300], [420, 300], [420, 400]]);
    await gm.getByLabel("Name the new sector").fill("NORTH");
    await gm.getByRole("button", { name: "Save sector" }).click();
    await expect(gm.getByText("Another sector is already called NORTH")).toBeVisible();
    await gm.getByRole("button", { name: "Discard" }).click();
    await expect(chips).toHaveCount(2);

    // Saved, and framed on the sectors when the page opens again.
    await gm.reload();
    await expect(map.locator("canvas")).toBeVisible();
    await expect(chips).toHaveText(["North", "south"]);
    await chips.filter({ hasText: "North" }).click();
    await expect(gm.getByLabel("Sector name")).toHaveValue("North");
    await gm.getByLabel("Sector name").fill("Harbour");
    await gm.getByRole("button", { name: "Rename" }).click();
    await expect(chips).toHaveText(["Harbour", "south"]);
    // The newest is on top; the list runs from the bottom of the stack.
    await chips.filter({ hasText: "south" }).click();
    await expect(gm.getByRole("button", { name: "Bring to front" })).toBeDisabled();
    await gm.getByRole("button", { name: "Send to back" }).click();
    await expect(chips).toHaveText(["south", "Harbour"]);
    await expect(gm.getByRole("button", { name: "Send to back" })).toBeDisabled();
    await gm.getByRole("button", { name: "Delete…" }).click();
    await gm.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(chips).toHaveText(["Harbour"]);

    // Leaving the tab takes the map, and its WebGL context, away.
    await gm.getByRole("tab", { name: "Live" }).click();
    await expect(map.locator("canvas")).toHaveCount(0);
    // The Gamemaster's Map tab shows everything: active spoofs, Radar pins and team intel.
    await gm.getByRole("tab", { name: "Map" }).click();
    const gmMap = gm.locator(".gm-live-map");
    await expect(gmMap.locator("canvas")).toBeVisible();
    await expect(gm.getByRole("button", { name: /^Decoy/ })).toBeVisible();
    await expect(gm.getByRole("button", { name: /Blue \(Radar\)/ })).toBeVisible();
    await expect(gm.getByRole("button", { name: /Blue: Echo: Lagoon/ })).toBeVisible();
    await gm.getByRole("tab", { name: "Setup" }).click();
    await expect(gmMap.locator("canvas")).toHaveCount(0);
    await expect(map.locator("canvas")).toBeVisible();

    const phone = await open(red.cookies, "/", 375, 667);
    // Red (Hunted) sees its active Decoy spoof and Radar pin, never Blue's Echo.
    // Phone GPS is watched only while a player asks it to.
    await phone.context().grantPermissions(["geolocation"]);
    await phone.context().setGeolocation({ latitude: -16.92, longitude: 145.77, accuracy: 10 });
    await phone.evaluate(() => {
      const gps = navigator.geolocation;
      const watch = gps.watchPosition.bind(gps);
      const clear = gps.clearWatch.bind(gps);
      const watches = new Set<number>();
      gps.watchPosition = (...args) => {
        const id = watch(...args);
        watches.add(id);
        return id;
      };
      gps.clearWatch = id => { watches.delete(id); clear(id); };
      Object.assign(window, { watches });
    });
    const tracking = () => phone.evaluate(() => (window as any).watches.size);
    const show = phone.getByRole("button", { name: "Map", exact: true });
    const area = phone.getByRole("dialog", { name: "Map", exact: true });
    await expect(show).toBeEnabled();
    if (process.env.SHOTS) await phone.screenshot({ path: `${process.env.SHOTS}/map-hud.png` });
    await show.click();
    await expect(area.locator("canvas")).toBeVisible();
    await expect(area.getByRole("button", { name: /^Decoy/ })).toBeVisible();
    await expect(area.getByRole("button", { name: /Blue · Radar/ })).toBeVisible();
    await expect(area.getByText("Lagoon")).toHaveCount(0);
    await area.getByRole("button", { name: /^Decoy/ }).click();
    // Sector shortcuts live behind the Sectors control so active indicators stay first.
    await area.getByRole("button", { name: /^Sectors/ }).click();
    await area.getByRole("button", { name: "Harbour" }).click();
    expect(await tracking()).toBe(0);
    if (process.env.SHOTS) await phone.screenshot({ path: `${process.env.SHOTS}/map-area.png` });
    await area.getByRole("button", { name: "Find my location" }).click();
    await expect(area.locator(".maplibregl-user-location-dot")).toBeAttached();
    await expect(area.locator(".maplibregl-user-location-accuracy-circle")).toBeAttached();
    await expect.poll(tracking).toBe(1);
    await chips.filter({ hasText: "Harbour" }).click();
    await gm.getByLabel("Sector name").fill("Pier");
    await gm.getByRole("button", { name: "Rename" }).click();
    await area.getByRole("button", { name: /^Sectors/ }).click();
    await expect(area.getByRole("button", { name: "Pier" })).toBeEnabled();
    await expect(area.locator(".maplibregl-ctrl-geolocate-active")).toBeVisible();
    if (process.env.SHOTS) await phone.screenshot({ path: `${process.env.SHOTS}/map-gps.png` });
    // Jumping to a sector releases the camera lock while keeping the dot live.
    await area.getByRole("button", { name: "Pier" }).click();
    await expect(area.locator(".maplibregl-ctrl-geolocate-background")).toBeVisible();
    await expect.poll(tracking).toBe(1);
    await area.getByRole("button", { name: "Find my location" }).click();
    await expect(area.locator(".maplibregl-ctrl-geolocate-active")).toBeVisible();
    await area.getByRole("button", { name: "Close map" }).click();
    await expect(phone.locator(".player-map canvas")).toHaveCount(0);
    await expect.poll(tracking).toBe(0);
    await show.click();
    await area.getByRole("button", { name: /^Sectors/ }).click();
    await expect(area.getByRole("button", { name: "Pier" })).toBeEnabled();
    expect(await tracking()).toBe(0);
    await phone.keyboard.press("Escape");
    await expect(area).toBeHidden();

    // Blue (Hunter) sees its own Echo indicator on the map, never Red's Decoy or Radar.
    const hunter = await open(blue.cookies, "/", 375, 667);
    const hunterMap = hunter.getByRole("dialog", { name: "Map", exact: true });
    await hunter.getByRole("button", { name: "Map", exact: true }).click();
    await expect(hunterMap.locator("canvas")).toBeVisible();
    await expect(hunterMap.getByRole("button", { name: /Echo: Lagoon/ })).toBeVisible();
    await expect(hunterMap.getByText("Decoy")).toHaveCount(0);
    await expect(hunterMap.getByText("Radar")).toHaveCount(0);
    await hunter.keyboard.press("Escape");
    await expect(hunterMap).toBeHidden();

    // The report opens its card with the map on it.
    await hunter.locator(".drawer-handle.right").click();
    await hunter.getByRole("button", { name: /^Echo/ }).click();
    const card = hunter.getByRole("dialog", { name: "Echo" });
    await expect(card.getByText("The Box is in Lagoon.")).toBeVisible();
    await expect(card.locator(".sector-map canvas")).toBeVisible();
    await card.getByRole("button", { name: "Close" }).click();
    await expect(hunter.locator(".sector-map")).toHaveCount(0);

    // Reassigning a Hunted player off their team strips Box/Spoof immediately
    // from both chips and MapLibre layers while session/map reloads wait, and a
    // delayed pre-reassignment response cannot restore them.
    await show.click();
    await expect(area.getByRole("button", { name: /^Decoy/ })).toBeVisible();
    await expect(area.locator(".sector-map")).toHaveAttribute("data-indicators", "2");

    let holdSession = true;
    const heldSession: (() => void)[] = [];
    await phone.context().route(`**${routes.get_session_state}*`, async route => {
      if (holdSession) {
        await new Promise<void>(resolve => heldSession.push(resolve));
      }
      await route.continue();
    });

    // Catch one pre-reassignment get_player_map poll (still carrying Decoy) and
    // hold its fulfilled response until after reassignment arrives via SSE.
    let staleCaught!: () => void;
    const staleReady = new Promise<void>(resolve => { staleCaught = resolve; });
    let releaseStale!: () => void;
    const staleGate = new Promise<void>(resolve => { releaseStale = resolve; });
    let holdPostMap = true;
    const heldPostMap: (() => void)[] = [];
    let mapCalls = 0;
    await phone.context().route(`**${routes.get_player_map}*`, async route => {
      const n = ++mapCalls;
      if (n === 1) {
        const resp = await route.fetch();
        staleCaught();
        await staleGate;
        await route.fulfill({ response: resp });
        return;
      }
      if (holdPostMap) {
        await new Promise<void>(resolve => heldPostMap.push(resolve));
      }
      await route.continue();
    });

    await staleReady;
    const reassign = await gm.request.post(url + routes.admin_assign_player, {
      form: { game_id: String(game), player_id: String(red.player), team_id: String(blue.team) },
    });
    expect(reassign.ok(), await reassign.text()).toBe(true);

    // Immediately clears all old team indicators (Decoy and Radar) while both
    // session reload and post-reassignment map fetch wait.
    await expect(area.getByRole("button", { name: /^Decoy/ })).toHaveCount(0);
    await expect(area.getByRole("button", { name: /Blue · Radar/ })).toHaveCount(0);
    await expect(area.locator(".sector-map")).toHaveAttribute("data-indicators", "0");

    // Releasing the stale pre-reassignment response must not restore either indicator.
    releaseStale();
    await phone.waitForTimeout(300);
    await expect(area.getByRole("button", { name: /^Decoy/ })).toHaveCount(0);
    await expect(area.getByRole("button", { name: /Blue · Radar/ })).toHaveCount(0);
    await expect(area.locator(".sector-map")).toHaveAttribute("data-indicators", "0");

    holdPostMap = false;
    heldPostMap.splice(0).forEach(fn => fn());
    holdSession = false;
    heldSession.splice(0).forEach(fn => fn());
  } finally {
    for (const context of contexts) await context.close();
    server.stdin?.end();
  }
});
