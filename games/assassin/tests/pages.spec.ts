// A game of Assassin through its pages, from making it to the first catch.
// It starts a server of its own, so `cargo leptos build` has to have run.
import { test, expect, type Browser, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";

const HOME = path.join(__dirname, "..");
const PASSWORD = "sample-password";
// What only GPS Tag has.
const GPS_TAG = /gps tag|the box|hunter|hunted|curse|challenge|power-?up/i;

const freePort = () => new Promise<number>(resolve => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const { port } = server.address() as AddressInfo;
    server.close(() => resolve(port));
  });
});

const open = async (browser: Browser, url: string, size = { width: 390, height: 780 }) => {
  const context = await browser.newContext({ viewport: size, reducedMotion: "reduce" });
  const page = await context.newPage();
  page.on("pageerror", error => console.error(error.message));
  await page.goto(url);
  return page;
};

const signUp = async (page: Page, name: string, phone: string) => {
  await page.getByLabel("Player name").fill(name);
  await page.getByLabel("Phone number").fill(phone);
  await page.getByLabel("PIN").fill("1234");
  await page.getByRole("button", { name: "Join game" }).click();
  await page.getByLabel("Team name").fill(`Team ${name}`);
  await page.getByRole("button", { name: "Create team" }).click();
  await expect(page.getByText("You're in.")).toBeVisible();
};

test("a team is given a target, catches it and gets another", async ({ browser }) => {
  const [folder, port] = [mkdtempSync(path.join(tmpdir(), "assassin-")), await freePort()];
  const server = spawn(path.join(HOME, "target/debug/assassin"), {
    stdio: "inherit",
    env: {
      ...process.env,
      ADMIN_PASSWORD: PASSWORD,
      DATA_DIR: folder,
      LEPTOS_OUTPUT_NAME: "assassin",
      LEPTOS_SITE_ROOT: path.join(HOME, "target/site"),
      LEPTOS_SITE_ADDR: `127.0.0.1:${port}`,
    },
  });
  try {
    const url = `http://127.0.0.1:${port}`;
    await expect.poll(() => fetch(url).then(r => r.status, () => 0)).toBe(200);

    const gm = await open(browser, `${url}/admin`, { width: 1100, height: 900 });
    await gm.getByLabel("Admin password").fill(PASSWORD);
    await gm.getByRole("button", { name: "Sign in" }).click();
    await gm.getByLabel("Game name").fill("Office");
    await gm.getByLabel("Team limit").fill("3");
    await gm.getByRole("button", { name: "Create game" }).click();
    await gm.getByRole("link", { name: /Office/ }).click();
    await expect(gm.getByText("Starting missions")).toBeVisible();
    // Card Studio has its pack.
    await gm.getByRole("link", { name: "Open Card Studio" }).click();
    await gm.getByText("Spies").first().click();
    await expect(gm.getByText("Rear-view Mirror").first()).toBeVisible();
    await gm.goBack();
    await gm.getByRole("button", { name: "Set active" }).first().click();

    const names = ["Alex", "Kim", "Sam"];
    await gm.getByRole("button", { name: "Invite players" }).click();
    const invite = await gm.getByText(`${url}/join/`).innerText();
    await expect(gm.getByRole("img", { name: "The link as a QR code" }).locator("svg")).toBeVisible();
    await gm.getByRole("button", { name: "Close" }).click();
    // The address alone says nothing of the game. The Gamemaster's link does.
    const stranger = await open(browser, url);
    await expect(stranger.getByLabel("Invite code")).toBeVisible();
    await expect(stranger.getByText("Office")).toHaveCount(0);
    await stranger.getByLabel("Invite code").fill("WRONG");
    await stranger.getByRole("button", { name: "Continue" }).click();
    await expect(stranger.getByText("That isn’t this game’s invite code.")).toBeVisible();
    await stranger.getByLabel("Invite code").fill(invite.split("/join/")[1].toLowerCase());
    await stranger.getByRole("button", { name: "Continue" }).click();
    await expect(stranger.getByRole("button", { name: "Join game" })).toBeVisible();
    const players = await Promise.all(names.map(() => open(browser, invite)));
    for (const [i, name] of names.entries()) await signUp(players[i], name, `040000000${i}`);
    // The pack being edited is the Gamemaster's to see. Players get their game's copy.
    const art = `${url}/api/packs/spies/assets/front_mission.svg`;
    expect((await gm.request.get(art)).status()).toBe(200);
    expect((await players[0].request.get(art)).status()).toBe(401);
    await gm.getByRole("button", { name: "Start game" }).click();
    await gm.getByRole("dialog").getByRole("button", { name: "Start game" }).click();

    // Each team is after another, and holds two missions.
    const target = (page: Page) => page.getByRole("region", { name: "Your target" });
    const caught: string[] = [];
    for (const page of players) {
      await expect(target(page).getByRole("heading")).toHaveText(/^Catch Team/);
      await expect(page.locator(".card-slot")).toHaveCount(2);
      caught.push((await target(page).getByRole("heading").textContent())!.replace("Catch ", ""));
      expect(await page.locator("body").innerText()).not.toMatch(GPS_TAG);
    }
    expect([...caught].sort()).toEqual(names.map(name => `Team ${name}`));

    const [alex] = players;
    const send = async () => {
      await target(alex).getByRole("button", { name: "Photo" }).click();
      const camera = alex.getByRole("dialog", { name: "Send proof" });
      await expect.poll(() => camera.locator("video").evaluate((v: HTMLVideoElement) => v.videoWidth)).toBeGreaterThan(0);
      await camera.getByRole("button", { name: "Take photo" }).click();
      await camera.getByRole("button", { name: "Send" }).click();
      await expect(target(alex)).toContainText("The Gamemaster is checking your photo.");
      await expect(gm.getByRole("article", { name: "Catch" })).toContainText(`Is this ${caught[0]}?`);
    };
    const queue = gm.getByRole("list", { name: "Attempts to review" });
    await send();
    await queue.getByRole("button", { name: "Reject…" }).click();
    await queue.getByRole("textbox").fill("Who's that?");
    await queue.getByRole("button", { name: "Reject", exact: true }).click();
    await expect(target(alex)).toContainText("Not that one: Who's that?");

    await send();
    await queue.getByRole("button", { name: "Approve" }).click();
    const other = caught[0] === "Team Kim" ? "Team Sam" : "Team Kim";
    await expect(target(alex).getByRole("heading")).toHaveText(`Catch ${other}`);
    await gm.getByRole("tab", { name: "Targets" }).click();
    await expect(gm.getByText(`Team Alex is after ${other}`)).toBeVisible();
    await gm.getByRole("tab", { name: "Log" }).click();
    await expect(gm.getByText(`Caught ${caught[0]}`)).toBeVisible();
    expect(await gm.locator("body").innerText()).not.toMatch(GPS_TAG);
  } finally {
    server.kill();
    rmSync(folder, { recursive: true, force: true });
  }
});
