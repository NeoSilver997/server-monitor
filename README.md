# WinServerMonitor (Server Watcher)

A desktop app that watches a list of services, reports their health, and restarts any that are down.

The program is the Rust binary `server-watcher`. It reads the same JSON files as before.
`server_watcher.py`, `server_watcher_cli.py`, and `server_watcher_wsl.py` are the previous implementation.

## Requirements

- Rust 1.95 or newer. `rust-toolchain.toml` pins 1.97, which rustup selects in this folder.
- Windows for the desktop window. The same crate also builds on Unix for the WSL-style CLI.
- Run it from this folder. Settings, logs, and exports follow the working directory.

## Quick start

```powershell
cd C:\AI_Server\Coding\WinServerMonitor
cargo run --release
```

No arguments opens the window. The binary is also the CLI:

```text
server-watcher check [--no-restart] [--gateway]
server-watcher run [--no-restart] [--gateway]
server-watcher list
server-watcher start <name>
server-watcher scan [--add]
server-watcher metrics [--watch SECONDS] [--gateway]
```

`check` exits 1 when any service is down. `run` repeats until Ctrl+C.
`check` and `run` restart down services unless you pass `--no-restart`.

## What it does

For each configured service, on its own interval:

1. Probe the TCP port on `host` (0.3s timeout for a local host, 1.5s for a remote one).
2. If a `url` is set, issue a `GET` and accept status `200-399` (2s timeout).
   An empty `url` means "port open is healthy".
3. Healthy: the row shows `running` when a process this watcher started is still alive, otherwise
   `up` (reachable, but the app did not start it). While the probe is in flight the row shows
   `checking`, and each row keeps the time of its last check.
4. If down, the row shows `stopped`, the reason (`port closed` or `HTTP fail`) is logged, `cmd` is
   launched hidden, the restart counter is incremented, and the settings are saved. Remote hosts
   are reported as down but never started — the app can only launch processes on this machine.

The window checks due services about once a second, and the restart counters are
persisted so they survive app restarts. Check Now ignores the intervals.

## Configuration

`server_watcher_settings.json` — an array of service objects:

```json
[
  {
    "name": "API Server",
    "host": "127.0.0.1",
    "port": 3000,
    "interval": 30,
    "url": "http://127.0.0.1:3000/health",
    "cmd": ["node", "server.js"],
    "cwd": "C:\\projects\\api",
    "restarts": 4,
    "auto_restart": true
  }
]
```

| Field | Meaning |
|-------|---------|
| `name` | Label shown in the main window (also the UI key) |
| `host` | Host to probe — `127.0.0.1` for local, any address/name for a remote site |
| `port` | TCP port to probe on `host` |
| `interval` | Seconds between checks for this service (min 1) |
| `url` | Optional health endpoint; blank = port-only check |
| `cmd` | Command to run when the service is down — first token is the call path |
| `cwd` | Working directory used when restarting; blank = the folder the app runs from |
| `restarts` | Cumulative restart count, maintained by the app |
| `auto_restart` | `false` = report DOWN but never start the service |

A corrupt or missing settings file falls back to the built-in default
(`python -m http.server 8080`, checked every 300s).

## UI

- **Main window** — header row `Name / Status / Last check / Port` plus one row per service, with
  `▶ start` / `■ stop` / `▤ console` buttons. A summary line above the rows shows
  `servers up N / down N` (a row counts as up when it is `up` or `running`); rows alternate shading.
  - Status is an icon plus the state name: `▶ running` green (a process this watcher started and
    is still alive), `● up` blue (reachable, but the app did not start it), `◐ checking` orange
    (probe in flight), `■ stopped` red (port closed or health check failed). A remote host can
    only ever be `up`, never `running`.
  - Last check is the time of that row's last probe (`never` until it has been checked). The state
    and the time survive a Settings save, which rebuilds the rows.
  - Port is a link: clicking it opens the service in the default browser — its `url` when set,
    otherwise `http://host:port/` — and the open is logged.
  - Buttons are icon-prefixed and colour-coded to match the states: `▶ start` green, `■ stop` red,
    `▤ console` blue.
  - `start` launches the service straight away; `stop` kills it and its children, plus whatever
    process holds the port (a wrapper like a `.bat` or `npm` is often not the one listening), so
    a service started outside the app can be stopped from here too.
  - `console` opens a live tail of that service's output — see **Service output** below.
