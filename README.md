# Sextant v2

Sextant is a clean-room Baritone-compatible automation mod for Sunrise 26.3.

The v2 branch is a fresh implementation for Sunrise. The preserved Horizon implementation is available on
the `v1` branch. Sextant targets client-only, integrated-server, and dedicated-server installations through
the Sunrise mod API.

## Design goals

- Baritone-compatible command names, settings, and task vocabulary.
- Baritone's configurable chat prefix (default `#`) is accepted alongside the `/sextant` command namespace.
- Deterministic, testable navigation and world-model code independent of the game hooks.
- Optional localhost or configured HTTP and WebSocket control endpoints.
- An explicit API key option for deployments that bind beyond loopback.
- Feature slices that can be validated against Sunrise's vanilla behavior.

The implementation is clean-room. It uses public behavior and documentation rather than Baritone source.

## Current slice

The current v2 slice contains the configuration contract, a standalone deterministic grid planner, conservative
loaded-world observation, a native Sunrise entrypoint, client and server `/sextant` command registration, and
collision-aware goal stepping on both logical sides. Distant goals use successive A* routes through loaded terrain. The planner checks headroom and support. Level diagonals can cross corner-touching platforms when both side columns are clear. On a diagonal climb or drop, both side columns must be clear at the higher floor, and the lower endpoint must have overhead clearance. Sextant rechecks the landing and corner clearance as it walks.
The client draws its current planned route in red. It updates as you walk or replan, and stays visible during `#pause`. Use `#set renderPath false` to hide it, `#set renderPathAsLine true` for a single line, or `#set renderPathIgnoreDepth false` to let terrain hide the route. Set the color with RGB bytes (for example, `#set colorCurrentPath 0,180,255`) and the width with `pathRenderLineWidthPixels`. With `fadePath` enabled, the route fades between 20 and 30 movements ahead. The overlay draws routes planned on the viewing client.

While a client route is active or paused, Sextant outlines planned obstructions in red, missing bridge or pillar supports in green, and passable fluid blocks along the movement in magenta. A shaft highlights the support to dig out. These boxes follow the remaining route segment and disappear when the corresponding block is removed or placed. Set `renderSelectionBoxes` to toggle them independently of the route line or your `#sel` regions. Set `renderSelectionBoxesIgnoreDepth false` to hide them behind terrain. Customize the RGB colors with `colorBlocksToBreak`, `colorBlocksToPlace`, and `colorBlocksToWalkInto`. The boxes use `pathRenderLineWidthPixels`.

Use `#goal x y z` to preview a destination before `#path`. Block goals have a green box, X/Z goals span the dimension’s height, and a Y-only goal marks the target level around the camera. A preferred column also marks the suggested elevation. Axis goals show the cardinal and diagonal highways at the target height. Inverting a goal switches its marker to red. `#goal clear` clears the preview.

Goal markers have independent `renderGoal`, `renderGoalAnimated`, `renderGoalIgnoreDepth`, `goalRenderLineWidthPixels`, `colorGoalBox` and `colorInvertedGoalBox` settings. `yLevelBoxSize` sets the width of the Y-level box in blocks. Enable `renderGoalXZBeacon` for a column beam that uses the game’s beacon texture. Disabling animation freezes the beam. If the active resource pack cannot supply the beam pipeline, the column keeps its wire outline.

With `allowBreak` enabled, a route can clear head and feet obstructions on supported, level cardinal steps. The planner weighs block hardness against the cost of walking around. With `allowBreak` off, `allowBreakAnyway` lists the exceptions. For example, `#set allowBreakAnyway dirt,sand` lets Sextant clear either block. Use `#set blocksToDisallowBreaking chest,trapped_chest` to protect blocks even when a task targets them. The disallow list takes precedence over exceptions.

`blocksToAvoid` lists blocks the player should route around at foot or head height. The default is `tripwire`. A listed full block can still support the player. To cross tripwire, clear the list with `#set blocksToAvoid []`. To avoid both tripwire and torches, use `#set blocksToAvoid tripwire,torch`.

`blocksToAvoidBreaking` makes routes prefer preserving crafting tables, furnaces, chests, and trapped chests by default. `avoidBreakingMultiplier` scales their estimated mining speed (default 0.1). Use comma-separated block IDs in chat and JSON arrays in the settings API. `[]` clears a list and `#set reset <name>` restores its default.

With `allowPlace` enabled, client-directed routes can bridge level gaps one block at a time in the four cardinal directions. The planner counts eligible building blocks for the route segment and weighs each placement using `blockPlacementPenalty` (default 20 ticks). The player places against the adjacent support and waits for the new floor before walking onto it. The default materials are dirt, cobblestone, netherrack and stone. Use `#set acceptableThrowawayItems oak_planks,cobblestone` to choose other solid, opaque building blocks. Server-directed routes require existing footing for these crossings.

