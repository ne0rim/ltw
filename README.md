# Lead the Way

A first-person infantry and command game. You are an officer in a Canadian
rifle platoon: you fight in first person, and you command your sections from
the field with keys, a command wheel or the tactical map. You can also hand
the platoon to the AI. The enemy is commanded by the same AI, with the same
orders.

The game has two halves:

- **`core/`**: the simulation, in pure Rust (bevy_ecs). Soldiers, units,
  orders, AI command, tactics, ballistics, maps and saves. It never depends
  on Godot.
- **`client/`**: the Godot project. It draws and plays what the sim says.
  The one exception is the player's own body: Godot moves it and reports it
  to the sim each frame.

They are joined by **`godot-extension/`**, a Rust GDExtension that wraps the
sim in a `SimBridge` node.

## Getting started

You need [Rust](https://rustup.rs) (edition 2024), Godot 4.5 or newer, and
[Git LFS](https://git-lfs.com). Models, textures, map heights and all JSON
(game data and maps) are stored in LFS. Without it they arrive as small
pointer files, and neither the core nor the game will build.

```powershell
git lfs install
git lfs pull
.\build.ps1
```

`build.ps1` runs the core tests, builds the extension DLL (debug by default),
and on the first run imports the project into Godot so the editor knows the
extension's classes. Then open `client\project.godot` and press Run (F5).

- `.\build.ps1 -Release` builds the optimised DLL.
- `.\build.ps1 -SkipTests` skips the core tests.
- Set `LTW_GODOT` to the Godot console `.exe` if the script can't find Godot.
- If the build says the DLL is in use, close Godot or the running game first.

Core tests on their own:

```powershell
cargo test --manifest-path core\Cargo.toml
```

## Repository layout

```
ltw/
  core/                     Simulation (Rust, no Godot)
    src/
      sim.rs                Fixed-tick sim (30 Hz) and its public API
      components/           ECS data, one file per area (combat, command,
                            mission, orders, organisation, weapon, ...)
      entities/             What each entity is made of, and spawning
                            (player, soldier, weapon, unit, platoon)
      systems/              Per-tick logic
        command/            AI commanders: missions, platoon and section plans
        orders/             Apply, move, fire, take cover, reload, report
        combat.rs           Resolve shots: hits, kills, suppression
        engage.rs           Fire modes: spot the enemy and fire on your own,
                            take cover when fired on
        player.rs           Watch the player-controlled soldier
        terrain.rs          Keep soldiers on the ground
      tactics/              Reading the ground: cover, enemy sight, covered
                            routes, fire base and assault sites, a
                            soldier's cover from a threat
      map/                  Map definitions, terrain heights, objects, index
      ballistics.rs         Accuracy, bullet paths, hit tests
      formation.rs          Formation shapes and member positions
      save.rs               Save files (world <-> plain data, JSON)
      event_log.rs          Buffered sim event log with repeats collapsed
      data.rs               Loads the JSON in core/data (embedded at build)
      rng.rs                Seeded random numbers
      bin/mapgen/           Map generator (developer tool): main.rs places
                            things, landform.rs shapes the ground,
                            erosion.rs weathers it, cover.rs says what
                            the ground is made of
    data/
      weapons.json          Weapon stats
      veterancy.json        Veterancy levels
      surnames.json         Soldier names
      maps/hill/            The training map: map.json, heights.bin and
                            ground.bin (LFS)
  godot-extension/          Rust <-> Godot bridge (builds ltw_godot.dll)
    src/
      sim_bridge.rs         SimBridge node: owns the sim, ticks it, exposes
                            orders, state, events, save/load to GDScript
      map_file.rs           MapFile: reads a map without a sim (for the editor)
      map_dicts.rs          Map data as Godot Dictionaries / packed arrays
      terrain_mesh.rs       Builds terrain chunk meshes in Rust
  client/                   Godot project (everything you see and hear)
    scenes/                 main, player, props, ui (HUD, crosshair, tac map)
    scripts/                All GDScript, flat, kept apart from scenes
    shaders/                Terrain and tactical map shaders
    assets/models/          Exported .glb models (characters, weapons)
    presentation/           Godot resources for how things look and handle
                            (e.g. weapons/m16a2.tres)
    lt_way.gdextension      Points Godot at the debug / release DLL
  art-source/               Source art
    scripts/blender/        Python that builds models in Blender (see its README)
    scripts/export-weapon.ps1  Export a hand-edited .blend to the game
    characters/ weapons/ textures/   .blend files and generated textures
  build.ps1                 Test + build everything for Godot
```

## How it fits together

**The tick.** `Sim::update` collects real frame time and runs whole ticks of
1/30 s (at most 8 per frame, so a long freeze can't snowball). Each tick runs
these systems in order:

```
run_missions -> command_platoons -> command_sections      (AI decides)
apply_orders -> move_soldiers -> keep_on_ground           (orders, movement)
engage -> reload_weapons -> fire_control -> resolve_shots (combat)
recover_from_suppression
report_fire_complete -> report_in_position                (reports)
watch_player_movement -> start_queued_orders
```

Tick rate, time scale and pause can be changed on the `SimBridge` node in
the Inspector, also while the game runs (Remote scene tree).

**Command.** Every unit level takes orders from a controller: a script, the
player or the AI. Both sides have the same options, and AI orders go through
the same checks as the player's. A unit's work is layered:

```
Mission     "Assault and capture the hilltop"    (what the unit is told)
Objectives  clear -> capture                      (worked out by the AI)
Task/Plan   the commander picks a playbook and gives each sub-unit a task
            (fire base here, flank there)
Orders      move, fire, take cover, formation,    (what soldiers carry out)
            fire mode
```

Playbooks include harbour, linear and all-round defence, fire base and
assault, two up, bounding advance, patrol and withdraw. The `tactics` module
chooses covered routes and fire base and assault positions from the ground.
An attack is planned as soon as the mission starts: every section sets off
from where it is for its own part (fire base, flank), with no form-up point
for the whole platoon first.

**Dev mode** (Ctrl+Alt+1) hands your platoon to the AI. Sections still
carrying out orders you gave them, including queued ones, finish them first,
then take their part in the AI's plan.

**Edit mode.** In dev mode the tactical map (T) is an editor. Click a soldier
of either side to select their section (Shift+click adds or removes one,
Alt+click takes the whole platoon), then right-click to put them down there
at once (`Sim::dev_place_units`). They keep their formation, face away from
where they were, drop their orders, and their AI platoon makes a fresh plan.

**Cover.** Tree trunks, boulders and sandbags stop rounds. A soldier taking
cover gets behind whichever is nearest and actually blocks the line of fire
from the enemy (`tactics::cover`). This happens on a take-cover order, when
a halted unit is fired on, and when a unit on the move is fired on: it
breaks off its move, takes cover, shoots back as its fire mode allows, and
carries on once the firing has died down (`systems::orders::take_cover`).

**Maps.** A map is a folder in `core/data/maps/<id>/`, embedded into the core
when it is built (list new maps in `MAP_FILES` in `core/src/data.rs`). The
core owns the map; the client draws what the core loaded. In the editor, the
`MapFile` class shows the same map without running the sim. Regenerate the
hill map with:

```powershell
cargo run --release --manifest-path core\Cargo.toml --bin mapgen
```

This overwrites hand edits to `map.json`. See `core/src/map/mod.rs` for the
file format, including force tasks.

**Saves and logs.** The game loads `user://save.json` at start and saves when
the window closes. Every sim event goes to `user://logs/sim_events.log`
(buffered, repeats collapsed). Printing events to the console is off by
default because it is slow; turn on `print_events` on the main scene to see
them there.

## Controls

| Keys | Action |
|---|---|
| WASD, Space | Move, jump |
| Ctrl / Shift | Tactical pace / sprint |
| C / X | Crouch / prone |
| LMB / RMB | Fire / aim |
| R / B | Reload / fire mode |
| F | Use (ammo box: refill magazines) |
| T | Tactical map (right-click on it to move the selected units) |
| Ctrl+1/2/3, Ctrl+4 | Select 1/2/3 Section, Platoon HQ |
| Ctrl+M / Ctrl+F | Selected units move / fire at the crosshair |
| Ctrl+G | Selected units take cover from the enemy at the crosshair |
| Hold Q | Command wheel: orders (incl. take cover), formations, fire modes |
| Shift (with an order) | Queue it after the current orders |
| Ctrl+Alt+1 | Dev mode: bird's-eye camera, AI commands your platoon |
| T in dev mode | Edit mode map: click select (Shift add, Alt platoon), right-click place |
| Ctrl+Alt+2 / Ctrl+Alt+3 | Controls panel / game panel |

## Conventions

- World units are metres, +Y up, centred on the origin. North is -Z. Compass
  headings are clockwise from north.
- Rust: no star (`*`) imports; components, entities and systems each live in
  their own folder; run `cargo fmt`.
- Godot: scripts go in `client/scripts/`, scenes in `client/scenes/<area>/`,
  shaders in `client/shaders/`. Make reusable pieces their own small scene and
  script.
- The player side is Canadian: Canadian ranks, sections and terms.
- Models are built from code in Blender, then hand-edited. Never overwrite a
  hand-edited `.blend` (see `art-source/scripts/blender/README.md`).
