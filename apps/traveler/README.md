# lite-traveler

Traveler: a map to search, plan routes on and drive with, trips with their recorded track,
saved places and the assistant's travel plans.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-traveler                                   # the window
lite-traveler place LAT LON [NAME]              # that place with its card
lite-traveler directions LAT LON PROFILE [NAME] # the routes there (car, bike, foot)
lite-traveler navigate LAT LON PROFILE [NAME]   # guidance there at once
lite-traveler trip ID | card ID                 # a trip, a saved card
lite-traveler --widgets                         # the Trip widget process
lite-traveler --mcp                             # the MCP server
```

## Use

Ctrl+F searches, Esc goes back or ends guidance, Tab moves between the two ends of a route.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### The map

LiteAura draws it with MapLibre on WebGL. Here a worker (`src/map.rs`,
`src/render.rs`) decodes OpenFreeMap's vector tiles (`core/src/mvt.rs`) and
draws them with tiny-skia into one picture 160 px larger than the view on each
side; the window only copies pixels while the map is dragged
(`lite_ui::mapview`). Light, Dark and Colour follow the styles LiteAura uses;
Automatic follows the theme. Routes and tracks are part of the picture, under
its labels. Missing tiles show their coarser parents first. Tiles stay in
`~/.cache/lite/traveler/tiles` (200 MB at most, asked again after 30 days), so
places seen before work offline.

Drag, wheel (about the pointer), double click, arrows, + and -; a long press or
a right click asks what is there.

### Places, routes, navigation

Nominatim (at most one request every 1.1 s), Valhalla with OSRM as the fallback
for cars, Overpass for the categories (a second public server answers when the
first is busy; `LITE_OVERPASS` names others). Nominatim's rules forbid a search at
every key, so typing offers saved and recent places and the search itself runs
on Enter; LiteAura searched while typing.

Guidance follows the route, asks for a new one after a detour and turns the map
in steps of 5 degrees; the turns are spoken by lite-voice when it is installed
and Voice guidance is on.

The categories (restaurants, cafes, fuel...) are in the menu of the filter button
in the top and in "Nearby" on a place's card; the one in use shows as a
chip that a press removes. The user pins those to keep at hand and can save a
search ("bakery") among them (`lite_ui::pinned`, in
`~/.config/lite/pins/lite-traveler.json`). At rest the panel shows the position,
the saved and the recent places. What a route avoids is behind the button beside
the way to travel.

### Position

gpsd on this machine (`GPSD_HOST`, `GPSD_PORT`), else a position set by hand.
While a trip records a point is stored every 30 s, with the window closed too:
the process stays without a window until the trip ends.

### Widget

Trip (`lite-traveler --widgets`).

### Not ported

- The phone's own GPS ("This device") and GeoClue; the tilted map while driving.
- Insight cards, family trophies, the desktop search hook and the nightly diary:
  LiteAura host features with no counterpart in Lite.

## Files and settings

`~/.local/share/lite/traveler/`: `traveler.db` (trips, points, diary, cards:
LiteAura's tables) and `settings.json` (places, recent, position, choices).

## Messages

`show`, `place LAT LON [NAME]`, `directions LAT LON PROFILE [NAME]`,
`navigate LAT LON PROFILE [NAME]`, `trip ID`, `card ID`, `refresh`, `pins`.

## MCP

LiteAura's 22 tools (docs/mcp.md) and `pinned_tags`. It had a local model write the diary and the
plans; here the caller is the model: `generate_diary` takes `content` and
`plan_trip` takes `narrative`, `day_plans` and `guides`. Without them the diary
lists the day's stops and the plan is filled with nearby places.

## Needs

A network connection for tiles, places and routes (`ca-certificates`). gpsd for a position and
`lite-voice` for spoken turns are optional.

## Build

```sh
cargo build --release -p lite-traveler
cargo test -p lite-traveler -p lite-traveler-core
scripts/package.sh lite-traveler
```

The map drawn from a tile folder, timed:
`LITE_MAP_SHOT="DIR LON LAT ZOOM BEARING W H SCALE light|dark|color OUT.png" cargo test --release -p lite-traveler --bin lite-traveler -- --ignored shot --nocapture`.

See [docs/apps.md](../../docs/apps.md#lite-traveler). Ported from LiteAura's `traveler`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