A client-directed route can also pillar straight up when both `allowJump` and `allowPlace` are enabled. Sextant centers on the support, jumps, and places against its top face once the player’s feet clear the block. The route advances on landing. Pillars draw on the same material list, inventory budget and placement penalty as bridges. `jumpPenalty` (default 2 ticks) adds to the cost of moves that require a jump, including parkour and pillaring.

By default, bridging uses only the hotbar. With `#set allowInventory true`, Sextant also counts blocks in main storage and swaps in a stack when the hotbar runs out. It uses an empty slot first. When the hotbar is full, the held stack moves into the building material’s former slot. Equipment and the offhand stay with the player. `ticksBetweenInventoryMoves` sets the number of ticks to wait between automatic swaps (default 1). Direct inventory, item selection, crafting and menu-click commands remain available with either setting.

With `autoTool` enabled (the default), Sextant checks the hotbar before mining. With `allowInventory` enabled, it also scores tools in main storage and swaps a better tool into the hotbar before starting a break. This works for client-directed and server-directed routes and mining jobs. It prefers tools that can harvest the block, compares mining speed and Efficiency, and keeps the held slot on a tie. Route costs use the same tool estimates. `#set autoTool false` leaves the held slot selected. Use `assumeExternalAutoTool` when another mod selects tools and Sextant should plan for the best hotbar tool. `itemSaver` reserves `itemSaverThreshold` durability (default 10) and `useSwordToMine` controls whether swords can be used. Mining waits when every permitted slot would violate these settings. For targets that cannot support the player, Sextant looks for a nearby standing position with a clear view of the block.

`goal x y z` stores a goal, while `path` starts walking toward it. Bare `goal` stores the player's current feet
position and also waits for `path`. Use `goal x z` or `goto x z` to reach a column at any walkable height.
Use `goal y` or `goto y` to reach a walkable block at a height in any column. `goto x y z` stores
the goal and starts walking immediately. `invert` starts moving away from the stored goal. A height goal seeks a greater height difference, a column goal seeks horizontal distance, and a block goal uses all three axes. At a dead end Sextant waits for a route that gains distance. Use `invert` again to return to the original goal, or `stop` to cancel.
Navigation honors the `allowSprint`, `sprintAscends`, `sprintJumping`, `sprintJumpingDiagonals`, `allowJump`, `assumeStep`, `allowParkour`, `allowParkourAscend`, `allowDownward`, `allowDiagonalAscend`, `allowDiagonalDescend`, `allowWater`,
`allowLava`, `allowInventory`, `maxFallHeightNoWater`, `maxSearchNodes`, `followRadius`, `followOffsetDistance`, `followOffsetDirection`, and
`followTargetMaxDistance` settings on both logical sides. Server route engines are scoped per player, so integrated and dedicated servers retain
independent goals, route cursors, and ETA state. Water and lava traversal remain disabled by default. `reload` reapplies the settings
file and refreshes active planners without restarting the game.
With `allowParkour` and `allowJump` enabled, Sextant can jump straight across up to two empty blocks on level ground. Crossing three empty blocks requires `allowSprint` and enough food to sprint, or flight permission. With `allowParkourAscend` enabled it can land one block higher across one empty block, or two with sprint. It checks the gap, headroom and landing before takeoff, aligns with the edge and steers to the landing center.
Sextant can walk on bottom slabs by default. Use `#set allowWalkOnBottomSlab false` to route around them. A player already standing on one can step off. Beds, top slabs and double slabs remain available as footing.

With `allowJump` enabled, Sextant can climb a one-block ledge with clear overhead space. It can walk off a ledge when it observes a clear drop to a supported landing within `maxFallHeightNoWater`. For a goal below the player, `allowDownward` also permits mining the block underfoot. Sextant checks the breaking policy and looks for a solid landing within the fall limit before each mining action. Set `allowDownward` to false to preserve the block underfoot while still allowing ledge drops. The earlier setting name `maxFallHeight` remains accepted.
Use `#find chest furnace` to list observed landmark coordinates by distance. Select a result to set a goal, or use `#goto chest` to walk to a chest. Append a page number to see more results. With `chunkCaching` enabled (the default), Sextant surveys the player's chunk and its eight neighbors. Each tick it reads one horizontal layer of one chunk, alternating a band around the player with a sweep from the dimension's minimum to maximum build height. Observed containers, beds, portals, spawners and other notable blocks survive chunk unloads and game restarts. Integrated saves and dedicated servers keep region files under `sunrise-mod-data/sextant/landmarks` in the world folder. A remote client keeps its own records under the instance folder, scoped by server address, account and dimension. A connection whose address Sunrise redacts retains observations for the session. Lookup also refreshes the nearest eight blocks on each axis. Disabling the setting suspends landmark recording and lookup. Named block navigation still searches loaded terrain for any block ID.
Use `#set legitMine true` to discover mining targets by sight. Sextant checks sightlines from the player's eyes to block faces, remembers discoveries during the mining job, and scans again as new ore comes into view. Enable `legitMineIncludeDiagonals` to also discover matching blocks touching a seen ore at a face, edge, or corner. This option defaults to off. You can combine sight-based discovery with the air-distance and mining-height filters.

