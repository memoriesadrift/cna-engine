# cna-engine

A rules engine for *The Campaign for North Africa*, written in Rust: the Land
Game, with the Logistics and Air Games as options. Every ruling in the
[`cna`](https://github.com/memoriesadrift/cna) repo's
`rulings/` is a switch here, so a *ruleset* is the printed rules plus one
chosen option per ruling. The rules data is read directly from `cna`, which
is a git submodule at `vendor/cna`.

This is a fork of [`basmith7/cna-engine`](https://github.com/basmith7/cna-engine),
which is archived. The computer opponent, and the browser game built around it,
are in [`cna-app`](https://github.com/memoriesadrift/cna-app).

Agents: read [`AGENTS.md`](AGENTS.md) first, for the invariants and gotchas the code doesn't show.

On top of the core sit *probes*: small programs that measure how a ruling's
options differ in play (expected losses, how often a case comes up) and
write the result to `probes/<id>.json` for the `cna` decision board. See
[the design](docs/designs/2026-09-26-engine-probes-design.md).

```bash
git clone --recursive https://github.com/memoriesadrift/cna-engine.git
cd cna-engine
cargo test
cargo run -p cna-probe -- run
```

## Playing in a browser

`web/` is the engine's own browser UI. It has no computer opponent and no
controls for the Logistics or Air Games; those are in
[`cna-app`](https://github.com/memoriesadrift/cna-app), whose UI started from
this one. It plays two ways: hot-seat,
two players at one screen on the engine compiled to WebAssembly
(`crates/cna-web`, with the `vendor/cna` data built in), or online
against `cna-server` (below). See [the
design](docs/designs/2026-10-13-minimal-ui-design.md).

```bash
rustup target add wasm32-unknown-unknown   # once
cargo install wasm-pack --version 0.15.0   # once; Node 22 as well
cd web && npm ci && npm run wasm && npm run dev
```

Open the address Vite prints. The start screen offers a new game (with
its seed shown, so a game can be repeated), the autosave as "Continue",
or a save file. In play: click a piece in the "to place" tray and then a
shaded hex; click a stack and then a shaded hex to move it along the
engine's cheapest path (Shift-click builds a path of your own, Enter
sends it); every interrupt the engine raises (ZOC declarations,
reactions, the sealed combat steps, retreats) is a panel offering only
what the engine computed; the log is the engine's events in English; the
victory report opens when the game ends. Every order goes to the engine
as the side it is waiting on and an illegal one is refused with its case;
the UI holds no rules of its own. Save downloads the state JSON
(`graziani-gt<N>-os<M>.json`); Load takes one back and refuses a file
from another `vendor/cna` commit or with its invariants broken; the state
is also autosaved to the browser's `localStorage` after every order.

**Secrecy is hot-seat only.** The screen avoids *showing* the other side's
sealed combat answers until both are in, and a curtain asks for the
keyboard to change hands (and comes down when a save or the autosave is
opened); but the autosave, a downloaded save and (in
test builds) `window.__cna` hold the whole state. Online play keeps
secrets for real.

Checks: `npm run check` (svelte-check and tsc), `npm test` (Vitest),
`npm run build`, `npx playwright test --project chromium` (headless
Chromium against the production build; the golden game
`tests/games/graziani-short.json` is played through by clicks and must
end in the same state as `replay`), and `npx playwright test -c
playwright.multiplayer.config.ts` (two players over a real server;
`tests/multiplayer/serve.sh` starts it).

## Playing online

`crates/cna-server` holds every online game and sends each player only
what their side may see, over HTTP and a live stream; accounts sign in
with Discord. See [the design](docs/designs/2026-10-13-multiplayer-server-design.md).
Locally, with a fake Discord that offers the accounts alice and bob:

```bash
docker compose -f deploy/compose.dev.yml up -d db   # Postgres on 5433
cd web && npm run build && cd ..
cargo run -p cna-server --features fake --bin fake-discord &
DATABASE_URL=postgres://cna:cna@localhost:5433/cna CNA_DEV=1 \
  CNA_PUBLIC_URL=http://localhost:3240 CNA_DISCORD_CLIENT_ID=dev \
  CNA_DISCORD_CLIENT_SECRET=dev \
  CNA_DISCORD_AUTHORIZE=http://localhost:3241/oauth2/authorize \
  CNA_DISCORD_API=http://localhost:3241/api CNA_WEB_DIST=web/dist \
  cargo run -p cna-server --bin cna-server
```

Open `http://localhost:3240`, choose "Play online", and sign in as alice;
create a game and open its invite link in a private window as bob. The
lobby lists your games, those awaiting your move first; a game's page is
`/game/<id>`. Server tests need Postgres:
`DATABASE_URL=… cargo test -p cna-server --features db-tests,test-auth,fake`.

### Self-hosting

Upstream's release image is `ghcr.io/basmith7/cna` (the server with the
browser client built in). It predates this fork's work, and this fork has
not published one: `.github/workflows/build.yml`, which runs on a `v*` tag,
still names upstream's image. To run
your own:

1. Create a Discord application; its OAuth2 redirect is
   `<your URL>/auth/discord/callback`. For turn alerts, give it a bot and a
   Discord server of its own that the bot is in (with *Create Instant
   Invite*): players join it at sign-in, since a bot only DMs people it
   shares a server with.
2. Copy `docker-compose.prod.yml` and fill a `.env` beside it from
   `deploy/.env.example`; set `CNA_PUBLIC_URL` and, if you are not behind a
   reverse proxy, drop `CNA_TRUST_PROXY`.
3. `docker compose -f docker-compose.prod.yml up -d`; `/healthz` answers
   `ok` once Postgres does. Put it behind HTTPS: session cookies are
   `Secure`.

`deploy/smoke.sh` runs that compose file locally against a fake Discord:
health, a sign-in and one game created.

## Playing headless

`cna-game` is the game state for one scenario, played from `vendor/cna`'s
data. There are ten: Operation Brevity (a training scenario from outside the
SPI rulebook), Graziani's Offensive, Rommel's Arrival, Operation Crusader, The
Last Chance, The Long Retreat, and the Italian, Desert Fox, shorter and full
campaigns. It covers set-up with
free placements, the sequence of play (§5, §7) with initiative and weather,
movement with CP, terrain, roads, stacking, zones of control, reaction and
reserves (§6, §8–10, §18), the six combat steps (§11–15) on the rules core,
and each scenario's own victory conditions (in the Land Game alone, R-110's
route trace stands in for the supply clause). Every order is validated before anything changes; an
illegal one is rejected with the SPI case it breaks. When the game is over
the state carries the victory report: each side's level and every
objective checked. Phases and systems the engine passes through are in
`NOT_SIMULATED.md`. `cna-play` drives it from files:

```bash
cargo run -p cna-play -- new grazianis-offensive --seed 7 -o state.json
cargo run -p cna-play -- show state.json
cargo run -p cna-play -- apply state.json orders.json   # [{"player": "axis", "order": {...}}, ...]
cargo run -p cna-play -- log state.json -o log.json
cargo run -p cna-play -- replay log.json -o replayed.json
```

The rest of the Land Game comes as modules (`Modules` in
`crates/cna-game/src/state.rs`), every one on in a new game and each
switched off by name with `cna-play new --without <module>,…` (an
unknown name lists them): §32's abstract supply (supply units with loads and
motorisation points, arrivals, convoys, rail, the air lift, capture),
§21–22's breakdown and repair, §24–26's construction, the fleet (§30),
patrols (§16), and each scenario's own set-up and victory rules (forts,
railheads, withdrawals, release schedules, unattached motorisation,
campaign wins), barrage of fortifications and coastal guns against
ships (§12.5, §30.35), replacement production (§20), building in play,
prisoners (§28), and the later Land rules such as Layforce, the SAS and sea
transport. Attachment and detachment (§19, with 19.5's limits and
9.26's shells) needs no module.
Older saves load with the modules off and play as they did.

A log is the scenario, the ruleset, the seed, the `vendor/cna` commit and
the accepted orders; it replays to the same state byte for byte on the same
commit. `tests/games/` holds scripted games the tests replay:
`setup.json` (set-up and one OpStage passed through) and
`graziani-short.json` (set-up, two OpStages of moves, a reaction, barrages
and a close assault, then passes to the end; its final state's SHA-256 and
victory report are pinned), with `graziani-m5.json` and
`graziani-logistics.json` for the modules and the Logistics Game. A scripted
game pins the commit and the ruleset defaults, so a submodule bump or a
changed default fails its replay test until the fixture is regenerated (the steps are under *Bumping
`vendor/cna`* in [`AGENTS.md`](AGENTS.md)).

## The Logistics Game (unfinished)

`cna-play new <scenario> --logistics`, or its tick box in
[`cna-app`](https://github.com/memoriesadrift/cna-app), plays §48–58 in place of §32: supplies held by dumps, trucks
and units, fuel, ammunition, water and stores, truck breakdown,
infantry and light guns riding in their first-line trucks,
the Axis's naval convoys and truck reinforcements, ports, coastal ships,
the Commonwealth's shipping and railway, and barrage of dumps. It starts in
every scenario except Operation Brevity, which has its own sequence of
play. It is playable but not complete: `NOT_SIMULATED.md` lists each gap. It
is not one of the modules a new game turns on by itself.

## The Air Game (unfinished)

`cna-play new <scenario> --air`, or its tick box in `cna-app`, adds §33–47: squadrons,
pilots and ground crews, maintenance, air combat and flak, bombing and
strafing, reconnaissance, transport and airdrops, Malta and the convoys. It
needs a scenario with an air set-up, which is every one but Operation
Brevity, and `NOT_SIMULATED.md` lists what it leaves out. With `--logistics`
too, the two games are played together: air supply comes out of the
Logistics Game's stocks, and aircraft strike its convoys, ports and stores.

## Probes

| File | Question |
|---|---|
| `probes/R-001.json` | When a unit that alternates a 4-DP push with rest collapses, counting the cohesion level or a DP tally |
| `probes/R-009.json` | How often the non-phasing reply barrage pins or destroys phasing infantry in a fortification, with and without the terrain shift |
| `probes/R-011.json` | Loss as a share of each side's own strength, by size ratio, under each loss base |
| `probes/R-012.json` | The defender's expected close-assault loss when fighting, against withholding everything |
| `probes/R-015.json` | Defensive anti-armour damage against armour assaulting out of rough ground up a slope, under each option |
| `probes/R-018.json` | What a supply dump costs under each option (text against charts) |
| `probes/chart-oddities.json` | How often a roll lands on a printed oddity of the Close Assault Results Table or the Morale Modifier Table |
| `probes/chart-vs-text.json` | The guarded-dump raid check, chart ("at least") against text ("above"), plus the repair-facility cost gaps |

`cargo run -p cna-probe -- check` fails when a committed probe is stale (the
`vendor/cna` commit moved, or the output changed); CI runs it. Rulings with
no switch yet are listed, with the reason, in `NOT_SIMULATED.md`.

To see the probes on the decision board, from a `cna` checkout:

```bash
python3 tools/decisions_page.py --probes ~/path/to/cna-engine/probes
```
