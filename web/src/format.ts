// One English line per engine Event for the log panel (spec, *Log*).
// Exhaustive: a new variant in `types.ts` fails `tsc` at the `never`.
// Our own words, never the rulebook's.
import { itemName } from "./construction";
import { PHASE_NAMES, SEGMENT_NAMES, sideName } from "./clock";
import { laneName } from "./supply";
import type { BarrageResult, Event, Location, PieceId, RaidResult, RetreatReason, Weather } from "./types";

/** How a piece is named in a line; the app passes the view's labels. */
export type Namer = (id: PieceId) => string;

const plain: Namer = (id) => id;

function list(ids: PieceId[], name: Namer): string {
  return ids.length === 0 ? "nothing" : ids.map(name).join(", ");
}

function where(loc: Location): string {
  if (loc === "eliminated") return "eliminated";
  if ("hex" in loc) return loc.hex;
  if ("box" in loc) return `the ${loc.box} box`;
  if ("transit" in loc) return `in transit ${loc.transit.from} → ${loc.transit.to}`;
  if ("port" in loc) return portName(loc.port);
  return "to be placed";
}

function portName(port: string): string {
  return port.charAt(0).toUpperCase() + port.slice(1);
}

function weather(w: Weather): string {
  if (typeof w === "string") return w;
  if ("sandstorm" in w) return `sandstorm on ${w.sandstorm.sheets.join(", ")}`;
  return `rainstorm on ${w.rainstorm.sheets.join(", ")}`;
}

function barrageResult(r: BarrageResult): string {
  if (typeof r === "string") return r === "no-effect" ? "no effect" : r;
  return `lose ${r.lose}`;
}

const REASON: Record<RetreatReason, string> = {
  "assault-result": "the assault result",
  withheld: "withheld forces",
  "must-attack": "must attack or retreat",
  "rommel-alone": "Rommel's stack destroyed",
  terrain: "cannot assault the enemy beside it",
};

const RAID: Record<RaidResult, string> = {
  "rommel-removed": "Rommel is removed for good",
  "lrdg-eliminated": "the raid fails",
  "axis-initiative-3-temporary": "the Axis initiative rating drops to 3 for a while",
  none: "no effect",
};

const STEP = { "gun-positions": "gun positions", barrage: "barrage", "assign-forces": "force assignment" } as const;

/** "N <unit>" for a count the other side may know, `withheld` when the server held it back (3.61). */
const count = (n: number | undefined, unit: string, withheld: string) => (n === undefined ? withheld : `${n} ${unit}`);

/** Replacement points waiting in a hex: repaired ones by model, captured ones by class (R-152). */
export const replacementName = (weapon: string) => (weapon.startsWith("captured ") ? weapon : `repaired ${weapon}`);