When a `legitMine` scan finds no ore, the miner travels to `legitMineYLevel` (default −59) and opens a strip along the compass direction it faced when sight-based mining began. It checks for ore while traveling and digging, interrupts the strip to harvest a discovery, and resumes after pickup if the job still needs ore. Changing `legitMineYLevel` redirects the running search. The normal movement and block-breaking settings apply.

Enable `#set allowOnlyExposedOres true` to limit `#mine` to targets near known air. The default exposure distance of 1 requires air on a face. Set `allowOnlyExposedOresDistance` to 2 to include targets one block behind a cave wall. Sextant measures distance in face-sharing steps and rechecks the selected target while walking. The filter defaults to off.

Use `minYLevelWhileMining` and `maxYLevelWhileMining` to limit the blocks a mining job targets. Both boundaries are inclusive. The minimum counts blocks up from the dimension’s lower build limit (default 0), and the maximum is an absolute Y coordinate (default 2031). For example, in an Overworld starting at −64, set the minimum to 54 and the maximum to −10 to mine exactly at Y = −10. Sextant can walk outside the target band to reach ore. Updating the band makes a running mining job reconsider its target.

When its local scan is empty, ordinary `#mine` searches the landmark cache for any requested block type, nearest first. It can return to an unloaded chunk and checks the block again before mining. Height limits, blacklists and exposure settings apply. Sight-based mining uses its own discoveries.

When `#goto <block>` or ordinary `#mine` runs out of targets, `exploreForBlocks` (default `true`) lets it search new chunks. The job starts in a random direction, remembers which columns it has searched, and checks again as it walks. A discovered target takes priority over exploring. Set `#set exploreForBlocks false` to end an empty search. Known targets still work, and `legitMine` continues its own strip search.

With `mineScanDroppedItems` enabled (the default), `#mine` also walks to nearby loose items that the requested blocks can drop. A closer matching stack can satisfy a count while leaving the ore intact. Disable it with `#set mineScanDroppedItems false` to restrict target selection to blocks. Server jobs check stack IDs and pickup ownership. Client jobs use the dropped item's displayed name because the pinned client SDK does not expose the stack ID. An inventory count always uses item IDs.

Both `mine [count] <block>...` and `mine <block>... [count]` accept multiple target IDs. A count is the desired inventory total for the first block’s possible drops. For example, `mine 12 redstone_ore` finishes immediately if the player carries 12 dust, and a single ore can supply several dust. The job checks inventory after each pickup and while searching. Omit the count to keep mining. Sextant reads the available block loot table to identify item and tag entries. A client-only installation uses locally available loot data and may differ from a server with custom drops. The setting `mineDropLoiterDurationMSThanksLouca` controls the minimum pause after a break in milliseconds (default 250). Counted jobs also allow time for Sunrise’s normal pickup delay. On the server, mining uses Sunrise’s player destroy path so protection, drops, tools, and break hooks remain authoritative. Server commands
are scoped to their submitting player. `cleararea <radius>` repeats the same authoritative break path for loaded
non-air blocks within the requested radius. `top` aliases `surface`. `sel pos1|pos2 [x y z]` records a cuboid corner. Each completed pair adds a selection. `sel get` lists the normalized bounds from oldest to newest, and
`come` routes the player to the client camera's current block position, which supports freecam-style navigation.
`look <yaw> <pitch>` turns the local client, or the selected player for a server-targeted request. `thisway <distance>` stores a goal along the player’s current horizontal heading. Use `path` to start walking.
`cleararea selection` clears loaded non-air blocks inside the completed selections. Bare `axis` or `highway` routes to a reachable cardinal or diagonal world highway at `axisHeight` (default `120`). Any supported landing where X or Z is zero or their absolute values match qualifies. `axis <direction>` advances in a fixed directional segment, and `surface` selects the highest walkable position in the current loaded column.

`#explore` seeks unseen chunks around the player's starting column. `#explore x z` sets the origin in block coordinates. Sextant records loaded columns within the player's view, including chunks with no landmarks. With `chunkCaching` enabled these observations survive unloading and restarts, scoped to the same save, player and dimension as landmarks. With caching disabled an exploration job remembers its own progress until it ends.