- **Service output** — services start hidden (no console window), so each one appends its
  stdout and stderr to `service_logs/<name>_<port>.log`, shown in the `console` window and
  refreshed once a second while it is open. The window follows the end of the file unless you
  scroll up, and carries its own `stop` button. This log is the only record of why a service
  died on startup: a hidden process has nowhere else to report an error. Each run starts clean —
  on a restart and once a day the file is rotated, so the console shows the current run and the
  previous content is kept as `.1` … `.5` (see **Logging**).
- **Check Now** — runs a check pass immediately, ignoring intervals.
- **Settings** — two tabs with buttons across the top: **Services** and **Dashboard**. Only the
  selected tab is shown, and the active button is highlighted.
  - **Services tab** — editable table (Name / Host / Port / Interval / URL / Call path /
    Args / Working dir / Auto restart) with the **Save** and **Add Row** buttons. Call path,
    Args and Working dir are three-line boxes, so a long command is readable instead of being
    cut off at the edge of a single-line field. Args is **one argument per line**, which is what
    keeps a path containing spaces as one argument; a line that contains a quote is still split
    quote-aware, so the old space-separated style keeps working. A restart runs the
    command in that working directory, so a service launched with a relative script
    (e.g. `node server.js`) comes back in its own project folder. Save validates that Port and
    Interval are numbers, rebuilds the rows, and writes the config file. The call path is the
    first token of the command, so restarting a service uses the same interpreter that was
    running rather than whatever `python`/`node` resolves from `PATH`. **Add Row** appends a
    blank service row (host `127.0.0.1`, interval 60, auto restart on) that is written to the
    config on the next Save. A row left completely blank is skipped, and Save names the row
    when Name, Port or Interval is missing or non-numeric.
  - **Dashboard tab** — **Metrics URL**, **Opacity** (40–100%), **Refresh** (5–600s),
    and the **Dashboard fields** picker. The Python Settings window also has a **GpuTaskMan**
    path and **Resource top N** (3–15). Each of the 62 fields exposed by `/metrics` (grouped as
    hardware / engine / live / totals / conversation_cache / hardware_static) has a small number
    box that is its tile order: `1` is the first tile, `2` the second, and so on. Blank or `0`
    hides the field. The picker shows a live `N selected` count. Everything on this tab applies
    straight away — no Save — and writes `dashboard_settings.json`, so any open dashboard is
    rebuilt immediately. The numbers stay in step with the dashboard edit mode: reordering a
    tile there renumbers the boxes here.
  Both tabs use bordered sections and alternating row shading, so the table reads as a grid
  rather than a wall of inputs. The window sizes itself to the picker so the buttons are always
  visible.
- **Scan** — lists running `python`/`node` processes that are listening on a local
  port in a Process / Call path / Working dir / Port / PID / Flag / Command table. The
  call path is the absolute path of the interpreter (`shutil.which`) and becomes the first
  token of the command when a row is added. Working dir is the process's live working
  directory, read from its PEB (`process_cwd()`); if that read fails it falls back to the
  folder implied by an absolute script argument. Click a column header to
  sort, click again to reverse. Each row is flagged `main` or `worker`
  (`is_subprocess()` matches build/test worker command lines such as
  `start-server.js`, `jest-worker`, `babel-loader`); worker rows are shown in red.
  Select one or more and Add Selected to append them to the config
  (interval 60s, no health URL). One row per PID — the lowest listening port wins.
- **Resources** — the Python watcher shows a compact strip above the service list
  (`RAM` / `Commit` / `Top` / `VRAM`), refreshed on the dashboard interval (minimum 15s).
  The Rust window does not show this strip yet.
  The Dashboard overlay can also show **Resources** tiles (`ram_phys`, `ram_commit`, `top_app`,
  `vram_used`, `vram_top`, …) from the same local collectors (`psutil` + GpuTaskMan). Configure
  the GpuTaskMan exe path and top-N count under Settings → Dashboard. `winproc-tui` is optional
  for manual deep-dives and is not required for the strip.