export function formatEvent(e: Event, name: Namer = plain): string {
  if (e === "set-up-complete") return "Set-up complete; play begins.";
  if (e === "rommel-recalled") return "Rommel is recalled to Germany for this Game-Turn.";
  if (e === "bizerta-opened") return "The Axis may now sail convoys to Bizerta (55.17).";
  if ("raider-spotted" in e) {
    const d = e["raider-spotted"];
    return `${name(d.piece)} entering ${d.hex} rolls ${d.roll} to stay unseen: ${d.eliminated ? "spotted and eliminated" : "not spotted"}.`;
  }
  if ("raider-announced" in e) {
    const d = e["raider-announced"];
    return d.pieces.length > 0
      ? `A raider is reported at ${d.hex}; ${list(d.pieces, name)} may try to spot it (27.43).`
      : `A raider is reported at ${d.hex}; no unit may try to spot it, each having tried this stage (27.44).`;
  }
  if ("spot-tried" in e) {
    const d = e["spot-tried"];
    return `${name(d.piece)} spends 1 CP to spot at ${d.hex}: ${d.rolls.length > 1 ? "dice" : "die"} ${d.rolls.join(", ")} (a 6 spots); ${d.eliminated.length > 0 ? `${list(d.eliminated, name)} spotted and eliminated` : "none spotted"}.`;
  }
  if ("raider-formed" in e) {
    const d = e["raider-formed"];
    return `${name(d.piece)} is formed at ${d.hex} from a TOE point of ${name(d.from)}.`;
  }
  if ("rommel-raided" in e) {
    const d = e["rommel-raided"];
    return `${name(d.piece)} raids Rommel at ${d.hex}: ${d.roll}, ${RAID[d.result]}; the raider ${d.lrdg_eliminated ? "is eliminated" : "survives"}.`;
  }
  if ("dump-raided" in e) {
    const d = e["dump-raided"];
    const guards = d.guard_roll === null ? null : `guards ${d.guard_roll}${d.guard_strength == null ? "" : ` against ${d.guard_strength}`}`;
    const die = d.roll === null ? null : `die ${d.roll}`;
    const burnt = (d.ammo_lost ?? 0) + (d.fuel_lost ?? 0) > 0 ? `${d.ammo_lost ?? 0} ammunition and ${d.fuel_lost ?? 0} fuel burnt` : null;
    const loss = d.dummy ? "a dummy, removed" : d.removed ? [burnt, "the unit removed"].filter((x) => x !== null).join(", ") : burnt;
    const parts = [guards, die, loss].filter((x) => x !== null);
    return `${name(d.piece)} raids ${name(d.target)} at ${d.hex}: ${parts.join(", ")}; the raider ${d.raider_eliminated ? "is eliminated" : "survives"}.`;
  }
  if ("patrolled" in e) {
    const d = e.patrolled;
    const sent = d.sources.map(([id, n]) => `${name(id)} ${n}`).join(", ");
    const lost = [d.killed > 0 ? `${d.killed} killed` : null, d.captured > 0 ? `${d.captured} captured` : null].filter((x) => x !== null);
    const survival = d.survival_die === undefined ? "no combat unit to meet it" : `survival ${d.survival_die}, ${lost.length > 0 ? lost.join(" and ") : "none lost"}`;
    const seen = (d.described ?? []).map((u) => `${name(u.piece)} (${u.toe} TOE)`);
    const recon = d.recon_die === undefined ? "none came back to report" : `reconnaissance ${d.recon_die}, ${seen.length > 0 ? `sees ${seen.join(", ")}` : "sees nothing"}`;
    const hit = [d.objective_killed > 0 ? `${d.objective_killed} TOE killed` : null, d.objective_captured > 0 ? `${d.objective_captured} captured` : null].filter((x) => x !== null);
    const objective = `objective loss ${d.objective_die}, ${hit.length > 0 ? hit.join(" and ") : "no loss"}`;
    return `${sideName(d.side)} patrols ${d.target} with ${sent}: ${survival}; ${recon}; ${objective}.`;
  }
  if ("phase-started" in e) {
    const c = e["phase-started"].clock;
    return `Game-Turn ${c.game_turn} OpStage ${c.stage}: ${PHASE_NAMES[c.phase]}${c.half ? ` (Player ${c.half})` : ""}${c.segment ? `, ${SEGMENT_NAMES[c.segment]}` : ""} begins.`;
  }
  if ("phase-skipped" in e) {
    const c = e["phase-skipped"].clock;
    return `${c.segment ?? c.phase}: nothing to do, skipped.`;
  }
  if ("die-rolled" in e) return `Die for ${e["die-rolled"].purpose}: ${e["die-rolled"].value}.`;
  if ("initiative-determined" in e) {
    const d = e["initiative-determined"];
    return `${sideName(d.holder)} holds the initiative${d.rolled ? " (by die roll)" : ""}.`;
  }
  if ("initiative-declared" in e) return `${sideName(e["initiative-declared"].player_a)} declares itself Player A.`;
  if ("weather-set" in e) return `Weather: ${weather(e["weather-set"].weather)}.`;
  if ("placed" in e) return `${name(e.placed.piece)} placed at ${e.placed.hex}.`;
  if ("unplaced" in e) return `${name(e.unplaced.piece)} taken back, to be placed again.`;
  if ("arrived" in e) return `${list(e.arrived.pieces, name)} arrive at ${where(e.arrived.at)}.`;
  if ("moved-off-map" in e) return `${name(e["moved-off-map"].piece)} moves off-map to ${where(e["moved-off-map"].location)}.`;
  if ("moved" in e) return `${list(e.moved.pieces, name)}: ${e.moved.from} → ${e.moved.to}${e.moved.cost === undefined ? "" : ` for ${e.moved.cost} CP`}.`;
  if ("disorganised" in e) {
    const d = e.disorganised;
    return `${name(d.piece)} takes ${d.dp} DP, now cohesion level ${d.level}.`;
  }
  if ("move-interrupted" in e) {
    const d = e["move-interrupted"];
    return `${list(d.pieces, name)} stop at ${d.at} before ${d.before}: ZOC of ${d.declare.join(", ")} to be declared.`;
  }
  if ("zoc-declared" in e) return `${e["zoc-declared"].hex} ${e["zoc-declared"].exerts ? "exerts" : "does not exert"} a ZOC.`;
  if ("reaction-offered" in e) return `Reaction offered to ${list(e["reaction-offered"].pieces, name)} against ${e["reaction-offered"].at}.`;
  if ("contact-broken" in e) return `${name(e["contact-broken"].piece)} breaks contact${e["contact-broken"].cost === undefined ? "" : ` for ${e["contact-broken"].cost} CP`}.`;
  if ("reserve-designated" in e) return `${list(e["reserve-designated"].pieces, name)} designated reserve.`;
  if ("reserve-released" in e) return `${list(e["reserve-released"].pieces, name)} released from Reserve ${e["reserve-released"].from}.`;
  if ("reserve-flipped" in e) return `${list(e["reserve-flipped"].pieces, name)} flip from Reserve I to Reserve II.`;
  if ("sealed" in e) return `${sideName(e.sealed.side)} has sealed its ${STEP[e.sealed.step]}.`;
  if ("gun-positions-set" in e) {
    const d = e["gun-positions-set"];
    return `${sideName(d.side)} guns forward: ${list(d.forward, name)}.`;
  }
  if ("barrage-plotted" in e) {
    const d = e["barrage-plotted"];
    // The enemy's plot, online, comes without its fires (3.61).
    if (d.fires === undefined) return `${sideName(d.side)} barrage plotted.`;
    const fires = d.fires.map((f) => `${name(f.piece)} ${f.points} at ${name(f.target)}`).join("; ");
    return `${sideName(d.side)} barrage plotted: ${fires || "none"}.`;
  }
  if ("barrage" in e) {
    const d = e.barrage;
    return `${sideName(d.side)} barrage on ${name(d.target)}${d.firers === undefined ? "" : ` by ${list(d.firers, name)}`}: ${d.points} points, shift ${d.shift > 0 ? `+${d.shift}` : d.shift}, reading ${d.reading}: ${barrageResult(d.result)}.`;
  }
  if ("retreated-before-assault" in e) return `${list(e["retreated-before-assault"].pieces, name)} retreat before assault to ${e["retreated-before-assault"].to}.`;
  if ("anti-armour" in e) {
    const d = e["anti-armour"];
    const how = d.points === undefined || d.shift === undefined ? "" : `${d.points} points, shift ${d.shift > 0 ? `+${d.shift}` : d.shift}, `;
    return `${sideName(d.side)} anti-armour fire at ${d.target}: ${how}reading ${d.reading}: ${d.damage} point${d.damage === 1 ? "" : "s"} of damage.`;
  }
  if ("anti-armour-released" in e) {
    const d = e["anti-armour-released"];
    return `${name(d.piece)} moves ${d.points} anti-armour point${d.points === 1 ? "" : "s"} to the assault on ${d.target}, which held no armour (14.23).`;
  }
  if ("assault" in e) {
    const d = e.assault;
    const sign = (n: number) => (n > 0 ? `+${n}` : `${n}`);
    const toe = (r: { toe_lost?: number }) => (r.toe_lost === undefined ? "" : ` (${r.toe_lost} TOE)`);
    return `${d.probe ? "Probe" : "Assault"} on ${d.target} by ${list(d.attackers, name)}: ${d.attacker_raw ?? "?"} v ${d.defender_raw ?? "?"} raw, differential ${sign(d.basic)}, ${sign(d.shifts)} shifts, column ${d.column}; attacker rolls ${d.attacker.reading} and loses ${d.attacker.pct}%${toe(d.attacker)}, defender rolls ${d.defender.reading} and loses ${d.defender.pct}%${toe(d.defender)}${d.defender.retreat ? `, retreats ${d.defender.retreat}` : ""}${d.defender.engaged ? ", engaged" : ""}${d.defender.captured ? ", captured" : ""}.`;
  }
  if ("prisoners" in e) return e.prisoners.points === undefined ? `Some of the ${sideName(e.prisoners.side)} losses are prisoners.` : `${e.prisoners.points} points of the ${sideName(e.prisoners.side)} losses are prisoners.`;
  if ("prisoners-taken" in e) return `${sideName(e["prisoners-taken"].side)} takes ${count(e["prisoners-taken"].points, "prisoner points", "prisoners")} in ${e["prisoners-taken"].hex}.`;
  if ("prisoners-marched" in e) {
    const d = e["prisoners-marched"];
    return `${sideName(d.side)} marches ${count(d.points, "prisoner points", "prisoners")} ${d.path[0]} → ${d.path[d.path.length - 1]}${d.cp === undefined ? "" : ` (${d.cp} CP)`}.`;
  }
  if ("loss-order-set" in e) {
    const d = e["loss-order-set"];
    return d.weapons.length === 0 ? `${name(d.piece)} leaves its losses to the engine.` : `${name(d.piece)} will lose ${d.weapons.join(", then ")} first.`;
  }
  if ("absorbed" in e) return `${name(e.absorbed.piece)} absorbs ${e.absorbed.points} ${replacementName(e.absorbed.weapon)} points for ${e.absorbed.cp} CP.`;
  if ("equipment-captured" in e) {
    const d = e["equipment-captured"];
    const what = d.weapon.replace(/^captured /, "");
    return `${sideName(d.side)} captures ${count(d.points, `${what} replacement points`, `${what} equipment`)} in ${d.hex}.`;
  }
  if ("construction-begun" in e) return `${sideName(e["construction-begun"].side)} begins ${e["construction-begun"].item ? `a ${itemName(e["construction-begun"].item)}` : "a project"} in ${e["construction-begun"].hex}.`;
  if ("construction-lost" in e) return `${sideName(e["construction-lost"].side)} loses its ${e["construction-lost"].item ? `${itemName(e["construction-lost"].item)} ` : ""}project in ${e["construction-lost"].hex}: a builder left.`;
  if ("fortification-built" in e) return `${sideName(e["fortification-built"].side)} fortifies ${e["fortification-built"].hex} to level ${e["fortification-built"].level}.`;
  if ("minefield-laid" in e) return `${sideName(e["minefield-laid"].side)} lays a minefield in ${e["minefield-laid"].hex}.`;
  if ("minefield-revealed" in e) return `The minefield in ${e["minefield-revealed"].hex} is ${e["minefield-revealed"].real ? "real" : "a dummy"}.`;
  if ("minefield-removed" in e) return `The minefield in ${e["minefield-removed"].hex} is taken off.`;
  if ("set-up-work-voided" in e) {
    const v = e["set-up-work-voided"];
    return `${sideName(v.side)}'s ${v.minefield ? "minefield" : "fortification"} in ${v.hex} is in an enemy ZOC and comes off: place it again.`;
  }
  if ("guards-detailed" in e) return `${name(e["guards-detailed"].piece)} details ${count(e["guards-detailed"].points, "guard points", "guards")} in ${e["guards-detailed"].hex}.`;
  if ("guards-released" in e) return `${count(e["guards-released"].points, "guard points", "Guards")} rejoin ${name(e["guards-released"].piece)} in ${e["guards-released"].hex}.`;
  if ("prisoners-escaped" in e) {
    const d = e["prisoners-escaped"];
    const parts = [d.rejoined ? `${d.rejoined} rejoin their side` : "", d.escapees ? `${d.escapees} wait there as escapees` : ""].filter(Boolean);
    return `${sideName(d.side)} prisoners escape in ${d.hex}: ${parts.join(", ")}.`;
  }
  if ("prisoners-freed" in e) return `${sideName(e["prisoners-freed"].side)} frees ${e["prisoners-freed"].points} of its men held prisoner in ${e["prisoners-freed"].hex}.`;
  if ("convoy-lanes-set" in e) {
    const lanes = e["convoy-lanes-set"].lanes;
    return lanes.length === 0 ? "Axis convoys sail by the Tripoli lane." : `Axis convoys sail by ${lanes.map(laneName).join(", then ")}.`;
  }
  if ("convoy-cancelled" in e) return `No convoy sails on ${laneName(e["convoy-cancelled"].lane)}: its port is in Commonwealth hands (56.15).`;
  if ("convoy-bombed" in e) {
    const c = e["convoy-bombed"];
    return `The Axis convoy on lane ${c.lane} is bombed at ${c.bomb_points} points: ${c.reading}, ${c.percent} %; ${c.sunk === undefined || c.units === undefined ? "supply units sunk" : `${c.sunk} of ${c.units} supply units sunk`}.`;
  }
  if ("prisoners-left-map" in e) return `${count(e["prisoners-left-map"].points, `${sideName(e["prisoners-left-map"].side)} prisoner points`, `${sideName(e["prisoners-left-map"].side)} prisoners`)} leave the map; they reach the Tripolitania box in ${e["prisoners-left-map"].stages} truck convoy phases.`;
  if ("prisoners-gone" in e) return `${count(e["prisoners-gone"].points, `${sideName(e["prisoners-gone"].side)} prisoner points`, `${sideName(e["prisoners-gone"].side)} prisoners`)} leave play at ${e["prisoners-gone"].hex}.`;
  if ("surrendered" in e) return `${list(e.surrendered.pieces, name)} surrender.`;
  if ("engaged" in e) return `${list(e.engaged.pieces, name)} are engaged.`;
  if ("retreat-ordered" in e) {
    const d = e["retreat-ordered"];
    return `${list(d.pieces, name)} must retreat ${d.hexes} hex${d.hexes === 1 ? "" : "es"} (${REASON[d.reason]}).`;
  }
  if ("retreat-bought-out" in e) {
    const d = e["retreat-bought-out"];
    return `${list(d.pieces, name)} stand ${d.short} hex${d.short === 1 ? "" : "es"} short of the ordered retreat and pay for it.`;
  }
  if ("losses" in e) return `${name(e.losses.piece)} loses ${e.losses.points} points${e.losses.motorisation ? ` and ${e.losses.motorisation} motorisation` : ""}, TOE now ${e.losses.toe}.`;
  if ("fuel-spent" in e) return `${name(e["fuel-spent"].piece)} burns ${e["fuel-spent"].fuel} fuel from ${name(e["fuel-spent"].from)}.`;
  if ("ammunition-spent" in e) return `${name(e["ammunition-spent"].piece)} fires ${e["ammunition-spent"].ammo} ammunition from ${name(e["ammunition-spent"].from)}.`;
  if ("ammunition-short" in e) return `${name(e["ammunition-short"].piece)} has no ammunition in range and does not defend.`;
  if ("supply-unit-spent" in e) return `${name(e["supply-unit-spent"].piece)} is empty and removed.`;
  if ("supply-destroyed" in e) return `${name(e["supply-destroyed"].piece)} destroyed by its own side.`;
  if ("attached" in e) return `${name(e.attached.piece)} attaches to ${name(e.attached.to)}.`;
  if ("detached" in e) return `${name(e.detached.piece)} detaches from ${name(e.detached.from)}.`;
  if ("unassigned" in e) return `${name(e.unassigned.piece)} is independent: ${name(e.unassigned.from)} is gone.`;
  if ("reassigned" in e) {
    const r = e.reassigned;
    return r.to ? `${name(r.piece)} is assigned to ${name(r.to)}.` : `${name(r.piece)} leaves ${name(r.from ?? "")} and is independent.`;
  }
  if ("motorisation-attached" in e) return `${name(e["motorisation-attached"].piece)} takes ${e["motorisation-attached"].points} motorisation points.`;
  if ("supply-planned" in e) {
    const d = e["supply-planned"];
    return `${d.side === "axis" ? "Axis" : "Commonwealth"} plans ${d.units} supply unit${d.units === 1 ? "" : "s"} for Game-Turn ${d.arrives} (die ${d.die}).`;
  }
  if ("motorisation-lost" in e) {
    const d = e["motorisation-lost"];
    return `${d.side === "axis" ? "Axis" : "Commonwealth"} loses ${d.points} motorisation points to wear (${d.percent} % of ${d.of}).`;
  }
  if ("motorisation-detached" in e) return `${name(e["motorisation-detached"].piece)} gives up its ${e["motorisation-detached"].points} motorisation points.`;
  if ("wrecks-captured" in e) {
    const d = e["wrecks-captured"];
    return `${name(d.by)} captures ${d.points} broken-down vehicle point${d.points === 1 ? "" : "s"} at ${d.hex}.`;
  }
  if ("tanks-destroyed" in e) {
    const d = e["tanks-destroyed"];
    return `${name(d.piece)} leaves ${d.points} destroyed ${d.weapon} at ${d.hex}.`;
  }
  if ("destroyed-tanks-captured" in e) {
    const d = e["destroyed-tanks-captured"];
    return `${name(d.by)} captures ${d.points} destroyed tank point${d.points === 1 ? "" : "s"} at ${d.hex}.`;
  }
  if ("destroyed-tanks-repaired" in e) {
    const d = e["destroyed-tanks-repaired"];
    const kind = d.kind === "major" ? "Major" : "Temporary";
    return `${kind} facility, destroyed ${d.weapon} at ${d.hex}: ${d.dice.join(", ")} → ${d.repaired} repaired, ${d.junked} junked of ${d.attempted}.`;
  }
  if ("broke-down" in e) {
    const d = e["broke-down"];
    return `${name(d.piece)} breakdown check, ${d.weapon}: ${d.reading} → ${d.percent} %, ${d.points} broken down.`;
  }
  if ("field-repaired" in e) {
    const d = e["field-repaired"];
    return `Field repair at ${d.hex}, ${d.weapon}: ${d.die} → ${d.repaired} of ${d.attempted} repaired.`;
  }
  if ("facility-repaired" in e) {
    const d = e["facility-repaired"];
    const kind = d.kind === "major" ? "Major" : "Temporary";
    return `${kind} facility repair at ${d.hex}, ${d.weapon}: ${d.die} → ${d.repaired} of ${d.attempted} repaired.`;
  }
  if ("towed" in e) {
    const d = e.towed;
    return `${d.points} broken-down ${d.weapon} towed ${d.from} → ${d.to}.`;
  }
  if ("air-lifted" in e) {
    const d = e["air-lifted"];
    return `${name(d.piece)} flown ${where(d.from)} → ${where(d.to)}, 12 fuel${d.fuel_from === undefined ? "" : ` from ${name(d.fuel_from)}`}.`;
  }
  if ("railed" in e) {
    const d = e.railed;
    return `${d.pieces.map(name).join(", ")} by rail ${d.from} → ${d.to}.`;
  }
  if ("load-transferred" in e) {
    const d = e["load-transferred"];
    return `${d.ammo} ammunition and ${d.fuel} fuel move from ${name(d.from)} to ${name(d.to)}.`;
  }
  if ("eliminated" in e) return `${name(e.eliminated.piece)} eliminated.`;
  if ("withdrawn" in e) {
    const m = e.withdrawn.motorisation;
    return `${list(e.withdrawn.pieces, name)} ${e.withdrawn.pieces.length === 1 ? "is" : "are"} withdrawn${m > 0 ? ` with ${m} motorisation ${m === 1 ? "point" : "points"}` : ""} (20.8x).`;
  }
  if ("withdrawal-failed" in e) {
    const d = e["withdrawal-failed"];
    return `Withdrawal of ${list(d.pieces, name)} fails, ${d.reason}: eliminated (20.83).`;
  }
  if ("withdrawn-voluntarily" in e) return `${name(e["withdrawn-voluntarily"].piece)} withdrawn voluntarily (64.75).`;
  if ("returned-from-withdrawal" in e) return `${name(e["returned-from-withdrawal"].piece)} brought back to Cairo for 2 points (64.75).`;
  if ("withdrawal-picked" in e) {
    const d = e["withdrawal-picked"];
    return `${list(d.pieces, name)} picked to withdraw as ${d.fills} (20.82).`;
  }
  if ("forces-assigned" in e) {
    const d = e["forces-assigned"];
    if (d.assignments === undefined) return `${sideName(d.side)} forces assigned.`;
    const parts = d.assignments.map((a) => {
      const aa = (a.anti_armour ?? []).map((x) => `${x.points} anti-armour${x.target ? ` at ${x.target}` : ""}`);
      const ca = (a.close_assault ?? []).map((x) => `${x.points} assault${x.target ? ` at ${x.target}` : ""}`);
      return `${name(a.piece)}: ${[...aa, ...ca].join(", ") || "nothing"}`;
    });
    return `${sideName(d.side)} forces assigned: ${parts.join("; ") || "none"}.`;
  }
  if ("combat-cp" in e) return `${name(e["combat-cp"].piece)} pays ${e["combat-cp"].cost} CP for combat.`;
  if ("combat-cp-refunded" in e) {
    const d = e["combat-cp-refunded"];
    return `${name(d.piece)} refunded ${d.cp} CP and ${d.dp} DP.`;
  }
  if ("stationed" in e) return `${name(e.stationed.ship)} puts to sea at ${e.stationed.hex} (30.1x).`;
  if ("in-port" in e) return `${list(e["in-port"].ships, name)} ${e["in-port"].ships.length === 1 ? "is" : "are"} back in Alexandria (30.1x).`;
  if ("fleet-strikes-rolled" in e) {
    const n = e["fleet-strikes-rolled"].strikes;
    return `The Axis rolls ${n} ${n === 1 ? "strike" : "strikes"} on the fleet (32.72).`;
  }
  if ("fleet-struck" in e) {
    const d = e["fleet-struck"];
    const hits = Object.entries(d.hits ?? {}).map(([ship, n]) => `${name(ship)} ${n}`);
    const sunk = (d.sunk ?? []).length > 0 ? ` ${list(d.sunk!, name)} ${d.sunk!.length === 1 ? "is" : "are"} sunk.` : "";
    return `Axis strike on Alexandria: column ${d.column}, dice ${d.reading}, ${d.damage} gun ${d.damage === 1 ? "point" : "points"} of damage${hits.length > 0 ? ` (${hits.join(", ")})` : ""}.${sunk}`;
  }
  if ("dummy-tank-placed" in e) return `${sideName(e["dummy-tank-placed"].side)} notes a dummy tank formation at ${e["dummy-tank-placed"].hex} (16.42).`;
  if ("dummy-tank-lost" in e) return `${sideName(e["dummy-tank-lost"].side)}'s dummy tank formation at ${e["dummy-tank-lost"].hex} has no formation left and is gone (16.4).`;
  if ("dummy-tank-exposed" in e) return `${sideName(e["dummy-tank-exposed"].side)}'s tanks at ${e["dummy-tank-exposed"].hex} were a dummy, and are gone (16.44).`;
  if ("chariot-raid-planned" in e) return `The Axis plans a chariot raid on Alexandria, seven OpStages from GT${e["chariot-raid-planned"].game_turn}/${e["chariot-raid-planned"].stage} (30.41).`;
  if ("chariot-raid" in e) {
    const d = e["chariot-raid"];
    const hits = Object.entries(d.hits ?? {}).map(([ship, n]) => `${name(ship)} ${n}`);
    const sunk = (d.sunk ?? []).length > 0 ? ` ${list(d.sunk!, name)} ${d.sunk!.length === 1 ? "is" : "are"} sunk.` : "";
    return `Chariot raid on Alexandria: die ${d.roll}, ${d.dice} ${d.dice === 1 ? "die" : "dice"}, ${d.damage} gun ${d.damage === 1 ? "point" : "points"} of damage${hits.length > 0 ? ` (${hits.join(", ")})` : ""}.${sunk}`;
  }
  if ("ship-repaired" in e) return `${name(e["ship-repaired"].ship)} repairs a gun point, guns ${e["ship-repaired"].guns} now (30.37).`;
  if ("captured" in e) return `${name(e.captured.piece)} captured at ${e.captured.hex}.`;
  if ("game-over" in e) {
    const r = e["game-over"].report;
    const atOnce = r.automatic ? ` Won at once: ${r.automatic}.` : "";
    return `Game over. Axis: ${r.axis ?? "no level"}; Commonwealth: ${r.cw ?? "no level"}.${atOnce}`;
  }
  return unreachable(e);
}

function unreachable(e: never): never {
  throw new Error(`unknown event ${JSON.stringify(e)}`);
}