Sextant considers the closest chunks to the origin by Manhattan distance. `exploreChunkSetMinimumSize` sets the candidate count (default 10). It favors candidates nearer the player within that set and retargets when a chunk comes into view. `exploreMaintainY` biases walking toward a preferred height (default 64, or -1 for unrestricted height). `worldExploringChunkOffset` shifts the walking goal in chunks away from the origin on each changing axis (default 0). `#explorefilter path.json` excludes listed chunk coordinates, for example `[{"x":0,"z":0}]`. Paths resolve from the game directory. Server filters must be inside that directory. The file size limit is 16 MiB. Append `invert` to visit only listed chunks. The job finishes when all eligible listed chunks have been seen.
When a route to a block fails, Sextant tries another standing position with a clear view. If it exhausts those approaches, `mine` skips that block and tries the next matching ore. `goto <block>` skips its connected vein. These exclusions last for the current job and level. Set `blacklistClosestOnFailure` to false to end the job on a route failure. A search that runs out of its node budget keeps its target.
Right-clicking either half of a bed saves its head as a waypoint, including during the day. Use `#wp list bed` to see the beds in this dimension and `#wp go bed` to return. With several beds, choose one of the named locations in chat. `#set doBedWaypoints false` stops recording new interactions. On level approaches with overhead clearance, Sextant steps onto a bed or bottom slab without excavating it.
Sextant records player deaths by default. Use `#wp list death` to see the saved locations in this dimension. With one match, `#wp goal death` sets the goal and `#path` starts walking. With several matches, select a named location from chat. `#wp go death <id>` starts the return walk immediately. `#set doDeathWaypoints false` turns off future recordings and keeps existing waypoints.
Use bare `blacklist` to skip the current target manually. The explicit `blacklist <block>`, `blacklist remove <block>`, and `blacklist clear` forms manage the submitting player’s excluded block types. Waypoints can be saved, revisited, listed, and deleted with `waypoint save|go|goal|delete <name>`
or the tagged `waypoint save|go|goal|delete <tag> <name>` form, plus `waypoint list`
for the current world and dimension. `waypoint list <tag>` filters by tag, `waypoint info <name>` reports a saved position,
and `waypoint clear <tag>` removes all waypoints in a tag. Waypoints save automatically. Single-player saves and servers keep them under the world’s `sunrise-mod-data/sextant/waypoints/` directory. Server-issued commands use the submitting player’s own file. Multiplayer clients keep waypoints under the instance’s `sunrise-mod-data/sextant/waypoints/servers/`, grouped by server address, account and dimension. A connection with a redacted invite address keeps session waypoints unless you provide a file. `sethome [name]` and
`home [name]` provide default and named home aliases. `follow <uuid-or-name>` tracks an online player by UUID or
case-insensitive name and refreshes its target each tick. The client edition follows entities the server sends it. UUID selection on a client uses the profiles in its Tab list. A follow task waits when its target disappears and resumes when a matching target enters range. The explicit `follow player <name> [name ...]` and
`follow players` forms are also accepted, with the latter tracking the nearest other player. Following stops within
the configured horizontal `followRadius` (default `3`), matching Baritone's nearby-follow behavior. The optional
`followOffsetDistance` and degree-valued `followOffsetDirection` settings keep a follow target at a deterministic
horizontal offset. `followTargetMaxDistance` filters targets beyond a configured range, with `0` disabling the limit. `axisHeight` controls the Y level used by bare `axis`.
`follow entity <type ...>`
can track the nearest entity matching any of several registry types.
`sel set <block>`, `sel walls <block>`, and `sel shell <block>` build deterministic placement tasks from the completed
selections through the same inventory and block-update path as `build`. `sel sphere`, `sel hsphere`, `sel cylinder`,
and `sel hcylinder` generate bounded solid or hollow shape tasks inside each cuboid.
The client outlines completed selections in cyan and marks the blocks picked with `pos1` and `pos2` in black and orange. The first corner appears before you select the second. Shifting, expanding, contracting, undoing, and clearing selections update the preview. Use `renderSelectionCorners` to toggle corner markers or `renderSelection` to toggle the entire preview. Set `renderSelectionIgnoreDepth false` to hide lines behind terrain. Adjust `selectionLineWidth` in pixels, `selectionOpacity` from 0 to 1, and the RGB settings `colorSelection`, `colorSelectionPos1`, and `colorSelectionPos2` independently of the goal and route.

Use `#sel replace dirt grass_block bricks` to replace dirt and grass blocks with bricks in all completed selections. `#sel r` is the short form. A bare source ID matches every state of that block. A source such as `oak_log[axis=x]` matches only the listed properties. The last argument is the destination, which may also include properties or be air. Replacement uses the builder’s inventory, breaking, and placement settings.