- **Dashboard** — a frameless overlay window that reads `http://127.0.0.1:8080/metrics`
  (JSON) every 30s and shows one tile per field that has a number in the Settings picker. The default
  selection is Speed, GPU load, VRAM, GPU temp, Power, PCIe rx, CPU, Disk read, State and
  Context used. VRAM and RAM show usage as a percentage of the total. Tiles are laid out in a
  grid that auto-arranges to fit the window width — the column count follows the width
  (1–6 columns, one tile per 190px), so resizing reflows the tiles and the window height
  adjusts to the number of rows. `edit` in the title bar adds `up` / `dn` buttons to each tile
  header to reorder them; the order is the `fields` list in `dashboard_settings.json`, so it
  survives restarts and is the same order the number boxes in the Settings picker show.
  Below the tiles: a `servers up N / down N` line (mirrors the main window status)
  and an `updated HH:MM:SS` line that shows the fetch error if the endpoint is unreachable.
  Long values (model name, GPU name) are truncated to fit the tile. The window is always on
  top. The title bar is removed with Win32 style flags but it keeps a taskbar button, so the
  `-` button minimizes it to the taskbar. Drag anywhere, including across the tiles, to move
  it — the window is force-repainted after each move so the tiles redraw instead of leaving
  stale pixels. The bottom row is buttons only — **refresh now** fetches straight away instead
  of waiting for the next tick. Opacity, the refresh interval, the URL and the field selection
  live on the Settings Dashboard tab and are saved to `dashboard_settings.json` as soon as they
  change, which re-arms the timer for every open dashboard. Double-click a tile to drop it from the
  dashboard — the selection is saved (its number in the Settings picker is cleared) and the window
  shrinks. Each day the dashboard tracks the max and min seen for every tile and stores them
  per date in `daily_extremes.json`; the record resets on the first reading of a new day. When
  a value hits a new daily max, the log gets a line such as
  `14:02:11 GPU load daily max 80%`. Only numeric values are tracked, so text fields like
  State or the model name are skipped. Fetches
  run on a background thread so the UI stays responsive.

  Fields available in the picker:

  | Group | Fields |
  |-------|--------|
  | hardware | Speed, GPU load, VRAM, GPU temp, Power, PCIe rx, PCIe tx, PCIe gen, CPU, RAM, Disk read, Disk write |
  | engine | Model, Engine ver, Max context, Context used, KV type, KV resident, Expert slots, Expert cache, Arena, Pool workers, Images, Spec, MTP max, Lookup |
  | live | State, Queued, Phase, Prompt tokens, Prompt read, Prompt total, Generated, Max tokens, Elapsed, tok/s, tok/s mean, Prefill tok/s |
  | totals | Requests, Total prompt, Total reused, Total output, Hit rate, Prompt ms, Decode ms, Drafts, Requests kept |
  | conversation_cache | CC enabled, CC slots, CC parked, CC bytes, CC evictions, CC parks, CC restores, CC requests, CC reused, CC hit rate |
  | hardware_static | GPU, CPU model, Cores, Threads, GPU count |
- **Export Config** — writes the current services to `config_export.csv` and
  `config_export.json` (columns include the call path). The Scan dialog has the same for its results
  (`scan_export.csv` / `scan_export.json`). CSV is written with a UTF-8 BOM so
  Excel reads it correctly; fields containing commas are quoted. Each export
  overwrites the previous file.
- **Open Log** — opens `server_watcher.log` in the default editor.

## Logging

Every restart, settings save, dashboard change, new daily max, daily rollover and browser open is
written to both the in-window log pane and `server_watcher.log`.

Rotation covers the watcher log and every service log: once a file passes 1 MB it is renamed to
`.1`, the old `.1` to `.2`, and so on, so at most five previous copies are kept. Rotation is also
forced regardless of size, which is how the console resets:

- on restart — each service log is rotated before the new run writes to it, so the console shows
  the current run and the previous run is kept as `.1`;
- daily — on the first loop of a new date, the watcher log and every service log are rotated, and
  the log gets a line such as `[14:02:11] daily log rollover (7 file(s) rotated)`.

A line such as `=== 2026-10-19 13:23:40 start (cwd ...)` still marks each new run inside the
current file.

## Known limitations

- A service that exits immediately is relaunched on every interval — there is no
  backoff, max-restart cap, or grace period for slow-to-bind ports, so duplicate
  instances can accumulate.
- Network checks run on background threads. A slow endpoint does not freeze the window.
- Rows are keyed by `name host:port`, so the same name on a different port is a separate row;
  renaming a service (or changing its host/port in Settings) drops its status and last-check time,
  which start again from `checking` / `never`.
- Settings stores the call path separately from the arguments, one argument per line.
  A line that contains a quote is split with quote rules; any other line is a single argument.
- Settings and log paths are relative to the working directory, not the script folder.