Use `#sel copy` (or `#sel cp`) to copy all completed cuboids relative to your feet. Move to a new anchor and run `#sel paste` (or `#sel p`). Both commands also accept three absolute or `~` coordinates. For example, `#sel paste ~8 ~ ~` places the snapshot eight blocks east of where a paste at your feet would go. Copy captures block states and air from loaded blocks. Overlapping cells are copied once and gaps between cuboids are skipped. Paste uses the builder’s normal placement, inventory and breaking rules. Each player keeps a clipboard until disconnect. A failed copy preserves the previous snapshot. Container inventories and entities are outside the copied block states.

`sel expand`, `sel contract`, and `sel shift` take `all`, `oldest`, or `newest` (short forms `a`, `o`, `n`), a direction, and a distance. For example, `#sel contract newest east 2` moves the west face of the newest cuboid two blocks east. Omitting the selector applies the transform to all cuboids. `#sel undo` cancels a pending first corner or reopens the latest cuboid so you can choose its second corner again. `#sel clear` discards every selection. `#sel cleararea` builds air inside the selected cells.
Enable `#set backfill true` to fill excavated cells after walking through them. Sextant uses `acceptableThrowawayItems` from the player’s inventory, preserves existing air pockets, and leaves the route ahead open. Backfill defaults to off and requires `allowPlace`.

`tunnel` repeatedly breaks a two-block-high column in the player’s facing direction through the authoritative server
path. `tunnel <height> <width> <length>` clears a finite volume in deterministic depth, width, and height order.
`build` accepts a JSON blueprint such as

```json
{"name":"marker","blocks":[{"offset":{"x":0,"y":0,"z":0},"block":"minecraft:stone"}]}
```

and places its validated blocks in deterministic support-first order on the server.
Put a schematic in the Sunrise instance’s `schematics/` folder and run `#build house.schem`. Add coordinates to set an origin, for example `#build house.schem ~3 ~ ~-1`. Without coordinates, building starts relative to the player’s feet. Server-directed builds read the server instance’s folder. Explicit paths such as `@house.schem` and inline JSON also work.
A name without an extension first checks for an exact file, then tries `.schematic`. Set `#set schematicFallbackExtension schem` to prefer Sponge files. Classic MCEdit Alpha files use the installed game's data fixer to convert vanilla numeric block IDs and metadata, including material variants and log axes. Sextant reads WorldEdit offsets and Schematica ID mappings for named vanilla blocks. Block-entity contents, entities, and mod-specific legacy states are outside this reader’s block placement stream.

Use `#set buildIgnoreDirection true` to accept changes in log axis, horizontal facing, stair shape, top/bottom half, open state, and boolean north/east/south/west/up connections. A dispenser's six-way facing still matters. To choose specific properties by name, use `#set buildIgnoreProperties axis,waterlogged` or send a JSON array through the settings API. Both settings apply to material substitutes as well as the requested block. By default Sextant compares every property. Use `#set buildIgnoreProperties []` to clear the list.

Use `#set buildOnlySelection true` to build only the schematic cells inside your completed selections. The build takes a snapshot of those regions when it starts. The coordinates are inclusive and refer to the schematic at its build origin before any mirror or rotation. Schematic air clears occupied cells inside the regions. Both corners must be set before starting. Clipboard pastes use their own copy and paste anchors. The default is `false`.

For map art, use `#set mapArtMode true` before loading a schematic. Sextant builds the highest non-air block in each column and clears schematic air above it. It preserves everything beneath that block and skips columns made entirely of air. Glass counts as a non-air block. With `buildOnlySelection` enabled, the selection clips this surface at its untransformed world coordinates. Clipboard pastes retain every copied layer. Map-art mode defaults to `false`.

Set `buildSchematicMirror` to `FRONT_BACK` to reverse X or `LEFT_RIGHT` to reverse Z. Then set `buildSchematicRotation` to `CLOCKWISE_90`, `CLOCKWISE_180`, or `COUNTERCLOCKWISE_90`. Both default to `NONE`. A build or clipboard paste mirrors first and rotates second. A quarter turn exchanges width and depth. The low corner stays anchored unless you select a high corner. Selection and map-art masks choose source cells before the transform. Repeated pastes start from the original clipboard.

Set `schematicOrientationX`, `schematicOrientationY`, or `schematicOrientationZ` to true to align that axis's highest included coordinate with the build origin. Other axes retain their file offsets, and the blocks keep their facing. For example, setting only `schematicOrientationY` makes the Y argument to `#build` the top of the schematic.

The Sponge v3 reader places the block palette at the file’s signed offset from that origin and clears occupied cells marked as air. Clients use a visible support face and the matching inventory item. For a horizontal log, the builder needs a support face on the requested axis. For client-side placement, Sextant chooses a standing position and a point on the support face that produce the requested facing on blocks such as glazed terracotta, furnaces, barrels, observers and stairs. It uses the clicked height for upper and lower stairs, slabs and trapdoors. An ignored facing or half leaves the corresponding input unrestricted. Entity, block-entity and biome data are outside the block placement stream.
Sponge and Litematic regions include their air cells. In JSON blueprints, only listed coordinates take part. Use `#set buildSkipBlocks air` to leave schematic air untouched, or `#set buildIgnoreBlocks gold_block` to preserve gold in otherwise empty cells. `buildSkipBlocks` matches the material requested by the schematic. `buildIgnoreExisting` preserves all occupied cells and fills missing blocks. `okIfAir` names schematic materials to clear, and `okIfWater` preserves existing water. Break restrictions apply to clearing and replacement. With `allowPlace` off, Sextant can still clear schematic air. All five builder settings are available in the HTTP and WebSocket controls.

For an elevated placement, Sextant looks for a reachable standing position first. With `allowJump` enabled, it can also jump beside a freestanding column to click its top face. The builder checks overhead clearance before takeoff and checks the face again from the player's actual eye position. It waits for a reachable placement when jumping is disabled.

To repeat a build, set a signed block offset with `#set buildRepeat 4,0,-2`. `#set buildRepeatCount 3` builds the original and two translated copies. A count of `-1` repeats until stopped, and a zero vector disables repetition. Sextant checks these settings after each copy. `#stop` cancels the active job. The settings API takes the vector as a JSON array such as `[4,0,-2]`.

Schematic builds, clipboard pastes, and selection fills use the same offset. Each copy starts its layers anew. For `sel replace`, the default `buildRepeatSneaky true` reuses the positions that matched relative to the first copy. Set it to `false` to check the source block selectors against each new copy's terrain.

`#set buildInLayers true` groups schematic, clipboard, and selection work by height. Builds start at the bottom by default. Use `layerOrder true` to start at the top, `layerHeight` to group several vertical blocks per layer, and `startAtLayer` to choose the first zero-based layer in that direction. Sextant takes these settings when a build starts. A mask or selection on a schematic preserves its original layer numbers.

Within a layer Sextant tries other cells when a placement lacks material, support, or a route. By default it waits for unfinished cells before advancing. Set `skipFailedLayers true` to move on after a pass through the layer makes no progress. This setting can change during a build.

Use `#set buildSubstitutes stone->bricks,andesite` to prefer bricks and use andesite when the bricks run out. Sextant also tries the next choice when it cannot reach a suitable support face for the preferred material. Multiple rules share the same command, for example `stone->bricks,andesite,oak_log->birch_log`. Compatible block properties carry across, including a log’s axis. A builder waiting for materials resumes when the player restocks. `#set buildValidSubstitutes stone->gold_block` accepts an existing gold block wherever the schematic requests stone. Set either map to `{}` to clear it. In the settings API, use a JSON object such as `{"stone":["bricks","andesite"]}` for each map. Client builds look in the hotbar and include main storage when `allowInventory` is enabled.

`litematica` and `schematica` accept JSON, Sponge schematic, and gzip-compressed `.litematic` files through their
compatibility spellings. Litematic regions, block-state properties, negative region sizes, and packed palette data
are decoded into the same validated placement stream.
`farm [crop] [count]` finds a mature supported vanilla crop, discovering the nearest supported crop when the crop is omitted. Use `#farm 8` to harvest mature crops within eight blocks of your starting position. Use `#farm 8 orchard` to center the field on a saved waypoint. A tagged name such as `user/orchard` selects an exact match. The radius (1–128 blocks) includes the boundary and stays fixed as you walk. `farm range <radius> [crop]` applies the same boundary to a particular crop. It includes overworld crops, nether wart, stems, torchflowers,
pitcher crops, and sweet berries, harvests it through the player destroy path, collects the drop into inventory, and
replants ordinary crops from a matching seed or crop item when available. Clients plant by aiming at the soil and using the selected seed. Planting uses the hotbar and includes main storage with `allowInventory`. Use `#set replantCrops false` for harvest only. Nether wart is harvested by default. To replant it on soul sand, keep `replantCrops` on and set `replantNetherWart true`. An omitted count repeats
until stopped.

`#farm sugar_cane` and `#farm cactus` cut the second segment and leave the base to regrow. Bare `#farm` discovers both plants. With `replantCrops` disabled, the farmer can cut the base, including single-block plants. For a bounded field it skips a cut that would topple growth outside the radius. Adding `cactus_flower` to `blocksToDisallowBreaking` also protects the cactus beneath the flower.

`craft <item>` uses
Sunrise's vanilla recipe transfer path in the open crafting screen, with an optional `all` argument for the
shift-style maximum transfer.
When only the client is installed, mining and blueprint placement aim the local player and drive Sunrise's
vanilla attack and use mappings so the connected server receives ordinary player actions.
`click [slot] [left|right|quick|swap|throw|clone]` submits menu interactions through Sunrise’s normal client
container protocol, including hotbar swaps and creative cloning where vanilla permits them. A bare `click` uses
the committed crosshair block or entity as a navigation target.
`leftclick` and `rightclick` hold the corresponding vanilla client action against the current crosshair target for
the next tick.
`item <item>` selects a matching item from the local hotbar for subsequent actions.
`inventory` triggers the normal client inventory key mapping, preserving the vanilla screen-opening path.
`portal <x> <y> <z>` navigates to portal coordinates, `mount <entity-id>` uses the server ride path, bare
`mount` dismounts, and client `elytra launch` starts gliding when airborne with a usable Elytra equipped.

For a Nether flight, equip an Elytra, carry rockets, set an X/Z or block goal with `#goal`, and run `#elytra`. Take off to begin steering, or enable `#set elytraAutoJump true` to walk to a reachable nearby ledge and launch automatically. Sextant checks headroom and the drop beyond the edge before jumping. It waits and checks again if no launch is available. Automatic takeoff defaults to off and respects `allowJump`. Sextant checks nearby loaded terrain for clearance and steers with ordinary glide physics. It uses rockets from the hotbar, or main storage when `allowInventory` is enabled. `elytraFireworkSpeed` sets the horizontal speed in blocks per tick below which it uses a rocket (default 1.2). Near the goal or below `elytraMinFireworksBeforeLanding` rockets (default 5), it seeks dry footing and hands the original goal to walking navigation after touchdown. When the equipped wings fall below `elytraMinimumDurability` (default 5), Sextant equips the most durable spare from the hotbar or backpack. Set `elytraAutoSwap` to false to keep the equipped pair. Without a usable replacement, Sextant waits on the ground or seeks an early landing in flight. `#elytra boost` uses a rocket during flight. `#elytra reset` re-arms the current flight. `#pause`, `#resume` and `#stop` control steering and automatic rocket use. Client HTTP and WebSocket commands use the same flight controller.

Set
`SEXTANT_WAYPOINTS_FILE` to use an explicit shared JSON file across worlds and dimensions. Existing files retain their client and per-player keys.
The server-only `portal <dimension> <x> <y> <z>` form uses Sunrise’s dimension transfer path and retains
the normal travel hooks.
`#eta` estimates seconds to the end of the current route segment and to the active navigation goal. It uses the planner’s movement, digging, jump and placement costs for known terrain and estimates the remaining distance beyond the segment. Escape routes have an estimate for the segment only. A paused route reports travel time from where it paused. `proc` reports the current task and remaining route steps.

## Control API

The optional API is disabled by default. Enable it for an instance with environment settings before launch:

```sh
SEXTANT_API=1 \
SEXTANT_API_HOST=127.0.0.1 \
SEXTANT_API_PORT=8765 \
SEXTANT_API_KEY=change-me
```

Both transports are enabled by default. Set `SEXTANT_API_HTTP=false` or
`SEXTANT_API_WEBSOCKET=false` to disable one independently.

HTTP exposes `GET /health`, `GET /state`, `GET /settings`, `POST /settings`, `GET /commands`, and `POST /command`. WebSocket clients connect to
`/ws`. Requests use the same JSON shape on both transports. A `get` command returns the live settings object.
`POST /settings` accepts the JSON object returned by `GET /settings`, applies it immediately, refreshes active planners,
and saves it to the instance settings file before acknowledging the change.
Use `/state?player=<uuid-as-decimal-or-uuid>` or include `"player"` in a `status` request to read an individual
server player's snapshot. JSON requests accept either a decimal player id or a conventional UUID string. An unqualified state request reads the client snapshot. State responses include
position, goal, pathing state, active movement, pause state, the current task kind, and `remaining`, which reports planned route
steps after the current block. The `eta` object gives `segment_ticks` and `goal_ticks` in game ticks (20 per second at normal speed). For an open-ended escape, `goal_ticks` is `null`. Both `remaining` and `eta` are `null` when there is no planned movement.
For a `go` request, supply `x`, `y`, and `z` for a block, just `x` and `z` for a column, or just `y` for a height. Use `"target":{"axis_height":120}` to request any highway at Y=120. Wrap the coordinates in `away_from` to start an escape directly, for example `"target":{"away_from":{"y":64}}`. The `goal` in state responses uses the same representation. For example, a targeted navigation request is

```json
{"request_id":"r1","player":123,"type":"go","target":{"x":10,"y":64,"z":-4}}
```

Set `Authorization: Bearer <key>` or `X-Sextant-Key` when an API key is configured. The API server is started
from both the client and authoritative server tick hooks, so it works in single-player, integrated-server, and
dedicated-server runs.

Sextant automatically saves navigation and chat settings in `config/sextant/settings.json` under the Sunrise game directory. Worlds in the same instance share this file. Set `SEXTANT_SETTINGS_FILE` to use another JSON file. Use `reload` after editing it. An invalid file leaves the current settings in effect when reloading. `set reset` restores
all defaults, `reset` is its Baritone alias, and `set reset <name>` restores one setting. Boolean settings can also
be toggled directly, for example `#allowBreak`. Use `#followRadius 6` to assign a value or `#followRadius reset` to restore its default. `prefix` sets the literal command prefix. For example, after `#set prefix !!`, use `!!goto 10 64 -4` and `!!set reset prefix`. For a prefix containing spaces, use a quoted string such as `#set prefix "bot: "`.
`prefixControl` enables prefixed commands. `chatControl` enables bare commands such as `stop`. Both default to true for new settings files. Set `chatControl false` for prefix-only commands. `chatControlAnyway` can independently enable bare commands and defaults to false. Ordinary chat passes through. In the server-only installation, stock players can use the server’s configured prefix and their commands apply to their own player. Server settings are shared. With Sextant installed on the client, the client handles chat locally.
`set list` lists every supported setting, while `modified` and `set modified` list settings that differ from
their defaults. `set toggle <name>` toggles a boolean setting, `set save` writes the current settings file, and
`setting` and `settings` are aliases for the settings listing.
`repack` queues the loaded chunks within view distance for a full-height landmark survey and replans the current route. It starts at the player's height and spreads work over game ticks. `saveall` flushes the active player's landmark regions for this dimension and persists settings. `reloadall` flushes pending observations, rereads those regions and the settings file, and replans. `gc` compacts transient route state and replans the current goal. `render` resends nearby loaded chunks through Sunrise's authoritative
server chunk path, fixing stale client chunk visuals without restarting the world.
Common Baritone aliases are accepted, including `p`/`paws`, `r`/`unpause`/`unpaws`, `c`, `forward`, `highway`,
`waypoints`, `wp`, `selection`, `s`, `process`, `default`, `destroy`, `mod`, and `modifiedsettings`. `paused` reports the current pause state.

### Reading landmark coordinates through the API

Send a `find` command to `POST /command` or `/ws` with a unique request ID. After the game processes it, use `find_result` on either transport with the same player and the original ID as its argument.

```json
{"request_id":"survey-7","type":"command","name":"find","args":["chest","furnace"]}
{"request_id":"read-7","type":"command","name":"find_result","args":["survey-7"]}
```

A `find_result` response with `outcome: "matches"` carries `command_id`, `dimension`, `page`, `pages`, `total` and `locations`. Each location has a registry ID in `block` and integer `x`, `y`, `z` values in `position`. An empty list and a total of zero mean the survey found no matches. A disabled cache returns `outcome: "disabled"`. The server retains the latest 32 completed lookup IDs per player until logout. A read before completion or after eviction returns `find_result_unavailable`.

## Build

Use the `cargo-sunrise-mod` executable from the SDK release matching `[native].sunrise` in `sunrise-mod.toml`.
Choose the tool archive for your host from that release. From the Sextant checkout, run

```sh
cargo-sunrise-mod build
cargo test --locked
```

The build fetches the pinned SDK, compiles the native library, and writes the local package to
`target/sunrise-mod/sextant.smod`. Release signing is a separate step.

To exercise mining and bridging in fresh survival worlds on Linux, point the regression tests at a client installation with the combined mod loaded and at its prepared game resources.

```sh
python3 tools/test_column_crops.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_replant.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_farm_range.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_build_repeat.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_build_layers.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_build_substitutes.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_replace.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_clipboard.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_schematic_transform.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_schematic_origin.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_schematic_build.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_blocks_to_avoid.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_backfill.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_eta.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_landmarks.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_landmark_restart.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_cache_commands.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_bed_waypoints.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_death_waypoints.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_waypoints.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_mine_quantity.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_target_recovery.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_mining.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_bridging.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_shafts.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_parkour.py --client /path/to/sunrise-client --resources /path/to/resources
python3 tools/test_pillaring.py --client /path/to/sunrise-client --resources /path/to/resources
```

Append `--lan` to a survival test to run it with a host and a guest. The mining test also has the host direct the guest through a second ore wall.

To compare block-state transforms with your prepared game's vanilla structure tables, run `SEXTANT_TEST_RESOURCES=/path/to/resources cargo test transforms_match_vanilla_structure_tables -- --ignored`.

## Multiplayer packages

Choose one package for each installation. The combined package uses Sunrise's normal mod-list check, so a server that installs it expects joining players to install it too. For a modded client on a stock server, build the client package. To run automation on a server open to stock clients, build the server package.

```sh
python3 tools/build_sided.py client
python3 tools/build_sided.py server
```

Both commands write into `target/sunrise-mod/`. Install `sextant-client.smod` on the client, or `sextant-server.smod` on the server. The three packages share the mod ID `sextant`. Use the server player's UUID for server-side control requests.
